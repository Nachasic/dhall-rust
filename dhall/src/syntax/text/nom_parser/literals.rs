use super::expression::expression;
use super::helpers::*;
use super::input::Input;
use crate::syntax::{
    Expr, ExprKind, InterpolatedText, InterpolatedTextContents, Label,
    NaiveDouble, NumKind, Span,
};
use alloc::{
    borrow::ToOwned,
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use nom::{
    branch::alt,
    bytes::complete::{tag, take_while, take_while1},
    character::complete::{char, digit1, one_of},
    combinator::{cut, map, map_res, opt, recognize, value},
    error::context,
    multi::many0,
    sequence::{delimited, preceded, terminated, tuple},
};

/// Parse a hex natural literal: 0x followed by hex digits (not 0x" which is bytes)
fn hex_natural(input: Input<'_>) -> ParseResult<'_, u64> {
    let (rest, _) = tag("0x")(input)?;
    // Reject if followed by a quote (that's a bytes literal)
    if rest.fragment.starts_with('"') {
        return Err(tag_err(input));
    }
    let (rest, digits) = take_while1(|c: char| c.is_ascii_hexdigit())(rest)?;
    let n =
        u64::from_str_radix(digits.fragment, 16).map_err(|_| tag_err(input))?;
    Ok((rest, n))
}

pub(super) fn natural_literal(input: Input<'_>) -> ParseResult<'_, u64> {
    alt((
        // Binary: 0b...
        binary_natural,
        hex_natural,
        // Decimal (reject leading zeros like 042)
        decimal_natural,
    ))(input)
}

/// Parse a binary natural literal: 0b followed by binary digits
fn binary_natural(input: Input<'_>) -> ParseResult<'_, u64> {
    let (rest, _) = tag("0b")(input)?;
    let (rest, digits) = take_while1(|c: char| c == '0' || c == '1')(rest)?;
    let n =
        u64::from_str_radix(digits.fragment, 2).map_err(|_| tag_err(input))?;
    Ok((rest, n))
}

/// Parse a bytes literal: 0x"<hex pairs>"
/// Returns the raw bytes.
pub(super) fn bytes_literal(input: Input<'_>) -> ParseResult<'_, Vec<u8>> {
    let (rest, _) = tag("0x\"")(input)?;
    // Collect hex content until closing quote
    let (rest, hex_content) =
        take_while(|c: char| c.is_ascii_hexdigit())(rest)?;
    let (rest, _) = char('"')(rest)?;
    let hex_str = hex_content.fragment;
    // Must have even number of hex chars — use backtrackable error so the
    // parser can try other alternatives (the test expects `0x"0"` to fail
    // with a generic "unexpected input" message from the expression parser).
    if hex_str.len() % 2 != 0 {
        return Err(tag_err(input));
    }
    let bytes = hex::decode(hex_str).map_err(|_| tag_err(input))?;
    Ok((rest, bytes))
}

pub(super) fn decimal_natural(input: Input<'_>) -> ParseResult<'_, u64> {
    let (rest, s) = digit1(input)?;
    if s.fragment.len() > 1 && s.fragment.starts_with('0') {
        Err(tag_err(input))
    } else {
        s.fragment
            .parse::<u64>()
            .map(|n| (rest, n))
            .map_err(|_| tag_err(input))
    }
}

pub(super) fn integer_literal(input: Input<'_>) -> ParseResult<'_, i64> {
    let (rest, sign) = one_of("+-")(input)?;
    let (rest, n) = natural_literal(rest)?;
    let val = if sign == '-' { -(n as i64) } else { n as i64 };
    Ok((rest, val))
}

pub(super) fn double_literal(input: Input<'_>) -> ParseResult<'_, NaiveDouble> {
    alt((
        value(NaiveDouble::from(f64::NAN), tag("NaN")),
        value(NaiveDouble::from(f64::INFINITY), tag("Infinity")),
        value(NaiveDouble::from(f64::NEG_INFINITY), tag("-Infinity")),
        // With dot: 1.0, 1.0e5
        map_res(
            recognize(tuple((
                opt(one_of("+-")),
                digit1,
                tag("."),
                digit1,
                opt(recognize(tuple((
                    one_of("eE"),
                    opt(one_of("+-")),
                    digit1,
                )))),
            ))),
            |s: Input<'_>| {
                s.fragment
                    .parse::<f64>()
                    .map_err(|e| format!("{}", e))
                    .and_then(|f| {
                        if f.is_infinite() {
                            Err("out of range".to_owned())
                        } else {
                            Ok(NaiveDouble::from(f))
                        }
                    })
            },
        ),
        // Without dot: 1e4, -1E+5
        map_res(
            recognize(tuple((
                opt(one_of("+-")),
                digit1,
                one_of("eE"),
                opt(one_of("+-")),
                digit1,
            ))),
            |s: Input<'_>| {
                s.fragment
                    .parse::<f64>()
                    .map_err(|e| format!("{}", e))
                    .and_then(|f| {
                        if f.is_infinite() {
                            Err("out of range".to_owned())
                        } else {
                            Ok(NaiveDouble::from(f))
                        }
                    })
            },
        ),
    ))(input)
}

/// Check if a Unicode codepoint is a non-character (per Dhall spec).
pub(super) fn is_noncharacter(n: u32) -> bool {
    // Non-characters: 0xNFFFE and 0xNFFFF for each plane 0-16
    (n & 0xFFFE) == 0xFFFE
}

/// Double-quoted string escape sequence.
pub(super) fn double_quote_escaped(
    input: Input<'_>,
) -> ParseResult<'_, String> {
    preceded(
        char('\\'),
        alt((
            value("\"".to_owned(), char('"')),
            value("$".to_owned(), char('$')),
            value("\\".to_owned(), char('\\')),
            value("/".to_owned(), char('/')),
            value("\u{0008}".to_owned(), char('b')),
            value("\u{000C}".to_owned(), char('f')),
            value("\n".to_owned(), char('n')),
            value("\r".to_owned(), char('r')),
            value("\t".to_owned(), char('t')),
            // Unicode escape: \uXXXX or \u{XXXXX}
            preceded(
                char('u'),
                alt((
                    // \u{XXXXX}
                    map_res(
                        delimited(
                            char('{'),
                            take_while1(|c: char| c.is_ascii_hexdigit()),
                            char('}'),
                        ),
                        |s: Input<'_>| {
                            u32::from_str_radix(s.fragment, 16)
                                .map_err(|e| format!("{}", e))
                                .and_then(|n| {
                                    if is_noncharacter(n) {
                                        Err("non-character".to_owned())
                                    } else {
                                        Ok(n)
                                    }
                                })
                                .and_then(|n| {
                                    char::from_u32(n).ok_or_else(|| {
                                        "invalid codepoint".to_owned()
                                    })
                                })
                                .map(|c| c.to_string())
                        },
                    ),
                    // \uXXXX (exactly 4 hex digits)
                    map_res(
                        recognize(tuple((
                            one_of("0123456789abcdefABCDEF"),
                            one_of("0123456789abcdefABCDEF"),
                            one_of("0123456789abcdefABCDEF"),
                            one_of("0123456789abcdefABCDEF"),
                        ))),
                        |s: Input<'_>| {
                            u32::from_str_radix(s.fragment, 16)
                                .map_err(|e| format!("{}", e))
                                .and_then(|n| {
                                    if is_noncharacter(n) {
                                        Err("non-character".to_owned())
                                    } else {
                                        Ok(n)
                                    }
                                })
                                .and_then(|n| {
                                    char::from_u32(n).ok_or_else(|| {
                                        "invalid codepoint".to_owned()
                                    })
                                })
                                .map(|c| c.to_string())
                        },
                    ),
                )),
            ),
        )),
    )(input)
}

/// A chunk of a double-quoted string: text, escape, or interpolation.
pub(super) fn double_quote_chunk(
    input: Input<'_>,
) -> ParseResult<'_, InterpolatedTextContents<Expr>> {
    alt((
        // Interpolation: ${expr}
        map(
            delimited(tag("${"), expression, preceded(ws, char('}'))),
            InterpolatedTextContents::Expr,
        ),
        // Escape sequence
        map(double_quote_escaped, InterpolatedTextContents::Text),
        // Plain text (no ", \, or ${ )
        map(
            take_while1(|c: char| c != '"' && c != '\\' && c != '$'),
            |s: Input<'_>| {
                InterpolatedTextContents::Text(s.fragment.to_owned())
            },
        ),
        // A lone $ that isn't followed by {
        map(char('$'), |_| {
            InterpolatedTextContents::Text("$".to_owned())
        }),
    ))(input)
}

/// Double-quoted string literal with escapes and interpolation.
pub(super) fn double_quote_literal(
    input: Input<'_>,
) -> ParseResult<'_, InterpolatedText<Expr>> {
    delimited(
        char('"'),
        map(many0(double_quote_chunk), |chunks| {
            chunks.into_iter().collect()
        }),
        char('"'),
    )(input)
}

/// A chunk of a single-quoted (multi-line) string.
pub(super) fn single_quote_chunk(
    input: Input<'_>,
) -> ParseResult<'_, InterpolatedTextContents<Expr>> {
    alt((
        // Escaped sequences specific to multi-line strings
        value(InterpolatedTextContents::Text("''".to_owned()), tag("'''")),
        value(InterpolatedTextContents::Text("${".to_owned()), tag("''${")),
        // Interpolation
        map(
            delimited(tag("${"), expression, preceded(ws, char('}'))),
            InterpolatedTextContents::Expr,
        ),
        // Plain text: anything that isn't '' or ${
        map(
            take_while1(|c: char| c != '\'' && c != '$'),
            |s: Input<'_>| {
                InterpolatedTextContents::Text(s.fragment.to_owned())
            },
        ),
        // A lone ' that isn't followed by another '
        map(
            terminated(char('\''), nom::combinator::not(char('\''))),
            |_| InterpolatedTextContents::Text("'".to_owned()),
        ),
        // A lone $ that isn't followed by {
        map(
            terminated(char('$'), nom::combinator::not(char('{'))),
            |_| InterpolatedTextContents::Text("$".to_owned()),
        ),
    ))(input)
}

/// Multi-line (single-quoted) string literal with indent stripping.
pub(super) fn single_quote_literal(
    input: Input<'_>,
) -> ParseResult<'_, InterpolatedText<Expr>> {
    let (rest, _) = tag("''")(input)?;
    // Must be followed by newline (the opening '' must be on its own line-end)
    let (rest, _) = cut(context("newline after opening `''` (multi-line strings require a newline after `''`)", alt((tag("\r\n"), tag("\n")))))(rest)?;
    let (rest, chunks) = many0(single_quote_chunk)(rest)?;
    let (rest, _) = tag("''")(rest)?;

    // Build lines by splitting on newlines within Text chunks.
    let mut lines: Vec<Vec<InterpolatedTextContents<Expr>>> = vec![vec![]];
    for chunk in chunks {
        match chunk {
            InterpolatedTextContents::Text(ref s) => {
                // Split text on newlines to form lines.
                let mut parts = s.split('\n');
                if let Some(first) = parts.next() {
                    if !first.is_empty() {
                        lines.last_mut().unwrap().push(
                            InterpolatedTextContents::Text(first.to_owned()),
                        );
                    }
                    for part in parts {
                        lines.push(vec![]);
                        if !part.is_empty() {
                            lines.last_mut().unwrap().push(
                                InterpolatedTextContents::Text(part.to_owned()),
                            );
                        }
                    }
                }
            }
            expr => lines.last_mut().unwrap().push(expr),
        }
    }

    // Compute minimum indent from non-empty lines.
    let min_indent = lines
        .iter()
        .filter_map(|line| {
            match line.first() {
                Some(InterpolatedTextContents::Text(s))
                    if !s.is_empty() || line.len() > 1 =>
                {
                    Some(
                        s.len()
                            - s.trim_start_matches(|c: char| {
                                c == ' ' || c == '\t'
                            })
                            .len(),
                    )
                }
                Some(InterpolatedTextContents::Expr(_)) => Some(0),
                _ => None, // empty line, skip
            }
        })
        .min()
        .unwrap_or(0);

    // Strip indent and reassemble.
    let result: InterpolatedText<Expr> = itertools::Itertools::intersperse(
        lines.into_iter().map(|mut line| {
            // Strip indent from the first text chunk of each line.
            if min_indent > 0 {
                if let Some(InterpolatedTextContents::Text(s)) =
                    line.first_mut()
                {
                    if s.len() >= min_indent {
                        *s = s[min_indent..].to_owned();
                    }
                }
            }
            line.into_iter().collect::<InterpolatedText<Expr>>()
        }),
        InterpolatedText::from("\n".to_owned()),
    )
    .flat_map(InterpolatedText::into_iter)
    .collect();

    Ok((rest, result))
}

/// Parse exactly n ASCII digits and return as a string slice.
fn n_digits(n: usize, input: Input<'_>) -> ParseResult<'_, &str> {
    let frag = input.fragment;
    let bytes = frag.as_bytes();
    if bytes.len() < n || !bytes[..n].iter().all(|b| b.is_ascii_digit()) {
        return Err(tag_err(input));
    }
    // Safe because ASCII digits are always single-byte UTF-8
    Ok((
        Input {
            fragment: &frag[n..],
            ..input
        },
        &frag[..n],
    ))
}

/// Parse a full-date: YYYY-MM-DD with validation
fn full_date(input: Input<'_>) -> ParseResult<'_, (u16, u8, u8)> {
    let (rest, year_s) = n_digits(4, input)?;
    let (rest, _) = char('-')(rest)?;
    let (rest, month_s) = n_digits(2, rest)?;
    let (rest, _) = char('-')(rest)?;
    let (rest, day_s) = n_digits(2, rest)?;
    let year: u16 = year_s.parse().map_err(|_| tag_err(input))?;
    let month: u8 = month_s.parse().map_err(|_| tag_err(input))?;
    let day: u8 = day_s.parse().map_err(|_| tag_err(input))?;
    // Validate ranges
    if month < 1 || month > 12 {
        return Err(nom::Err::Failure(nom::error::VerboseError {
            errors: alloc::vec![(
                input,
                nom::error::VerboseErrorKind::Context(
                    "month must be between 01 and 12"
                )
            )],
        }));
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            // Leap year check
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => unreachable!(),
    };
    if day < 1 || day > max_day {
        return Err(nom::Err::Failure(nom::error::VerboseError {
            errors: alloc::vec![(
                input,
                nom::error::VerboseErrorKind::Context("invalid day of month")
            )],
        }));
    }
    Ok((rest, (year, month, day)))
}

/// Parse a partial-time: HH:MM:SS[.fractional]
/// Returns (hours, minutes, mantissa, exponent)
fn partial_time(input: Input<'_>) -> ParseResult<'_, (u8, u8, u64, u32)> {
    let (rest, hour_s) = n_digits(2, input)?;
    let (rest, _) = char(':')(rest)?;
    let (rest, min_s) = n_digits(2, rest)?;
    let (rest, _) = char(':')(rest)?;
    let (rest, sec_s) = n_digits(2, rest)?;
    let hours: u8 = hour_s.parse().map_err(|_| tag_err(input))?;
    let minutes: u8 = min_s.parse().map_err(|_| tag_err(input))?;
    let seconds: u64 = sec_s.parse().map_err(|_| tag_err(input))?;
    // Validate ranges
    if hours > 23 {
        return Err(nom::Err::Failure(nom::error::VerboseError {
            errors: alloc::vec![(
                input,
                nom::error::VerboseErrorKind::Context(
                    "hours must be between 00 and 23"
                )
            )],
        }));
    }
    if minutes > 59 {
        return Err(nom::Err::Failure(nom::error::VerboseError {
            errors: alloc::vec![(
                input,
                nom::error::VerboseErrorKind::Context(
                    "minutes must be between 00 and 59"
                )
            )],
        }));
    }
    if seconds > 59 {
        return Err(nom::Err::Failure(nom::error::VerboseError {
            errors: alloc::vec![(
                input,
                nom::error::VerboseErrorKind::Context(
                    "seconds must be between 00 and 59"
                )
            )],
        }));
    }

    // Optional fractional part
    if rest.fragment.starts_with('.') {
        let rest2 = Input {
            fragment: &rest.fragment[1..],
            ..rest
        };
        let (rest3, frac_s) = take_while1(|c: char| c.is_ascii_digit())(rest2)?;
        let exponent = frac_s.fragment.len() as u32;
        let frac_val: u64 =
            frac_s.fragment.parse().map_err(|_| tag_err(input))?;
        let mantissa = seconds * 10u64.pow(exponent) + frac_val;
        Ok((rest3, (hours, minutes, mantissa, exponent)))
    } else {
        Ok((rest, (hours, minutes, seconds, 0)))
    }
}

/// Parse a time-numoffset: +HH:MM or -HH:MM
fn time_numoffset(input: Input<'_>) -> ParseResult<'_, (bool, u8, u8)> {
    let (rest, sign) = one_of("+-")(input)?;
    let (rest, hour_s) = n_digits(2, rest)?;
    let (rest, _) = char(':')(rest)?;
    let (rest, min_s) = n_digits(2, rest)?;
    let positive = sign == '+';
    let hours: u8 = hour_s.parse().map_err(|_| tag_err(input))?;
    let minutes: u8 = min_s.parse().map_err(|_| tag_err(input))?;
    Ok((rest, (positive, hours, minutes)))
}

/// Parse a time-offset: Z or +HH:MM or -HH:MM
/// Z desugars to +00:00
fn time_offset(input: Input<'_>) -> ParseResult<'_, (bool, u8, u8)> {
    if input.fragment.starts_with('Z') {
        let rest = Input {
            fragment: &input.fragment[1..],
            ..input
        };
        Ok((rest, (true, 0, 0)))
    } else {
        time_numoffset(input)
    }
}

/// Parse a temporal literal according to the Dhall ABNF.
/// Must be called BEFORE numeric literal parsers since temporal literals start with digits or +/-.
/// Returns an ExprKind (either a Num literal or a RecordLit for compound temporals).
pub(super) fn temporal_literal(
    input: Input<'_>,
) -> ParseResult<'_, ExprKind<Expr>> {
    // Try full-date first (YYYY-MM-DD...)
    if let Ok((rest_date, (year, month, day))) = full_date(input) {
        // Check for T or t separator (compound literal)
        if rest_date.fragment.starts_with('T')
            || rest_date.fragment.starts_with('t')
        {
            let rest2 = Input {
                fragment: &rest_date.fragment[1..],
                ..rest_date
            };
            let (rest3, (h, m, mantissa, exp)) = partial_time(rest2)?;
            if let Ok((rest4, (tz_pos, tz_h, tz_m))) = time_offset(rest3) {
                // Full: YYYY-MM-DDThh:mm:ss+HH:MM -> { date, time, timeZone }
                let mut fields = BTreeMap::new();
                fields.insert(
                    Label::from("date"),
                    Expr::new(
                        ExprKind::Num(NumKind::DateLit(year, month, day)),
                        Span::Artificial,
                    ),
                );
                fields.insert(
                    Label::from("time"),
                    Expr::new(
                        ExprKind::Num(NumKind::TimeLit(h, m, mantissa, exp)),
                        Span::Artificial,
                    ),
                );
                fields.insert(
                    Label::from("timeZone"),
                    Expr::new(
                        ExprKind::Num(NumKind::TimeZoneLit(tz_pos, tz_h, tz_m)),
                        Span::Artificial,
                    ),
                );
                return Ok((rest4, ExprKind::RecordLit(fields)));
            } else {
                // DateTime only: YYYY-MM-DDThh:mm:ss -> { date, time }
                let mut fields = BTreeMap::new();
                fields.insert(
                    Label::from("date"),
                    Expr::new(
                        ExprKind::Num(NumKind::DateLit(year, month, day)),
                        Span::Artificial,
                    ),
                );
                fields.insert(
                    Label::from("time"),
                    Expr::new(
                        ExprKind::Num(NumKind::TimeLit(h, m, mantissa, exp)),
                        Span::Artificial,
                    ),
                );
                return Ok((rest3, ExprKind::RecordLit(fields)));
            }
        }
        // Standalone date: YYYY-MM-DD
        return Ok((
            rest_date,
            ExprKind::Num(NumKind::DateLit(year, month, day)),
        ));
    }

    // Try partial-time (HH:MM:SS...)
    if input.fragment.len() >= 5
        && input.fragment.as_bytes()[0].is_ascii_digit()
        && input.fragment.as_bytes()[1].is_ascii_digit()
        && input.fragment.as_bytes()[2] == b':'
        && input.fragment.as_bytes()[3].is_ascii_digit()
        && input.fragment.as_bytes()[4].is_ascii_digit()
    {
        if let Ok((rest_time, (h, m, mantissa, exp))) = partial_time(input) {
            if let Ok((rest4, (tz_pos, tz_h, tz_m))) = time_offset(rest_time) {
                // Time + TimeZone: hh:mm:ss+HH:MM -> { time, timeZone }
                let mut fields = BTreeMap::new();
                fields.insert(
                    Label::from("time"),
                    Expr::new(
                        ExprKind::Num(NumKind::TimeLit(h, m, mantissa, exp)),
                        Span::Artificial,
                    ),
                );
                fields.insert(
                    Label::from("timeZone"),
                    Expr::new(
                        ExprKind::Num(NumKind::TimeZoneLit(tz_pos, tz_h, tz_m)),
                        Span::Artificial,
                    ),
                );
                return Ok((rest4, ExprKind::RecordLit(fields)));
            }
            // Standalone time: hh:mm:ss
            return Ok((
                rest_time,
                ExprKind::Num(NumKind::TimeLit(h, m, mantissa, exp)),
            ));
        }
    }

    // Try time-numoffset (+HH:MM or -HH:MM) - standalone TimeZone
    if (input.fragment.starts_with('+') || input.fragment.starts_with('-'))
        && input.fragment.len() >= 6
        && input.fragment.as_bytes()[1].is_ascii_digit()
        && input.fragment.as_bytes()[2].is_ascii_digit()
        && input.fragment.as_bytes()[3] == b':'
        && input.fragment.as_bytes()[4].is_ascii_digit()
        && input.fragment.as_bytes()[5].is_ascii_digit()
    {
        let (rest, (positive, hours, minutes)) = time_numoffset(input)?;
        return Ok((
            rest,
            ExprKind::Num(NumKind::TimeZoneLit(positive, hours, minutes)),
        ));
    }

    Err(tag_err(input))
}
