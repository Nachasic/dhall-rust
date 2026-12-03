use anyhow::Result;
use rand::distributions::Alphanumeric;
use rand::Rng;
use std::env;
use std::ffi::OsString;
use std::fmt::{Debug, Display};
use std::fs::{create_dir_all, read_to_string, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use libtest_mimic::{Arguments, Trial};
use walkdir::WalkDir;

use dhall::error::Error as DhallError;
use dhall::error::ErrorKind;
use dhall::syntax::{binary, Expr};
use dhall::{Ctxt, Normalized, Parsed, Resolved, Typed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileType {
    /// Dhall source file
    Text,
    /// Dhall binary file
    Binary,
    /// Text file with hash
    Hash,
    /// Text file with expected text output
    UI,
}

#[derive(Clone)]
enum TestFile {
    Source(String),
    Binary(String),
    UI(String),
}

impl FileType {
    fn to_ext(self) -> &'static str {
        match self {
            FileType::Text => "dhall",
            FileType::Binary => "dhallb",
            FileType::Hash => "hash",
            FileType::UI => "txt",
        }
    }
    fn construct(self, path: &str) -> TestFile {
        let file = format!("{}.{}", path, self.to_ext());
        match self {
            FileType::Text => TestFile::Source(file),
            FileType::Binary => TestFile::Binary(file),
            FileType::Hash => TestFile::UI(file),
            FileType::UI => TestFile::UI(file),
        }
    }
}

// Custom assert_eq macro that returns an Error and prints pretty diffs.
macro_rules! assert_eq {
    (@@make_str, debug, $x:expr) => {
        format!("{:#?}", $x)
    };
    (@@make_str, display, $x:expr) => {
        $x.to_string()
    };

    (@$style:ident, $left:expr, $right:expr) => {
        match (&$left, &$right) {
            (left_val, right_val) => {
                if *left_val != *right_val {
                    let left_val = assert_eq!(@@make_str, $style, left_val);
                    let right_val = assert_eq!(@@make_str, $style, right_val);
                    let msg = format!(
                        "assertion failed: `(left == right)`\n\n{}\n",
                        colored_diff::PrettyDifference {
                            expected: &left_val,
                            actual: &right_val
                        }
                    );
                    return Err(TestError(msg).into());
                }
            }
        }
    };
    ($left:expr, $right:expr) => {
        assert_eq!(@debug, $left, $right)
    };
}

impl TestFile {
    pub fn path(&self) -> PathBuf {
        match self {
            TestFile::Source(path)
            | TestFile::Binary(path)
            | TestFile::UI(path) => PathBuf::from("dhall").join(path),
        }
    }

    /// Parse the target file
    pub fn parse(&self) -> Result<Parsed> {
        Ok(match self {
            TestFile::Source(_) => {
                dhall_engine::parse::parse_file(&self.path())?
            }
            TestFile::Binary(_) => {
                dhall_engine::parse::parse_binary_file(&self.path())?
            }
            TestFile::UI(_) => {
                return Err(
                    TestError("Can't parse a UI test file".to_string()).into()
                )
            }
        })
    }
    /// Parse and resolve the target file
    pub fn resolve<'cx>(&self, cx: Ctxt<'cx>) -> Result<Resolved<'cx>> {
        Ok(self
            .parse()?
            .resolve_with_fetcher(cx, Box::new(dhall_engine::DefaultFetcher))?)
    }
    /// Parse and resolve with a custom fetcher
    pub fn resolve_with_fetcher<'cx>(
        &self,
        cx: Ctxt<'cx>,
        fetcher: Box<dyn dhall::semantics::ImportFetcher>,
    ) -> Result<Resolved<'cx>> {
        Ok(self.parse()?.resolve_with_fetcher(cx, fetcher)?)
    }
    /// Parse, resolve and tck the target file
    pub fn typecheck<'cx>(&self, cx: Ctxt<'cx>) -> Result<Typed<'cx>> {
        Ok(self.resolve(cx)?.typecheck(cx)?)
    }
    /// Parse, resolve, tck and normalize the target file
    pub fn normalize<'cx>(&self, cx: Ctxt<'cx>) -> Result<Normalized<'cx>> {
        Ok(self.typecheck(cx)?.normalize(cx))
    }
    /// Parse, resolve (with custom fetcher), tck and normalize the target file
    pub fn normalize_with_fetcher<'cx>(
        &self,
        cx: Ctxt<'cx>,
        fetcher: Box<dyn dhall::semantics::ImportFetcher>,
    ) -> Result<Normalized<'cx>> {
        Ok(self
            .resolve_with_fetcher(cx, fetcher)?
            .typecheck(cx)?
            .normalize(cx))
    }

    /// Parse, resolve (with custom fetcher + origin headers), tck and normalize
    #[allow(dead_code)]
    pub fn normalize_with_fetcher_and_origin_headers<'cx>(
        &self,
        cx: Ctxt<'cx>,
        fetcher: Box<dyn dhall::semantics::ImportFetcher>,
        origin_headers: dhall::semantics::OriginHeadersMap,
    ) -> Result<Normalized<'cx>> {
        let parsed = self.parse()?;
        let resolved = parsed.resolve_with_fetcher_and_origin_headers(
            cx,
            fetcher,
            origin_headers,
        )?;
        Ok(resolved.typecheck(cx)?.normalize(cx))
    }

    /// Parse and resolve with custom fetcher + origin headers
    #[allow(dead_code)]
    pub fn resolve_with_fetcher_and_origin_headers<'cx>(
        &self,
        cx: Ctxt<'cx>,
        fetcher: Box<dyn dhall::semantics::ImportFetcher>,
        origin_headers: dhall::semantics::OriginHeadersMap,
    ) -> Result<Resolved<'cx>> {
        let parsed = self.parse()?;
        Ok(parsed.resolve_with_fetcher_and_origin_headers(
            cx,
            fetcher,
            origin_headers,
        )?)
    }

    /// Parse and resolve with custom fetcher + raw DHALL_HEADERS string
    pub fn resolve_with_fetcher_and_raw_origin_headers<'cx>(
        &self,
        cx: Ctxt<'cx>,
        fetcher: Box<dyn dhall::semantics::ImportFetcher>,
        raw_headers: String,
    ) -> Result<Resolved<'cx>> {
        let parsed = self.parse()?;
        Ok(parsed.resolve_with_fetcher_and_raw_origin_headers(
            cx,
            fetcher,
            raw_headers,
        )?)
    }

    /// Parse, resolve (with custom fetcher + raw origin headers), tck and normalize
    pub fn normalize_with_fetcher_and_raw_origin_headers<'cx>(
        &self,
        cx: Ctxt<'cx>,
        fetcher: Box<dyn dhall::semantics::ImportFetcher>,
        raw_headers: String,
    ) -> Result<Normalized<'cx>> {
        Ok(self
            .resolve_with_fetcher_and_raw_origin_headers(
                cx,
                fetcher,
                raw_headers,
            )?
            .typecheck(cx)?
            .normalize(cx))
    }

    /// If UPDATE_TEST_FILES is `true`, we overwrite the output files with our own output.
    fn force_update() -> bool {
        UPDATE_TEST_FILES.load(Ordering::Acquire)
    }
    /// Write the provided expression to the pointed file.
    fn write_expr(&self, expr: impl Into<Expr>) -> Result<()> {
        let expr = expr.into();
        let path = self.path();
        create_dir_all(path.parent().unwrap())?;
        let mut file = File::create(path)?;
        match self {
            TestFile::Source(_) => {
                writeln!(file, "{}", expr)?;
            }
            TestFile::Binary(_) => {
                let expr_data = binary::encode(&expr)?;
                file.write_all(&expr_data)?;
            }
            TestFile::UI(_) => {
                return Err(TestError(
                    "Can't write an expression to a UI file".to_string(),
                )
                .into())
            }
        }
        Ok(())
    }
    /// Write the provided string to the pointed file.
    fn write_ui(&self, x: impl Display) -> Result<()> {
        match self {
            TestFile::UI(_) => {}
            _ => {
                return Err(TestError(
                    "Can't write a ui string to a dhall file".to_string(),
                )
                .into())
            }
        }
        let path = self.path();
        create_dir_all(path.parent().unwrap())?;
        let mut file = File::create(path)?;
        writeln!(file, "{}", x)?;
        Ok(())
    }

    /// Check that the provided expression matches the file contents.
    pub fn compare(&self, expr: Expr) -> Result<()> {
        if !self.path().is_file() {
            return self.write_expr(expr);
        }

        let expected = self.parse()?.to_expr();
        if expr != expected {
            if Self::force_update() {
                self.write_expr(expr)?;
            } else {
                assert_eq!(@display, expr, expected);
            }
        }
        Ok(())
    }
    /// Check that the provided expression matches the file contents.
    pub fn compare_debug(&self, expr: Expr) -> Result<()> {
        if !self.path().is_file() {
            return self.write_expr(expr);
        }

        let expected = self.parse()?.to_expr();
        if expr != expected {
            if Self::force_update() {
                self.write_expr(expr)?;
            } else {
                assert_eq!(expr, expected);
            }
        }
        Ok(())
    }
    /// Check that the provided expression matches the file contents.
    pub fn compare_binary(&self, expr: Expr) -> Result<()> {
        match self {
            TestFile::Binary(_) => {}
            _ => {
                return Err(
                    TestError("This is not a binary file".to_string()).into()
                )
            }
        }
        if !self.path().is_file() {
            return self.write_expr(expr);
        }

        let expr_data = binary::encode(&expr)?;
        let expected_data = {
            let mut data = Vec::new();
            File::open(&self.path())?.read_to_end(&mut data)?;
            data
        };

        // Compare bit-by-bit
        if expr_data != expected_data {
            if Self::force_update() {
                self.write_expr(expr)?;
            } else {
                use dhall::syntax::binary::CBORValue;
                // Pretty-print difference
                assert_eq!(
                    minicbor::Decoder::new(&expr_data)
                        .decode::<CBORValue>()
                        .unwrap(),
                    minicbor::Decoder::new(&expected_data)
                        .decode::<CBORValue>()
                        .unwrap()
                );
                // If difference was not visible in the cbor::Nir, compare normally.
                assert_eq!(expr_data, expected_data);
            }
        }
        Ok(())
    }
    /// Check that the provided string matches the file contents. Writes to the corresponding file
    /// if it is missing.
    pub fn compare_ui(&self, x: impl Display) -> Result<()> {
        if !self.path().is_file() {
            return self.write_ui(x);
        }

        let expected = read_to_string(self.path())?;
        let expected = expected.replace("\r\n", "\n"); // Normalize line endings
        let msg = format!("{}\n", x);
        // TODO: git changes newlines on windows
        let msg = msg.replace("\r\n", "\n");
        if msg != expected {
            if Self::force_update() {
                self.write_ui(x)?;
            } else {
                assert_eq!(@display, expected, msg);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct TestFeature {
    /// Name of the module, used in the output of `cargo test`
    module_name: &'static str,
    /// Directory containing the tests files, relative to the base tests directory
    directory: &'static str,
    /// Relevant variant of `dhall::tests::SpecTestKind`
    variant: SpecTestKind,
    /// Type of the input file
    input_type: FileType,
    /// Type of the output file
    output_type: FileType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpecTestKind {
    ParserSuccess,
    ParserFailure,
    Printer,
    BinaryEncoding,
    BinaryDecodingSuccess,
    BinaryDecodingFailure,
    ImportSuccess,
    ImportFailure,
    SemanticHash,
    TypeInferenceSuccess,
    TypeInferenceFailure,
    Normalization,
    AlphaNormalization,
}

#[derive(Clone)]
struct SpecTest {
    kind: SpecTestKind,
    input: TestFile,
    output: TestFile,
}

#[derive(Debug, Clone)]
struct TestError(String);

impl std::fmt::Display for TestError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", &self.0)
    }
}
impl std::error::Error for TestError {}

fn dhall_files_in_dir<'a>(
    dir: &'a Path,
    take_ab_suffix: bool,
    filetype: FileType,
) -> impl Iterator<Item = String> + 'a {
    WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter_map(move |path| {
            let path = path.path().strip_prefix(dir).unwrap();
            let ext = path.extension()?;
            if *ext != OsString::from(filetype.to_ext()) {
                return None;
            }
            let path = path.to_string_lossy();
            let path = &path[..path.len() - 1 - ext.len()];
            let path = if take_ab_suffix && &path[path.len() - 1..] != "A" {
                return None;
            } else if take_ab_suffix {
                path[..path.len() - 1].to_owned()
            } else {
                path.to_owned()
            };
            Some(path)
        })
}

// Whether to overwrite the output files when our own output differs. This is set once in `main()`.
static UPDATE_TEST_FILES: AtomicBool = AtomicBool::new(false);

static LOCAL_TEST_PATH: &str = "tests/";
static TEST_PATHS: &[&str] = &["../dhall-lang/tests/", LOCAL_TEST_PATH];

static FEATURES: &'static [TestFeature] = &[
    TestFeature {
        module_name: "parser_success",
        directory: "parser/success/",
        variant: SpecTestKind::ParserSuccess,
        input_type: FileType::Text,
        output_type: FileType::Binary,
    },
    TestFeature {
        module_name: "parser_failure",
        directory: "parser/failure/",
        variant: SpecTestKind::ParserFailure,
        input_type: FileType::Text,
        output_type: FileType::UI,
    },
    TestFeature {
        module_name: "printer",
        directory: "parser/success/",
        variant: SpecTestKind::Printer,
        input_type: FileType::Text,
        output_type: FileType::UI,
    },
    TestFeature {
        module_name: "binary_encoding",
        directory: "parser/success/",
        variant: SpecTestKind::BinaryEncoding,
        input_type: FileType::Text,
        output_type: FileType::Binary,
    },
    TestFeature {
        module_name: "binary_decoding_success",
        directory: "binary-decode/success/",
        variant: SpecTestKind::BinaryDecodingSuccess,
        input_type: FileType::Binary,
        output_type: FileType::Text,
    },
    TestFeature {
        module_name: "binary_decoding_failure",
        directory: "binary-decode/failure/",
        variant: SpecTestKind::BinaryDecodingFailure,
        input_type: FileType::Binary,
        output_type: FileType::UI,
    },
    TestFeature {
        module_name: "import_success",
        directory: "import/success/",
        variant: SpecTestKind::ImportSuccess,
        input_type: FileType::Text,
        output_type: FileType::Text,
    },
    TestFeature {
        module_name: "import_failure",
        directory: "import/failure/",
        variant: SpecTestKind::ImportFailure,
        input_type: FileType::Text,
        output_type: FileType::UI,
    },
    TestFeature {
        module_name: "semantic_hash",
        directory: "semantic-hash/success/",
        variant: SpecTestKind::SemanticHash,
        input_type: FileType::Text,
        output_type: FileType::Hash,
    },
    TestFeature {
        module_name: "beta_normalize",
        directory: "normalization/success/",
        variant: SpecTestKind::Normalization,
        input_type: FileType::Text,
        output_type: FileType::Text,
    },
    TestFeature {
        module_name: "alpha_normalize",
        directory: "alpha-normalization/success/",
        variant: SpecTestKind::AlphaNormalization,
        input_type: FileType::Text,
        output_type: FileType::Text,
    },
    TestFeature {
        module_name: "type_inference_success",
        directory: "type-inference/success/",
        variant: SpecTestKind::TypeInferenceSuccess,
        input_type: FileType::Text,
        output_type: FileType::Text,
    },
    TestFeature {
        module_name: "type_inference_failure",
        directory: "type-inference/failure/",
        variant: SpecTestKind::TypeInferenceFailure,
        input_type: FileType::Text,
        output_type: FileType::UI,
    },
];

fn discover_tests_for_feature(feature: TestFeature) -> Vec<Trial> {
    let take_ab_suffix =
        feature.output_type != FileType::UI || feature.module_name == "printer";
    let input_suffix = if take_ab_suffix { "A" } else { "" };
    let output_suffix = if take_ab_suffix { "B" } else { "" };

    let mut tests = Vec::new();
    for base_path in TEST_PATHS {
        let base_path = Path::new(base_path);
        let tests_dir = base_path.join(feature.directory);
        for path in
            dhall_files_in_dir(&tests_dir, take_ab_suffix, feature.input_type)
        {
            // Ignore some tests if they are known to be failing or not meant to pass.
            let rel_path = Path::new(feature.directory)
                .join(&path)
                .to_string_lossy()
                .replace("\\", "/");
            let is_ignored = ignore_test(feature.variant, &rel_path);

            // Transform path into a valid Rust identifier
            let name =
                path.replace("\\", "_").replace("/", "_").replace("-", "_");

            let path = tests_dir.join(path);
            let path = path.to_string_lossy();

            let output_path = match feature.output_type {
                FileType::UI => {
                    // All ui outputs are in the local tests directory.
                    let path = PathBuf::from(LOCAL_TEST_PATH).join(
                        PathBuf::from(path.as_ref())
                            .strip_prefix(base_path)
                            .unwrap(),
                    );
                    path.to_str().unwrap().to_owned()
                }
                _ => path.as_ref().to_owned(),
            };

            let input = feature
                .input_type
                .construct(&format!("{}{}", path, input_suffix));
            let output = feature
                .output_type
                .construct(&format!("{}{}", output_path, output_suffix));

            let test = Trial::test(
                format!("{}::{}", feature.module_name, name),
                move || {
                    run_test_stringy_error(&SpecTest {
                        kind: feature.variant,
                        input,
                        output,
                    })
                    .map_err(Into::into)
                },
            );
            tests.push(test.with_ignored_flag(is_ignored));
        }
    }
    tests
}

/// Ignore some tests if they are known to be failing or not meant to pass.
/// `path` must be relative to the test directorie(s).
#[allow(clippy::nonminimal_bool)]
fn ignore_test(variant: SpecTestKind, path: &str) -> bool {
    use SpecTestKind::*;

    // This will never succeed because of a specificity of dhall-rust.
    let is_meant_to_fail = false
        // We don't support bignums
        || path == "binary-decode/success/unit/IntegerBigNegative"
        || path == "binary-decode/success/unit/IntegerBigPositive"
        || path == "binary-decode/success/unit/NaturalBig"
        || path == "semantic-hash/success/simple/integerToDouble"
        || path == "normalization/success/simple/integerToDouble"
        // These don't typecheck but we always tck before normalizing.
        || path == "alpha-normalization/success/unit/FunctionNestedBindingXXFree"
        || path == "normalization/success/unit/Sort"
        || path == "normalization/success/unit/WithOnOptionalNone"
        // ENV files are not tests — they provide environment configuration for other tests
        || path.ends_with("ENV");

    // Fails because of Windows-specific shenanigans.
    let fails_on_windows = false
        // TODO: git changes newlines on windows
        || (variant == ImportSuccess
            && (path == "import/success/unit/AsText"
                || path == "import/success/unit/QuotedPath"))
        || variant == ParserFailure
        || variant == TypeInferenceFailure
        // Paths on windows have backslashes; this breaks many things. This is undefined in the
        // spec; see https://github.com/dhall-lang/dhall-lang/issues/1032
        || (variant == ImportSuccess && path.contains("asLocation"))
        || path == "import/success/unit/MixImportModes"
        || variant == ImportFailure;

    // Only include in release tests.
    let is_too_slow = false;

    // This is a mistake in the spec, we should make a PR for it.
    let is_spec_error = false
        // The standard does not respect https://tools.ietf.org/html/rfc3986#section-5.2
        || path == "import/success/unit/asLocation/RemoteCanonicalize4";

    // Failing for now, we should fix that.
    let is_failing_for_now = false;

    (cfg!(debug_assertions) && is_too_slow)
        || (cfg!(windows) && fails_on_windows)
        || is_meant_to_fail
        || is_spec_error
        || is_failing_for_now
}

fn run_test_stringy_error(test: &SpecTest) -> std::result::Result<(), String> {
    let res = if env::var("CI_GRCOV").is_ok() {
        let test: SpecTest = test.clone();
        // Augment stack size when running with 0 inlining to avoid overflows
        std::thread::Builder::new()
            .stack_size(128 * 1024 * 1024)
            .spawn(move || run_test(&test))
            .unwrap()
            .join()
            .unwrap()
    } else {
        run_test(test)
    };
    res.map_err(|e| e.to_string())
}

fn run_test(test: &SpecTest) -> Result<()> {
    /// Like `Result::unwrap_err`, but returns an error instead of panicking.
    fn unwrap_err<T: Debug, E>(x: Result<T, E>) -> Result<E, TestError> {
        match x {
            Ok(x) => Err(TestError(format!("{:?}", x))),
            Err(e) => Ok(e),
        }
    }

    use self::SpecTestKind::*;
    let SpecTest {
        input: expr,
        output: expected,
        ..
    } = test;
    Ctxt::with_new(|cx| {
        match test.kind {
            ParserSuccess => {
                let expr = expr.parse()?;
                // This exercices both parsing and binary decoding
                expected.compare_debug(expr.to_expr())?;
            }
            ParserFailure => {
                use std::io;
                let err = unwrap_err(expr.parse())?;
                if let Some(err) = err.downcast_ref::<DhallError>() {
                    match err.kind() {
                        ErrorKind::Parse(_) => {}
                        ErrorKind::IO(e)
                            if e.kind() == io::ErrorKind::InvalidData => {}
                        e => {
                            return Err(TestError(format!(
                                "Expected parse error, got: {:?}",
                                e
                            ))
                            .into())
                        }
                    }
                }
                expected.compare_ui(err)?;
            }
            BinaryEncoding => {
                let expr = expr.parse()?;
                expected.compare_binary(expr.to_expr())?;
            }
            BinaryDecodingSuccess => {
                let expr = expr.parse()?;
                expected.compare_debug(expr.to_expr())?;
            }
            BinaryDecodingFailure => {
                let err = unwrap_err(expr.parse())?;
                expected.compare_ui(err)?;
            }
            Printer => {
                let parsed = expr.parse()?;
                // Round-trip pretty-printer
                let reparsed = Parsed::parse_str(&parsed.to_string())?;
                assert_eq!(reparsed, parsed);
                expected.compare_ui(parsed.to_expr())?;
            }
            ImportSuccess => {
                let expr_path = expr.path().to_string_lossy().to_string();
                // Some import tests expect resolved (not normalized) output
                let is_resolve_only = expr_path
                    .contains("AlternativeWithVariable")
                    || expr_path.contains("ImportRelativeToHome")
                    || expr_path.contains("DontCacheIfHash");
                if is_resolve_only {
                    let typed = expr.typecheck(cx)?;
                    expected.compare(typed.as_hir().to_expr_noopts(cx))?;
                } else {
                    let normalized = if expr_path.contains("cors/") {
                        expr.normalize_with_fetcher(
                            cx,
                            Box::new(make_cors_mock_fetcher()),
                        )?
                    } else if is_header_test(&expr_path) {
                        // Load ENV file if present
                        let env_file_path = expr_path.replace("A.dhall", "ENV");
                        let env_dhall_path = format!("{}.dhall", env_file_path);
                        let env_full_path = PathBuf::from(&env_dhall_path);
                        let raw_headers = if env_full_path.is_file() {
                            let env_content = read_to_string(&env_full_path)
                                .unwrap_or_default();
                            let env_vars = parse_env_tomap(&env_content);
                            // Set environment variables for this test
                            for (k, v) in &env_vars {
                                if k != "DHALL_HEADERS" {
                                    env::set_var(k, v);
                                }
                            }
                            env_vars.get("DHALL_HEADERS").cloned()
                        } else {
                            None
                        };
                        match raw_headers {
                            Some(dh) => expr
                                .normalize_with_fetcher_and_raw_origin_headers(
                                    cx,
                                    Box::new(make_headers_mock_fetcher()),
                                    dh,
                                )?,
                            None => expr.normalize_with_fetcher(
                                cx,
                                Box::new(make_headers_mock_fetcher()),
                            )?,
                        }
                    } else {
                        expr.normalize(cx)?
                    };
                    expected.compare(normalized.to_expr(cx))?;
                }
            }
            ImportFailure => {
                let expr_path = expr.path().to_string_lossy().to_string();
                let err = if expr_path.contains("cors/") {
                    unwrap_err(expr.resolve_with_fetcher(
                        cx,
                        Box::new(make_cors_mock_fetcher()),
                    ))?
                } else if is_header_test(&expr_path) {
                    // Load ENV file if present
                    let env_file_path = expr_path.replace(".dhall", "ENV");
                    let env_dhall_path = format!("{}.dhall", env_file_path);
                    let env_full_path = PathBuf::from(&env_dhall_path);
                    let raw_headers = if env_full_path.is_file() {
                        let env_content =
                            read_to_string(&env_full_path).unwrap_or_default();
                        let env_vars = parse_env_tomap(&env_content);
                        for (k, v) in &env_vars {
                            if k != "DHALL_HEADERS" {
                                env::set_var(k, v);
                            }
                        }
                        env_vars.get("DHALL_HEADERS").cloned()
                    } else {
                        None
                    };
                    match raw_headers {
                        Some(dh) => unwrap_err(
                            expr.resolve_with_fetcher_and_raw_origin_headers(
                                cx,
                                Box::new(make_headers_mock_fetcher()),
                                dh,
                            ),
                        )?,
                        None => unwrap_err(expr.resolve_with_fetcher(
                            cx,
                            Box::new(make_headers_mock_fetcher()),
                        ))?,
                    }
                } else {
                    unwrap_err(expr.resolve(cx))?
                };
                expected.compare_ui(err)?;
            }
            SemanticHash => {
                let expr = expr.normalize(cx)?.to_expr_alpha(cx);
                let hash = hex::encode(expr.sha256_hash()?);
                expected.compare_ui(format!("sha256:{}", hash))?;
            }
            TypeInferenceSuccess => {
                let ty = expr.typecheck(cx)?.get_type()?;
                // Per the spec, inferred types are compared up to α-equivalence.
                // Parse expected output and evaluate to Nir for α-comparison.
                // If evaluation fails (e.g., Sort), fall back to syntactic comparison.
                let actual_expr = ty.to_expr(cx);
                let expected_parsed = expected.parse()?;
                let alpha_match = expected_parsed
                    .skip_resolve(cx)
                    .ok()
                    .and_then(|r| r.typecheck(cx).ok())
                    .map(|t| t.normalize(cx))
                    .map(|n| ty.as_nir() == n.as_nir());
                match alpha_match {
                    Some(true) => {} // α-equivalent, pass
                    Some(false) => {
                        // Not equivalent — show diff
                        expected.compare(actual_expr)?;
                    }
                    None => {
                        // Can't normalize expected (e.g., Sort) — syntactic compare
                        expected.compare(actual_expr)?;
                    }
                }
            }
            TypeInferenceFailure => {
                let err = unwrap_err(expr.typecheck(cx))?;
                expected.compare_ui(err)?;
            }
            Normalization => {
                let expr = expr.normalize(cx)?;
                expected.compare(expr.to_expr(cx))?;
            }
            AlphaNormalization => {
                let expr = expr.normalize(cx)?.to_expr_alpha(cx);
                expected.compare(expr)?;
            }
        }
        Ok(())
    })
}

/// Build a `MockHttpFetcher` pre-loaded with the URLs needed by the CORS spec tests.
fn make_cors_mock_fetcher() -> dhall_engine::MockHttpFetcher {
    let cors_all = &[("access-control-allow-origin", "*")];
    let cors_github = &[(
        "access-control-allow-origin",
        "https://raw.githubusercontent.com",
    )];
    let no_cors: &[(&str, &str)] = &[];

    dhall_engine::MockHttpFetcher::new()
        // Level 1: GitHub URLs (parent is local → no CORS check needed, but we still
        // need to serve their content so the resolver can parse and chain-import).
        // We add CORS * headers so these also work when fetched from a remote parent
        // (e.g., the TwoHops test chains test.dhall-lang.org → github).
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/AllowedAll.dhall",
            "https://test.dhall-lang.org/cors/AllowedAll.dhall",
            cors_all,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/SelfImportRelative.dhall",
            "https://test.dhall-lang.org/cors/SelfImportRelative.dhall",
            cors_all,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/SelfImportAbsolute.dhall",
            "https://test.dhall-lang.org/cors/SelfImportAbsolute.dhall",
            cors_all,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/OnlyGithub.dhall",
            "https://test.dhall-lang.org/cors/OnlyGithub.dhall",
            cors_all,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/acee30866a179c9e9bb3fc02ec8be2883685eb14/tests/import/data/cors/Prelude.dhall",
            "https://prelude.dhall-lang.org/List/length",
            cors_all,
        )
        // Level 2: test.dhall-lang.org URLs (parent is github → CORS check applies)
        .with_url(
            "https://test.dhall-lang.org/cors/AllowedAll.dhall",
            "42",
            cors_all,
        )
        .with_url(
            "https://test.dhall-lang.org/cors/SelfImportRelative.dhall",
            "./AllowedAll.dhall",
            cors_all,
        )
        .with_url(
            "https://test.dhall-lang.org/cors/SelfImportAbsolute.dhall",
            "https://test.dhall-lang.org/cors/AllowedAll.dhall",
            cors_all,
        )
        .with_url(
            "https://test.dhall-lang.org/cors/OnlyGithub.dhall",
            "42",
            cors_github,
        )
        .with_url(
            "https://test.dhall-lang.org/cors/TwoHopsSuccess.dhall",
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/AllowedAll.dhall",
            cors_all,
        )
        .with_url(
            "https://test.dhall-lang.org/cors/NoCORS.dhall",
            "42",
            no_cors,
        )
        // TwoHopsFail: parent is test.dhall-lang.org, imports cross-origin from github
        // but github URL has no CORS header → should fail at second hop
        .with_url(
            "https://test.dhall-lang.org/cors/TwoHopsFail.dhall",
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/NoCORS.dhall",
            cors_all,
        )
        // Prelude URL (parent is github → CORS check applies)
        .with_url(
            "https://prelude.dhall-lang.org/List/length",
            "List/length",
            cors_all,
        )
        // CORS failure test URLs
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/NoCORS.dhall",
            "https://test.dhall-lang.org/cors/NoCORS.dhall",
            no_cors,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/OnlySelf.dhall",
            "https://test.dhall-lang.org/cors/OnlySelf.dhall",
            no_cors,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/OnlyOther.dhall",
            "https://test.dhall-lang.org/cors/OnlyOther.dhall",
            no_cors,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/Null.dhall",
            "https://test.dhall-lang.org/cors/Null.dhall",
            no_cors,
        )
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/5ff7ecd2411894dd9ce307dc23020987361d2d43/tests/import/data/cors/Empty.dhall",
            "https://test.dhall-lang.org/cors/Empty.dhall",
            no_cors,
        )
        .with_url(
            "https://test.dhall-lang.org/cors/OnlySelf.dhall",
            "42",
            &[("access-control-allow-origin", "https://test.dhall-lang.org")],
        )
        .with_url(
            "https://test.dhall-lang.org/cors/OnlyOther.dhall",
            "42",
            &[("access-control-allow-origin", "https://other.dhall-lang.org")],
        )
        .with_url(
            "https://test.dhall-lang.org/cors/Null.dhall",
            "42",
            &[("access-control-allow-origin", "null")],
        )
        .with_url(
            "https://test.dhall-lang.org/cors/Empty.dhall",
            "42",
            &[("access-control-allow-origin", "")],
        )
}

/// Build a `MockHttpFetcher` pre-loaded with the URLs needed by the import header spec tests.
/// The mock echoes back request headers for httpbin-like URLs and serves content for
/// test.dhall-lang.org URLs that require authentication headers.
fn make_headers_mock_fetcher() -> dhall_engine::MockHttpFetcher {
    let cors_all = &[("access-control-allow-origin", "*")];

    dhall_engine::MockHttpFetcher::new()
        // httpbin.org/user-agent: echo back the User-Agent header as JSON
        .with_dynamic_url(
            "https://httpbin.org/user-agent",
            |request_headers: &[(String, String)]| {
                let ua = request_headers
                    .iter()
                    .find(|(k, _)| k.to_lowercase() == "user-agent")
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("");
                format!("{{\n  \"user-agent\": \"{}\"\n}}\n", ua)
            },
            cors_all,
        )
        // httpbin.org/headers: echo back ALL custom headers as JSON
        .with_dynamic_url(
            "https://httpbin.org/headers",
            |request_headers: &[(String, String)]| {
                let entries: Vec<String> = request_headers
                    .iter()
                    .map(|(k, v)| format!("    \"{}\": \"{}\"", k, v))
                    .collect();
                format!("{{\n  \"headers\": {{\n{}\n  }}\n}}\n", entries.join(",\n"))
            },
            cors_all,
        )
        // test.dhall-lang.org/foo: returns ./bar (for headerForwarding test)
        .with_url(
            "https://test.dhall-lang.org/foo",
            "./bar",
            cors_all,
        )
        // test.dhall-lang.org/bar: returns True (for headerForwarding test)
        .with_url(
            "https://test.dhall-lang.org/bar",
            "True",
            cors_all,
        )
        // For noHeaderForwarding: GitHub URL that contains the customHeadersA.dhall content
        .with_url(
            "https://raw.githubusercontent.com/dhall-lang/dhall-lang/master/tests/import/success/customHeadersA.dhall",
            "https://httpbin.org/user-agent\n  using [ { mapKey = \"User-Agent\", mapValue = \"Dhall\" } ]\n  as Text",
            cors_all,
        )
}

/// Parse a Dhall `toMap { KEY = VALUE }` expression to extract environment variable pairs.
/// The values are themselves Dhall text literals.
fn parse_env_tomap(content: &str) -> std::collections::HashMap<String, String> {
    let mut result = std::collections::HashMap::new();
    // Use dhall to parse and evaluate
    Ctxt::with_new(|cx| {
        let parsed = match Parsed::parse_str(content) {
            Ok(p) => p,
            Err(_) => return,
        };
        let resolved = match parsed
            .resolve_with_fetcher(cx, Box::new(dhall_engine::DefaultFetcher))
        {
            Ok(r) => r,
            Err(_) => return,
        };
        let typed = match resolved.typecheck(cx) {
            Ok(t) => t,
            Err(_) => return,
        };
        let normalized = typed.normalize(cx);
        let expr = normalized.to_expr(cx);
        // The result should be a list of { mapKey = "...", mapValue = "..." }
        extract_env_vars_from_expr(&expr, &mut result);
    });
    result
}

/// Extract a plain text value from a TextLit expression (no interpolations).
fn text_lit_to_string(expr: &dhall::syntax::Expr) -> Option<String> {
    use dhall::syntax::ExprKind;
    match expr.kind() {
        ExprKind::TextLit(t) if t.tail().is_empty() => {
            Some(t.head().to_string())
        }
        _ => None,
    }
}

/// Extract env vars from a normalized Dhall expression representing `toMap { ... }`.
fn extract_env_vars_from_expr(
    expr: &dhall::syntax::Expr,
    result: &mut std::collections::HashMap<String, String>,
) {
    use dhall::syntax::{ExprKind, Label};
    let map_key: Label = "mapKey".into();
    let map_value: Label = "mapValue".into();
    match expr.kind() {
        ExprKind::NEListLit(items) => {
            for item in items {
                if let ExprKind::RecordLit(fields) = item.kind() {
                    let key = fields
                        .get(&map_key)
                        .and_then(|e| text_lit_to_string(e));
                    let value = fields
                        .get(&map_value)
                        .and_then(|e| text_lit_to_string(e));
                    if let (Some(k), Some(v)) = (key, value) {
                        result.insert(k, v);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Detect if a test path is a header test that needs mock HTTP support.
fn is_header_test(path: &str) -> bool {
    path.contains("customHeaders")
        || path.contains("headerForwarding")
        || path.contains("noHeaderForwarding")
        || path.contains("originHeaders")
        || path.contains("userHeaders")
}

fn main() {
    let tests = FEATURES
        .iter()
        .copied()
        .flat_map(discover_tests_for_feature)
        .collect();

    // Setup current directory to the root of the repository. Important for `as Location` tests.
    let root_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();
    env::set_current_dir(root_dir.as_path()).unwrap();

    // Set environment variable for import tests.
    env::set_var("DHALL_TEST_VAR", "6 * 7");

    // Configure cache for import tests
    let dhall_cache_dir = root_dir
        .join("dhall-lang")
        .join("tests")
        .join("import")
        .join("cache")
        .join("dhall");
    let random_id = rand::thread_rng()
        .sample_iter(Alphanumeric)
        .map(|b| b as char)
        .take(36)
        .collect::<String>();
    let cache_dir = format!("dhall-tests-{}", random_id);
    let cache_dir = env::temp_dir().join(cache_dir);
    std::fs::create_dir_all(&cache_dir).unwrap();
    fs_extra::dir::copy(&dhall_cache_dir, &cache_dir, &Default::default())
        .unwrap();
    env::set_var("XDG_CACHE_HOME", &cache_dir);

    let dhall_home_dir = root_dir
        .join("dhall")
        // TODO: point to the dhall-lang submodule and remove
        // local version of ImportRelativeToHome test once
        // dhall-lang/dhall-lang#1250 is accepted and available
        // in the dhall-lang submodule.
        .join("tests")
        .join("import")
        .join("home");

    #[cfg(target_family = "unix")]
    env::set_var("HOME", &dhall_home_dir);

    #[cfg(target_family = "windows")]
    env::set_var("USERPROFILE", &dhall_home_dir);

    // Whether to overwrite the output files when our own output differs.
    // Either set `UPDATE_TEST_FILES=1` (deprecated) or pass `--bless` as an argument to this test
    // runner. Eg: `cargo test --test spec -- -q --bless`.
    let bless = env::args().any(|arg| arg == "--bless")
        || env::var("UPDATE_TEST_FILES") == Ok("1".to_string());
    UPDATE_TEST_FILES.store(bless, Ordering::Release);

    let args = Arguments::from_iter(env::args().filter(|arg| arg != "--bless"));
    let res = libtest_mimic::run(&args, tests);

    std::fs::remove_dir_all(&cache_dir).unwrap();

    res.exit();
}
