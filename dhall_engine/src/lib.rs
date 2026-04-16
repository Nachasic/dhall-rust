//! Extensible evaluation engine for Dhall.
//!
//! Wraps the `dhall` crate to support custom builtin functions that
//! participate in normalization, and custom import resolution.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod conv;
pub mod fetcher;
pub mod parse;

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use dhall::ctxt::{CustomBuiltinEntry, CustomBuiltinHandler, ScopedBuiltinField, ScopedBuiltinGroup};
use dhall::semantics::{Hir, HirKind, ImportFetcher, Nir, NirKind, NzEnv, TyEnv, type_with};
use dhall::syntax::{ExprKind, Label};
use dhall::{Ctxt, Parsed};

pub use dhall::semantics::NoImports;
pub use fetcher::{DefaultFetcher, FallbackFetcher};

/// Re-export core dhall types needed by engine users.
pub mod types {
    pub use dhall::builtins::Builtin;
    pub use dhall::ctxt::CustomBuiltinHandler;
    pub use dhall::ctxt::{ScopedBuiltinField, ScopedBuiltinGroup};
    pub use dhall::operations::OpKind;
    pub use dhall::semantics::{Hir, HirKind, ImportFetcher, ImportLocation, ImportLocationKind, LocalPath, Nir, NirKind, NoImports, TextLit};
    pub use dhall::syntax::{Expr, ExprKind, ImportMode, Label, NumKind, Span};
    pub use dhall::{Ctxt, Normalized, Parsed, Resolved, Typed};
    pub use crate::conv::{DhallType, FromNir, IntoNir, NirExt, NirRecord, NirRecordBuilder};
    pub use crate::fetcher::{DefaultFetcher, FallbackFetcher};
    pub use crate::Lazy;
}

// ── Engine ───────────────────────────────────────────────────────────

pub struct Engine {
    fetcher: Option<Arc<dyn for<'cx> ImportFetcher>>,
    builtins: Vec<CustomBuiltinEntry>,
    scoped_builtins: Vec<ScopedBuiltinPending>,
}

/// Pending scoped builtin entry before grouping.
struct ScopedBuiltinPending {
    scope: String,
    field: String,
    type_sig: String,
    handler: Arc<dyn for<'cx> CustomBuiltinHandler<'cx>>,
}

impl Engine {
    pub fn new() -> Self {
        Engine { fetcher: None, builtins: Vec::new(), scoped_builtins: Vec::new() }
    }

    /// Set a custom import fetcher.
    pub fn with_fetcher(mut self, fetcher: impl ImportFetcher + 'static) -> Self {
        self.fetcher = Some(Arc::new(fetcher));
        self
    }

    /// Register a custom builtin with a Dhall type signature.
    pub fn with_builtin(
        mut self,
        name: &str,
        type_sig: &str,
        handler: impl for<'cx> CustomBuiltinHandler<'cx> + 'static,
    ) -> Self {
        self.builtins.push(CustomBuiltinEntry {
            name: name.to_owned(),
            type_sig: type_sig.to_owned(),
            handler: Arc::new(handler),
        });
        self
    }

    /// Register a scoped custom builtin under a namespace.
    ///
    /// ```ignore
    /// engine.with_scoped_builtin("Engine", "doubleNat", "Natural -> Natural", DoubleNat)
    /// ```
    ///
    /// This makes `Engine.doubleNat` available in Dhall expressions.
    /// Multiple calls with the same scope name are grouped into one record.
    pub fn with_scoped_builtin(
        mut self,
        scope: &str,
        field: &str,
        type_sig: &str,
        handler: impl for<'cx> CustomBuiltinHandler<'cx> + 'static,
    ) -> Self {
        self.scoped_builtins.push(ScopedBuiltinPending {
            scope: scope.to_owned(),
            field: field.to_owned(),
            type_sig: type_sig.to_owned(),
            handler: Arc::new(handler),
        });
        self
    }

    /// Collect pending scoped builtins into groups keyed by scope name.
    fn build_scoped_groups(&self) -> Vec<ScopedBuiltinGroup> {
        let mut map: Vec<(String, Vec<ScopedBuiltinField>)> = Vec::new();
        for p in &self.scoped_builtins {
            if let Some(group) = map.iter_mut().find(|(s, _)| s == &p.scope) {
                group.1.push(ScopedBuiltinField {
                    field_name: p.field.clone(),
                    type_sig: p.type_sig.clone(),
                    handler: Arc::clone(&p.handler),
                });
            } else {
                map.push((p.scope.clone(), vec![ScopedBuiltinField {
                    field_name: p.field.clone(),
                    type_sig: p.type_sig.clone(),
                    handler: Arc::clone(&p.handler),
                }]));
            }
        }
        map.into_iter()
            .map(|(scope_name, entries)| ScopedBuiltinGroup { scope_name, entries })
            .collect()
    }

    pub fn eval_str(&self, input: &str) -> Result<dhall::syntax::Expr, dhall::error::Error> {
        let entries = self.builtins.clone();
        let scoped_groups = self.build_scoped_groups();

        Ctxt::with_new_custom(entries, scoped_groups, |cx| {
            let parsed = Parsed::parse_str(input)?;
            let name_env = self.build_name_env(cx);
            let resolved = self.resolve_with_names(cx, parsed, &name_env)?;

            if self.builtins.is_empty() && self.scoped_builtins.is_empty() {
                let typed = resolved.typecheck(cx)?;
                return Ok(typed.normalize(cx).to_expr(cx));
            }

            let ty_env = self.build_ty_env(cx)?;
            let typed = resolved.typecheck_with_env(&ty_env)?;
            let nir = typed.eval_to_nir(&ty_env.to_nzenv());
            Ok(nir.to_expr(cx, Default::default()))
        })
    }

    fn build_name_env(&self, cx: Ctxt<'_>) -> dhall::semantics::NameEnv {
        let mut env = dhall::semantics::NameEnv::new();
        for b in &self.builtins {
            env.insert_mut(&Label::from(b.name.as_str()));
        }
        for i in 0..cx.scoped_group_count() {
            let group = cx.scoped_group(i);
            env.insert_mut(&Label::from(group.scope_name.as_str()));
        }
        env
    }

    fn build_ty_env<'cx>(&self, cx: Ctxt<'cx>) -> Result<TyEnv<'cx>, dhall::error::Error> {
        use hashbrown::HashMap;

        let mut ty_env = TyEnv::new(cx);
        for (i, b) in self.builtins.iter().enumerate() {
            let type_hir = Parsed::parse_str(&b.type_sig)?
                .skip_resolve(cx)?
                .typecheck(cx)?
                .as_hir()
                .clone();
            let ty = type_with(&ty_env, &type_hir, None)?.eval_to_type(&ty_env)?;
            let nir = Nir::from_kind(NirKind::CustomBuiltin(cx, i, Vec::new()));
            ty_env = ty_env.insert_value(&Label::from(b.name.as_str()), nir, ty);
        }
        // Inject scoped builtin groups as record-typed variables.
        for group_id in 0..cx.scoped_group_count() {
            let group = cx.scoped_group(group_id);
            let mut kts = HashMap::new();
            for entry in &group.entries {
                let field_type_hir = Parsed::parse_str(&entry.type_sig)?
                    .skip_resolve(cx)?
                    .typecheck(cx)?
                    .as_hir()
                    .clone();
                let field_ty_nir = type_with(&ty_env, &field_type_hir, None)?
                    .eval(&ty_env);
                kts.insert(Label::from(entry.field_name.as_str()), field_ty_nir);
            }
            let record_ty = Nir::from_kind(NirKind::RecordType(kts));
            let ty = record_ty.to_type(dhall::syntax::Const::Type);
            let nir = Nir::from_kind(NirKind::CustomBuiltinScope(cx, group_id));
            ty_env = ty_env.insert_value(
                &Label::from(group.scope_name.as_str()),
                nir,
                ty,
            );
        }
        Ok(ty_env)
    }

    fn make_fetcher(&self) -> Box<dyn ImportFetcher> {
        match &self.fetcher {
            Some(f) => Box::new(FallbackFetcher {
                primary: ArcFetcher(Arc::clone(f)),
                fallback: DefaultFetcher,
            }),
            None => Box::new(DefaultFetcher),
        }
    }

    fn resolve_with_names<'cx>(
        &self,
        cx: Ctxt<'cx>,
        p: Parsed,
        names: &dhall::semantics::NameEnv,
    ) -> Result<dhall::Resolved<'cx>, dhall::error::Error> {
        p.resolve_with_names_and_fetcher(cx, names, self.make_fetcher())
    }
}

impl Default for Engine {
    fn default() -> Self { Self::new() }
}

// ── Lazy evaluation ──────────────────────────────────────────────────

/// A lazy handle to a resolved, typechecked Dhall expression.
/// Fields and sub-expressions are only normalized on demand.
pub struct Lazy<'cx> {
    hir: Hir<'cx>,
    env: NzEnv<'cx>,
    cx: Ctxt<'cx>,
}

impl<'cx> Lazy<'cx> {
    /// Fully normalize this expression and return the resulting `Nir`.
    pub fn normalize(&self) -> Nir<'cx> {
        self.hir.eval(&self.env)
    }

    /// Fully normalize and convert to an `Expr`.
    pub fn to_expr(&self) -> dhall::syntax::Expr {
        self.normalize().to_expr(self.cx, Default::default())
    }

    /// If this is a record literal, return the field names without evaluating anything.
    pub fn field_names(&self) -> Option<Vec<String>> {
        match self.hir.kind() {
            HirKind::Expr(ExprKind::RecordLit(fields)) => {
                Some(fields.keys().map(|l| l.as_ref().to_owned()).collect())
            }
            _ => None,
        }
    }

    /// If this is a record literal, get a lazy handle to a single field.
    /// Returns `None` if not a record or the field doesn't exist.
    pub fn field(&self, name: &str) -> Option<Lazy<'cx>> {
        match self.hir.kind() {
            HirKind::Expr(ExprKind::RecordLit(fields)) => {
                let hir = fields.get(&Label::from(name))?.clone();
                Some(Lazy { hir, env: self.env.clone(), cx: self.cx })
            }
            _ => None,
        }
    }

    /// Access the underlying `Hir` for advanced traversal.
    pub fn as_hir(&self) -> &Hir<'cx> {
        &self.hir
    }

    /// Access the normalization environment.
    pub fn env(&self) -> &NzEnv<'cx> {
        &self.env
    }

    /// Access the context.
    pub fn cx(&self) -> Ctxt<'cx> {
        self.cx
    }
}

impl Engine {
    /// Parse, resolve, and typecheck the input, then hand a [`Lazy`] handle
    /// to the callback. Nothing is normalized until you explicitly ask for it.
    pub fn eval_lazy<T>(
        &self,
        input: &str,
        f: impl FnOnce(&Lazy<'_>) -> T,
    ) -> Result<T, dhall::error::Error> {
        let entries = self.builtins.clone();
        let scoped_groups = self.build_scoped_groups();

        Ctxt::with_new_custom(entries, scoped_groups, |cx| {
            let parsed = Parsed::parse_str(input)?;
            let name_env = self.build_name_env(cx);
            let resolved = self.resolve_with_names(cx, parsed, &name_env)?;

            let (hir, env) = if self.builtins.is_empty() && self.scoped_builtins.is_empty() {
                let typed = resolved.typecheck(cx)?;
                (typed.as_hir().clone(), NzEnv::new(cx))
            } else {
                let ty_env = self.build_ty_env(cx)?;
                let typed = resolved.typecheck_with_env(&ty_env)?;
                (typed.as_hir().clone(), ty_env.to_nzenv())
            };

            let lazy = Lazy { hir, env, cx };
            Ok(f(&lazy))
        })
    }
}

/// Wrapper to clone an Arc<dyn ImportFetcher> into a Box<dyn ImportFetcher>.
struct ArcFetcher(Arc<dyn for<'cx> ImportFetcher>);

impl ImportFetcher for ArcFetcher {
    fn chain(&self, base: &dhall::semantics::ImportLocation, import: &dhall::semantics::Import) -> Result<dhall::semantics::ImportLocation, dhall::error::Error> {
        self.0.chain(base, import)
    }
    fn fetch(&self, location: &dhall::semantics::ImportLocation) -> Result<String, dhall::error::Error> {
        self.0.fetch(location)
    }
}
