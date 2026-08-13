# Dhall Spec Upgrade Plan: v20.0.0 → v23.1.0

## Problem Statement

Update the `dhall-lang` git submodule from v20.0.0 to v23.1.0, implementing all spec changes incrementally (version-by-version) while keeping tests green at each stage. The codebase has existing test divergences that need careful handling.

## Requirements

- Incremental upgrade: v20.2.0 → v21.0.0 → v22.0.0 → v23.0.0 → v23.1.0
- Each step must end with green tests (`cargo test`)
- Robust, well-designed changes — no quick hacks
- No new side-effect dependencies in `dhall` core; side effects remain in `dhall_engine` abstractions
- `With` path needs proper `PathComponent` enum (not a hack)

## Background

- Tests are discovered from `../dhall-lang/tests/` and `tests/` (local overrides)
- `spec.rs` has an `ignore_test` function listing known failures
- `With` currently uses `Vec<Label>` for path components
- Import alternative (`?`) currently catches all errors (pre-v21 behavior)
- No temporal types, Bytes, showConstructor, or binary literals exist yet

## Spec Changes Summary

### v20.1.0 / v20.2.0 (minor)
- Unix shebangs (multiple `#!` lines)
- Prelude utilities (Text/lower/upperASCII, List/foldLeft)
- New tests (CORS, Text/replace "")

### v21.0.0 (breaking)
- Date/Time/TimeZone types and literals
- `?` operator only falls back on absent imports (not type/parse errors)
- Origin-based header configuration

### v22.0.0 (breaking)
- `showConstructor` keyword
- Non-empty whitespace required after `let` binding
- `with` support for Optional values (`x.?.y`)

### v23.0.0 (breaking)
- `Bytes` type and `0x"..."` literals
- `Date/show`, `Time/show`, `TimeZone/show` builtins

### v23.1.0 (minor)
- Binary literals for Natural/Integer (`0b...`)

## Task Breakdown

### Task 1: Baseline — Update submodule to v20.2.0 and fix minor test issues

**Objective:** Point the submodule at v20.2.0 and handle shebangs + new test files.

**Implementation guidance:**
- Update `dhall-lang` submodule to v20.2.0 tag
- The parser already handles shebangs (the `#!` check exists in `expression.rs`). Verify the tests pass for the shebang feature. If not, update the parser's shebang handling to support multiple shebang lines.
- Handle any new test files that v20.2.0 added (CORS tests, `Text/replace ""` tests)
- Update `ignore_test` if new CORS tests need to be skipped (CORS isn't implemented)
- Run `cargo test --test spec -- -q` and fix/bless any divergences

**Test requirements:** All spec tests green (with known-ignored list updated as needed).

**Demo:** `cargo test --test spec -- -q` passes with submodule at v20.2.0.

---

### Task 2: v21.0.0 — Temporal types (Date, Time, TimeZone)

**Objective:** Add `Date`, `Time`, `TimeZone` as first-class types with literal syntax, parsing, typechecking, normalization, binary encoding/decoding, and printing.

**Implementation guidance:**
- **AST changes**: Add `Date`, `Time`, `TimeZone` to `Builtin` enum. Add temporal literal variants to `NumKind` (or a new `TemporalLit` enum):
  - `DateLit { year: i32, month: u8, day: u8 }`
  - `TimeLit { hours: u8, minutes: u8, seconds: u8, nanos: u32 }`
  - `TimeZoneLit { sign: bool, hours: u8, minutes: u8 }`
- **Parser**: Implement ABNF rules for temporal literals in the nom parser. Compound literals (e.g., `2020-01-01T00:00:00+05:00`) desugar to record literals at parse time.
- **Typechecker**: Temporal literals have their corresponding type (`DateLit → Date`, etc.). Compound literals produce record types.
- **Normalizer**: Temporal literals are already in normal form (opaque values).
- **Binary encode/decode**: Follow the spec's CBOR tag encoding for temporal values.
- **Printer**: Render temporal literals back to their text form.
- **Reserved identifiers**: `Date`, `Time`, `TimeZone` become reserved (update label/keyword checks).

**Test requirements:** All new `parser/success/date*`, `parser/success/time*`, `type-inference/success/` temporal tests, and normalization/semantic-hash tests pass.

**Demo:** Can parse and evaluate `2020-01-01T00:00:00+00:00` and get back the correct record, and `Date` as a standalone type works.

---

### Task 3: v21.0.0 — Restrict `?` operator to only fall back on absent imports

**Objective:** The `?` (import alternative) operator should only try the right side when the left side's import is *absent* (not retrievable), not when it fails due to type errors, parse errors, hash mismatches, or cycles.

**Implementation guidance:**
- In `resolve_nodes`, when handling `ImportNode::Alternative`, change the error recovery from `is_ok()` to only catching "import not found" errors.
- Define an `is_absent_import_error` predicate on the error type that returns `true` only for network/file-not-found errors, not for parse/type/hash/cycle errors.
- Update `ErrorKind` if needed to distinguish absent-import from other import-phase failures.
- Remove the corresponding entries from `ignore_test` (`DontRecoverCycle`, `DontRecoverTypeError`, `DontRecoverHashMismatch`, `DontRecoverParseError`).

**Test requirements:** The four `DontRecover*` import failure tests now pass. Existing import alternative tests still pass.

**Demo:** `let x = https://nonexistent.example/a.dhall ? 42 in x` evaluates to `42`, but `let x = ./malformed.dhall ? 42 in x` fails with a parse error.

---

### Task 4: v21.0.0 — Finalize v21 submodule update

**Objective:** Point the submodule at v21.0.0, handle any remaining new tests (origin-based headers, NonEmpty Prelude), bless UI outputs.

**Implementation guidance:**
- Update submodule to v21.0.0 tag
- Origin-based header configuration is an import-resolution feature. Since import headers aren't fully implemented, add new header-related tests to `ignore_test` if they appear.
- Run full test suite, bless UI tests (`cargo test --test spec -- -q --bless` then verify)
- Clean up any newly-failing tests by either fixing or explicitly ignoring with comments

**Test requirements:** `cargo test -- -q` green.

**Demo:** Submodule at v21.0.0 tag, tests pass.

---

### Task 5: v22.0.0 — `showConstructor` keyword

**Objective:** Implement the `showConstructor` keyword that renders the constructor name of a union alternative (or Optional/Bool) as Text.

**Implementation guidance:**
- **AST**: Add `ShowConstructor(SubExpr)` variant to `OpKind`.
- **Parser**: Parse `showConstructor` as a keyword (like `merge`/`toMap`). It takes one argument. Update reserved word list.
- **Typechecker**: `showConstructor x` has type `Text` when `x` is a union value, `Optional` value, or `Bool`.
- **Normalizer**: Reduce `showConstructor (UnionConstructor.Foo x)` to `"Foo"`, `showConstructor (Some x)` to `"Some"`, `showConstructor (None T)` to `"None"`, `showConstructor True` to `"True"`, `showConstructor False` to `"False"`. Stays unreduced if argument is abstract.
- **Binary encode/decode**: Follow spec's CBOR encoding for the new expression type.
- **Printer**: Print as `showConstructor <expr>`.

**Test requirements:** All `showConstructor`-related parser, type-inference, and normalization tests pass.

**Demo:** `showConstructor (Some 42)` evaluates to `"Some"`.

---

### Task 6: v22.0.0 — `with` support for Optional values (the `?` path component)

**Objective:** Extend `with` expressions to support `?` as a path component that descends into `Optional` values.

**Implementation guidance:**
- **AST refactor**: Replace `With(SubExpr, Vec<Label>, SubExpr)` with `With(SubExpr, Vec<PathComponent>, SubExpr)` where:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
  pub enum PathComponent {
      Label(Label),
      DescendOptional,
  }
  ```
- **Update all usages** of `With` across the codebase (parser, printer, binary encode/decode, typechecker, normalizer, visitor/traverse).
- **Parser**: Parse `x with a.?.b = y` — recognize `?` between dots as `DescendOptional`.
- **Typechecker**: When encountering `DescendOptional`, require the current type to be `Optional T`, then typecheck the rest of the path against `T`.
- **Normalizer**: `Some x with ?.field = y` → `Some (x with field = y)`. `None T with ? = y` → `None T` (unchanged). If abstract, leave unreduced.
- **Binary encode/decode**: Update the CBOR array for `With` — encode `DescendOptional` according to spec (likely a distinct marker in the labels array).

**Test requirements:** All `with`-related tests pass including the new Optional-with tests.

**Demo:** `{ x = Some { y = 2 } } with x.?.y = 3` evaluates to `{ x = Some { y = 3 } }`.

---

### Task 7: v22.0.0 — Require non-empty whitespace after `let` binding + finalize v22

**Objective:** Enforce that `let x = 3let y = ...` is a parse error (require whitespace between let bindings). Update submodule to v22.0.0.

**Implementation guidance:**
- **Parser**: After parsing a complete let-binding (the `in` or the next `let`), ensure at least one whitespace character separates it from the following token. This is likely already handled by the existing whitespace rules, but verify against the new parser failure tests.
- Update submodule to v22.0.0
- Run full test suite, handle new tests (including `Prelude.List.filterMap`, `Some` label in `with`, header forwarding fix, etc.)
- Bless UI tests as needed

**Test requirements:** `cargo test -- -q` green at v22.0.0.

**Demo:** `let x = 1let y = 2 in x` produces a parse error. Submodule at v22.0.0, tests pass.

---

### Task 8: v23.0.0 — `Bytes` type and literals

**Objective:** Add the `Bytes` type and `0x"..."` literal syntax.

**Implementation guidance:**
- **AST**: Add `Bytes` to `Builtin` enum. Add `BytesLit(Vec<u8>)` to `NumKind` (or `ExprKind` directly).
- **Parser**: Parse `0x"DEADBEEF"` as a bytes literal — hex pairs inside `0x"..."`. Update reserved identifiers for `Bytes`.
- **Typechecker**: `BytesLit` has type `Bytes`. `Bytes` has type `Type`.
- **Normalizer**: Bytes literals are opaque/already normal.
- **Binary encode/decode**: CBOR encoding for Bytes values (likely uses CBOR bytes type directly).
- **Printer**: Render as `0x"..."`.

**Test requirements:** All Bytes-related parser, type-inference, normalization, and binary encoding tests pass.

**Demo:** `0x"48656C6C6F"` parses and typechecks as `Bytes`.

---

### Task 9: v23.0.0 — `Date/show`, `Time/show`, `TimeZone/show` builtins

**Objective:** Add the three temporal show builtins that render temporal literals back to Text.

**Implementation guidance:**
- **Builtins**: Add `DateShow`, `TimeShow`, `TimeZoneShow` to `Builtin` enum.
- **Parser**: Map `"Date/show"`, `"Time/show"`, `"TimeZone/show"` strings to the new builtins.
- **Typechecker**: Type signatures: `Date/show : Date → Text`, `Time/show : Time → Text`, `TimeZone/show : TimeZone → Text`.
- **Normalizer**: When applied to a concrete temporal literal, produce the corresponding text string (e.g., `Date/show 2000-01-01` → `"2000-01-01"`).
- Update submodule to v23.0.0, run tests, bless UI.

**Test requirements:** All `Date/show`, `Time/show`, `TimeZone/show` tests pass. Submodule at v23.0.0, `cargo test -- -q` green.

**Demo:** `Date/show 2000-01-01` evaluates to `"2000-01-01"`.

---

### Task 10: v23.1.0 — Binary literals for Natural and Integer

**Objective:** Support `0b...` notation for Natural literals and `±0b...` for Integer literals.

**Implementation guidance:**
- **Parser**: In the numeric literal parser (`literals.rs`), add a branch for `0b` prefix that parses binary digits. For Integer, handle `+0b...` and `-0b...`.
- These parse to the same `Natural(u64)` / `Integer(i64)` AST nodes — no new AST variants needed.
- Update submodule to v23.1.0
- Run full test suite, fix any remaining issues

**Test requirements:** `cargo test -- -q` green. All binary literal parser tests pass.

**Demo:** `0b101010` evaluates to `42`. `+0b1011` evaluates to `+11`. Submodule at v23.1.0.
