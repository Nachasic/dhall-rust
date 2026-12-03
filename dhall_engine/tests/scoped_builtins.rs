use dhall_engine::{types::*, Engine, NoImports};

// ── Handlers ─────────────────────────────────────────────────────────

struct DoubleNat;

impl<'cx> CustomBuiltinHandler<'cx> for DoubleNat {
    fn call(&self, args: &[Nir<'cx>], _cx: Ctxt<'cx>) -> Option<Nir<'cx>> {
        if args.len() != 1 {
            return None;
        }
        let n = u64::from_nir(&args[0])?;
        Some((n * 2).into_nir())
    }
}

struct AddOne;

impl<'cx> CustomBuiltinHandler<'cx> for AddOne {
    fn call(&self, args: &[Nir<'cx>], _cx: Ctxt<'cx>) -> Option<Nir<'cx>> {
        if args.len() != 1 {
            return None;
        }
        let n = u64::from_nir(&args[0])?;
        Some((n + 1).into_nir())
    }
}

struct Greet;

impl<'cx> CustomBuiltinHandler<'cx> for Greet {
    fn call(&self, args: &[Nir<'cx>], _cx: Ctxt<'cx>) -> Option<Nir<'cx>> {
        if args.len() != 1 {
            return None;
        }
        let name = String::from_nir(&args[0])?;
        Some(format!("Hello, {}!", name).into_nir())
    }
}

fn math_engine() -> Engine {
    Engine::new()
        .with_fetcher(NoImports)
        .with_scoped_builtin(
            "Math",
            "doubleNat",
            "Natural -> Natural",
            DoubleNat,
        )
        .with_scoped_builtin("Math", "addOne", "Natural -> Natural", AddOne)
}

// ── Basic scoped builtin tests ───────────────────────────────────────

#[test]
fn test_scoped_basic() {
    let engine = math_engine();
    assert_eq!(
        engine.eval_str("Math.doubleNat 21").unwrap().to_string(),
        "42"
    );
}

#[test]
fn test_scoped_second_field() {
    let engine = math_engine();
    assert_eq!(engine.eval_str("Math.addOne 41").unwrap().to_string(), "42");
}

#[test]
fn test_scoped_both_fields() {
    let engine = math_engine();
    let s = engine
        .eval_str("{ a = Math.doubleNat 5, b = Math.addOne 9 }")
        .unwrap()
        .to_string();
    assert!(s.contains("10") && s.contains("10"), "got: {}", s);
}

#[test]
fn test_scoped_chained() {
    let engine = math_engine();
    assert_eq!(
        engine
            .eval_str("Math.doubleNat (Math.addOne 4)")
            .unwrap()
            .to_string(),
        "10"
    );
}

#[test]
fn test_scoped_in_arithmetic() {
    let engine = math_engine();
    assert_eq!(
        engine
            .eval_str("Math.doubleNat 21 + Math.addOne 0")
            .unwrap()
            .to_string(),
        "43"
    );
}

#[test]
fn test_scoped_in_let() {
    let engine = math_engine();
    assert_eq!(
        engine
            .eval_str("let x = Math.doubleNat 10 in Math.addOne x")
            .unwrap()
            .to_string(),
        "21"
    );
}

#[test]
fn test_scoped_in_list() {
    let engine = math_engine();
    let s = engine
        .eval_str("[Math.doubleNat 1, Math.doubleNat 2, Math.addOne 5]")
        .unwrap()
        .to_string();
    assert!(
        s.contains('2') && s.contains('4') && s.contains('6'),
        "got: {}",
        s
    );
}

// ── Multiple scopes ──────────────────────────────────────────────────

#[test]
fn test_multiple_scopes() {
    let engine = Engine::new()
        .with_fetcher(NoImports)
        .with_scoped_builtin(
            "Math",
            "doubleNat",
            "Natural -> Natural",
            DoubleNat,
        )
        .with_scoped_builtin("Str", "greet", "Text -> Text", Greet);
    let s = engine
        .eval_str(r#"{ n = Math.doubleNat 5, g = Str.greet "world" }"#)
        .unwrap()
        .to_string();
    assert!(
        s.contains("10") && s.contains("Hello, world!"),
        "got: {}",
        s
    );
}

// ── Type error tests ─────────────────────────────────────────────────

#[test]
fn test_scoped_type_error_wrong_arg() {
    let engine = math_engine();
    let result = engine.eval_str(r#"Math.doubleNat "hello""#);
    assert!(result.is_err(), "expected type error, got: {:?}", result);
}

#[test]
fn test_scoped_type_error_missing_field() {
    let engine = math_engine();
    let result = engine.eval_str("Math.nonexistent 42");
    assert!(
        result.is_err(),
        "expected type error for missing field, got: {:?}",
        result
    );
}

// ── Conditional on scoped builtin ────────────────────────────────────

#[test]
fn test_scoped_conditional() {
    let engine = math_engine();
    let s = engine.eval_str(
        r#"if Natural/isZero (Math.doubleNat 5) then "zero" else "nonzero""#
    ).unwrap().to_string();
    assert_eq!(s, "\"nonzero\"", "got: {}", s);
}
