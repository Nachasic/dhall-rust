use hashbrown::HashMap;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Error, ImportError};
#[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
use crate::semantics::Cache;
use crate::semantics::{check_hash, AlphaVar, ImportLocation, ImportLocationKind, VarEnv};
use crate::syntax::{Hash, ImportMode, Label, V};
use crate::{Ctxt, ImportId, ImportResultId, Typed};

/// Content returned by a fetch operation.
#[derive(Debug, Clone)]
pub enum ImportContent {
    /// UTF-8 text content (for Code and RawText modes).
    Text(String),
    /// Raw byte content (for RawBytes mode).
    Bytes(Vec<u8>),
}

/// HTTP response headers (lowercased header names).
/// Empty for local file and environment variable imports.
pub type ResponseHeaders = Vec<(String, String)>;

/// Full response from fetching an import.
#[derive(Debug, Clone)]
pub struct ImportResponse {
    /// The fetched content.
    pub content: ImportContent,
    /// Response headers from the fetch (relevant for remote HTTP imports).
    pub headers: ResponseHeaders,
}

impl ImportResponse {
    /// Create a text response with no headers (typical for local/env imports).
    pub fn text(content: String) -> Self {
        ImportResponse { content: ImportContent::Text(content), headers: Vec::new() }
    }
    /// Create a bytes response with no headers (typical for local binary files).
    pub fn bytes(content: Vec<u8>) -> Self {
        ImportResponse { content: ImportContent::Bytes(content), headers: Vec::new() }
    }
    /// Create a text response with headers (typical for remote HTTP imports).
    pub fn text_with_headers(content: String, headers: ResponseHeaders) -> Self {
        ImportResponse { content: ImportContent::Text(content), headers }
    }
}

/// Trait for import fetching. The fetcher is fully responsible for
/// resolving import paths and fetching their content — there is no
/// built-in fallback I/O in the `dhall` crate.
pub trait ImportFetcher {
    /// Resolve an import path relative to a base location.
    fn chain(
        &self,
        base: &ImportLocation,
        import: &crate::semantics::Import,
    ) -> Result<ImportLocation, Error>;

    /// Fetch content for a resolved location.
    fn fetch(&self, location: &ImportLocation, mode: ImportMode) -> Result<ImportResponse, Error>;
}

/// A fetcher that rejects all imports. Used by `skip_resolve`.
pub struct NoImports;

impl ImportFetcher for NoImports {
    fn chain(
        &self,
        base: &ImportLocation,
        import: &crate::semantics::Import,
    ) -> Result<ImportLocation, Error> {
        if matches!(base.kind(), ImportLocationKind::NoImport) {
            Err(ImportError::UnexpectedImport(import.clone()).into())
        } else {
            Err(ImportError::Missing.into())
        }
    }
    fn fetch(&self, _location: &ImportLocation, _mode: ImportMode) -> Result<ImportResponse, Error> {
        Err(ImportError::Missing.into())
    }
}

/// Environment for resolving names.
#[derive(Debug, Clone, Default)]
pub struct NameEnv {
    names: Vec<Label>,
}

pub type CyclesStack = Vec<ImportLocation>;

/// Environment for resolving imports
pub struct ImportEnv<'cx> {
    cx: Ctxt<'cx>,
    #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
    disk_cache: Option<Cache>,
    mem_cache: HashMap<ImportLocation, ImportResultId<'cx>>,
    stack: CyclesStack,
    fetcher: Box<dyn ImportFetcher>,
}

impl NameEnv {
    pub fn new() -> Self {
        NameEnv::default()
    }
    pub fn as_varenv(&self) -> VarEnv {
        VarEnv::from_size(self.names.len())
    }

    pub fn insert(&self, x: &Label) -> Self {
        let mut env = self.clone();
        env.insert_mut(x);
        env
    }
    pub fn insert_mut(&mut self, x: &Label) {
        self.names.push(x.clone())
    }
    pub fn remove_mut(&mut self) {
        self.names.pop();
    }

    pub fn unlabel_var(&self, var: &V) -> Option<AlphaVar> {
        let V(name, idx) = var;
        let (idx, _) = self
            .names
            .iter()
            .rev()
            .enumerate()
            .filter(|(_, n)| *n == name)
            .nth(*idx)?;
        Some(AlphaVar::new(idx))
    }
    pub fn label_var(&self, var: AlphaVar) -> V {
        let name = &self.names[self.names.len() - 1 - var.idx()];
        let idx = self
            .names
            .iter()
            .rev()
            .take(var.idx())
            .filter(|n| *n == name)
            .count();
        V(name.clone(), idx)
    }
}

impl<'cx> ImportEnv<'cx> {
    pub fn new(cx: Ctxt<'cx>, fetcher: Box<dyn ImportFetcher>) -> Self {
        ImportEnv {
            cx,
            #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
            disk_cache: Cache::new().ok(),
            mem_cache: Default::default(),
            stack: Default::default(),
            fetcher,
        }
    }

    pub fn fetcher(&self) -> &dyn ImportFetcher {
        &*self.fetcher
    }

    pub fn cx(&self) -> Ctxt<'cx> {
        self.cx
    }

    pub fn get_from_mem_cache(
        &self,
        location: &ImportLocation,
    ) -> Option<ImportResultId<'cx>> {
        Some(*self.mem_cache.get(location)?)
    }

    pub fn get_from_disk_cache(
        &self,
        hash: &Option<Hash>,
    ) -> Option<Typed<'cx>> {
        #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
        {
            let hash = hash.as_ref()?;
            let expr = self.disk_cache.as_ref()?.get(self.cx(), hash).ok()?;
            return Some(expr);
        }
        #[cfg(any(target_arch = "wasm32", not(feature = "std")))]
        { let _ = hash; None }
    }

    pub fn check_hash(
        &self,
        import: ImportId<'cx>,
        result: ImportResultId<'cx>,
    ) -> Result<(), Error> {
        check_hash(self.cx(), import, result)
    }

    pub fn write_to_mem_cache(
        &mut self,
        location: ImportLocation,
        result: ImportResultId<'cx>,
    ) {
        self.mem_cache.insert(location, result);
    }

    pub fn write_to_disk_cache(
        &self,
        hash: &Option<Hash>,
        result: ImportResultId<'cx>,
    ) {
        #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
        if let Some(disk_cache) = self.disk_cache.as_ref() {
            if let Some(hash) = hash {
                let expr = &self.cx()[result];
                let _ = disk_cache.insert(self.cx(), hash, expr);
            }
        }
        #[cfg(any(target_arch = "wasm32", not(feature = "std")))]
        { let _ = (hash, result); }
    }

    pub fn with_cycle_detection(
        &mut self,
        location: ImportLocation,
        do_resolve: impl FnOnce(&mut Self) -> Result<Typed<'cx>, Error>,
    ) -> Result<Typed<'cx>, Error> {
        if self.stack.contains(&location) {
            return Err(
                ImportError::ImportCycle(self.stack.clone(), location).into()
            );
        }
        // Push the current location on the stack
        self.stack.push(location);
        // Resolve the import recursively
        // WARNING: do not propagate errors here or the stack will get messed up.
        let result = do_resolve(self);
        // Remove location from the stack.
        self.stack.pop().unwrap();
        result
    }
}
