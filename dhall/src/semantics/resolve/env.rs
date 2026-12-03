use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use hashbrown::HashMap;

use crate::error::{Error, ImportError};
#[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
use crate::semantics::Cache;
use crate::semantics::{
    check_hash, AlphaVar, ImportLocation, ImportLocationKind, Nir, NirKind,
    VarEnv,
};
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
        ImportResponse {
            content: ImportContent::Text(content),
            headers: Vec::new(),
        }
    }
    /// Create a bytes response with no headers (typical for local binary files).
    pub fn bytes(content: Vec<u8>) -> Self {
        ImportResponse {
            content: ImportContent::Bytes(content),
            headers: Vec::new(),
        }
    }
    /// Create a text response with headers (typical for remote HTTP imports).
    pub fn text_with_headers(
        content: String,
        headers: ResponseHeaders,
    ) -> Self {
        ImportResponse {
            content: ImportContent::Text(content),
            headers,
        }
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
    /// `request_headers` contains custom HTTP headers (from `using` clause,
    /// origin headers, or forwarded headers) to send with the request.
    fn fetch(
        &self,
        location: &ImportLocation,
        mode: ImportMode,
        request_headers: &[(String, String)],
    ) -> Result<ImportResponse, Error>;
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
    fn fetch(
        &self,
        _location: &ImportLocation,
        _mode: ImportMode,
        _request_headers: &[(String, String)],
    ) -> Result<ImportResponse, Error> {
        Err(ImportError::Missing.into())
    }
}

/// Environment for resolving names.
#[derive(Debug, Clone, Default)]
pub struct NameEnv {
    names: Vec<Label>,
}

pub type CyclesStack = Vec<ImportLocation>;

/// Extract origin headers from a normalized Nir.
/// Expects: `List { mapKey : Text, mapValue : List { mapKey : Text, mapValue : Text } }`
fn extract_origin_headers_from_nir<'cx>(
    nir: &Nir<'cx>,
) -> Result<OriginHeadersMap, Error> {
    let mut result = OriginHeadersMap::default();
    match nir.kind() {
        NirKind::EmptyListLit(_) => return Ok(result),
        NirKind::NEListLit(items) => {
            for item in items {
                match item.kind() {
                    NirKind::RecordLit(fields) => {
                        let origin = fields
                            .get("mapKey")
                            .and_then(|v| match v.kind() {
                                NirKind::TextLit(t) => t.as_text(),
                                _ => None,
                            })
                            .ok_or_else(|| Error::from(ImportError::Missing))?;
                        let value_nir = fields
                            .get("mapValue")
                            .ok_or_else(|| Error::from(ImportError::Missing))?;
                        let mut headers = Vec::new();
                        match value_nir.kind() {
                            NirKind::NEListLit(header_items) => {
                                for header_item in header_items {
                                    match header_item.kind() {
                                        NirKind::RecordLit(hfields) => {
                                            let k = hfields
                                                .get("mapKey")
                                                .and_then(|v| match v.kind() {
                                                    NirKind::TextLit(t) => {
                                                        t.as_text()
                                                    }
                                                    _ => None,
                                                })
                                                .ok_or_else(|| {
                                                    Error::from(
                                                        ImportError::Missing,
                                                    )
                                                })?;
                                            let v = hfields
                                                .get("mapValue")
                                                .and_then(|v| match v.kind() {
                                                    NirKind::TextLit(t) => {
                                                        t.as_text()
                                                    }
                                                    _ => None,
                                                })
                                                .ok_or_else(|| {
                                                    Error::from(
                                                        ImportError::Missing,
                                                    )
                                                })?;
                                            headers.push((k, v));
                                        }
                                        _ => {
                                            return Err(
                                                ImportError::Missing.into()
                                            )
                                        }
                                    }
                                }
                            }
                            NirKind::EmptyListLit(_) => {}
                            _ => return Err(ImportError::Missing.into()),
                        }
                        result.insert(origin, headers);
                    }
                    _ => return Err(ImportError::Missing.into()),
                }
            }
        }
        _ => return Err(ImportError::Missing.into()),
    }
    Ok(result)
}

/// Tracks the parent import's request headers for header forwarding.
#[derive(Debug, Clone)]
pub struct ParentHeaders {
    /// The location of the parent import.
    pub location: ImportLocation,
    /// The request headers that were used to fetch the parent.
    pub headers: Vec<(String, String)>,
}

/// Origin-based headers configuration.
/// Maps `host:port` to a list of headers to apply to requests to that origin.
pub type OriginHeadersMap = HashMap<String, Vec<(String, String)>>;

/// How origin headers are provided to the resolver.
#[derive(Clone, Default)]
pub enum OriginHeadersSource {
    /// No origin headers.
    #[default]
    None,
    /// Pre-parsed origin headers map.
    Parsed(OriginHeadersMap),
    /// Raw DHALL_HEADERS expression string that needs to be evaluated lazily.
    /// The String is the Dhall expression text.
    Raw(String),
}

/// Environment for resolving imports
pub struct ImportEnv<'cx> {
    cx: Ctxt<'cx>,
    #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
    disk_cache: Option<Cache>,
    mem_cache: HashMap<ImportLocation, ImportResultId<'cx>>,
    stack: CyclesStack,
    fetcher: Box<dyn ImportFetcher>,
    /// Parent import's headers for header forwarding (same-origin only).
    parent_headers: Option<ParentHeaders>,
    /// Origin-based headers (pre-parsed or lazy).
    origin_headers: OriginHeadersMap,
    /// Raw DHALL_HEADERS string for lazy evaluation (set once, evaluated once).
    raw_origin_headers: Option<String>,
    /// Whether we've already attempted to evaluate raw origin headers.
    origin_headers_evaluated: bool,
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
            parent_headers: None,
            origin_headers: Default::default(),
            raw_origin_headers: None,
            origin_headers_evaluated: false,
        }
    }

    /// Create a new ImportEnv with origin headers pre-loaded.
    pub fn new_with_origin_headers(
        cx: Ctxt<'cx>,
        fetcher: Box<dyn ImportFetcher>,
        origin_headers: OriginHeadersMap,
    ) -> Self {
        ImportEnv {
            cx,
            #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
            disk_cache: Cache::new().ok(),
            mem_cache: Default::default(),
            stack: Default::default(),
            fetcher,
            parent_headers: None,
            origin_headers,
            raw_origin_headers: None,
            origin_headers_evaluated: true, // already parsed
        }
    }

    /// Create a new ImportEnv with a raw DHALL_HEADERS string for lazy evaluation.
    pub fn new_with_raw_origin_headers(
        cx: Ctxt<'cx>,
        fetcher: Box<dyn ImportFetcher>,
        raw_headers: String,
    ) -> Self {
        ImportEnv {
            cx,
            #[cfg(all(not(target_arch = "wasm32"), feature = "std"))]
            disk_cache: Cache::new().ok(),
            mem_cache: Default::default(),
            stack: Default::default(),
            fetcher,
            parent_headers: None,
            origin_headers: Default::default(),
            raw_origin_headers: Some(raw_headers),
            origin_headers_evaluated: false,
        }
    }

    pub fn fetcher(&self) -> &dyn ImportFetcher {
        &*self.fetcher
    }

    pub fn cx(&self) -> Ctxt<'cx> {
        self.cx
    }

    /// Get origin headers for a location (by matching host:port).
    pub fn get_origin_headers(
        &self,
        location: &ImportLocation,
    ) -> Vec<(String, String)> {
        #[cfg(not(target_arch = "wasm32"))]
        if let ImportLocationKind::Remote(url) = location.kind() {
            let host = url.host_str().unwrap_or("");
            let port = url.port_or_known_default().unwrap_or(443);
            let key = alloc::format!("{}:{}", host, port);
            if let Some(headers) = self.origin_headers.get(&key) {
                return headers.clone();
            }
            // Also check for forwarded headers from parent (same-origin)
            if let Some(ref parent) = self.parent_headers {
                if let ImportLocationKind::Remote(parent_url) =
                    parent.location.kind()
                {
                    if url.origin() == parent_url.origin() {
                        return parent.headers.clone();
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = location;
        Vec::new()
    }

    /// Evaluate the raw DHALL_HEADERS string (if set) and populate origin_headers.
    /// Returns Err if the expression contains remote imports or otherwise fails to evaluate.
    /// This must be called before the first import fetch.
    pub fn evaluate_raw_origin_headers(&mut self) -> Result<(), Error> {
        if self.origin_headers_evaluated {
            return Ok(());
        }
        self.origin_headers_evaluated = true;

        let raw = match self.raw_origin_headers.take() {
            Some(s) => s,
            None => return Ok(()),
        };

        // Parse the DHALL_HEADERS expression
        let expr = crate::syntax::parse_expr(&raw)?;
        let base_location = ImportLocation::dhall_code_of_unknown_origin();
        let parsed = crate::Parsed(expr, base_location);

        // Resolve — this will fail if it contains remote imports (because
        // remote→env is blocked by the sanity check, and evaluating env:DHALL_HEADERS
        // within env:DHALL_HEADERS creates a cycle)
        let resolved = super::resolve_with_env(self, parsed)?;

        // Typecheck and normalize
        let cx = self.cx;
        let typed = resolved.typecheck(cx)?;
        let normalized = typed.normalize(cx);
        let nir = normalized.as_nir();

        // Extract the origin headers map
        self.origin_headers = extract_origin_headers_from_nir(nir)?;
        Ok(())
    }

    /// Set parent headers for header forwarding.
    pub fn set_parent_headers(
        &mut self,
        location: ImportLocation,
        headers: Vec<(String, String)>,
    ) {
        self.parent_headers = Some(ParentHeaders { location, headers });
    }

    /// Take (remove) parent headers, returning the old value.
    pub fn take_parent_headers(&mut self) -> Option<ParentHeaders> {
        self.parent_headers.take()
    }

    /// Restore previously saved parent headers.
    pub fn restore_parent_headers(&mut self, headers: Option<ParentHeaders>) {
        self.parent_headers = headers;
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
        {
            let _ = hash;
            None
        }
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
        {
            let _ = (hash, result);
        }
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
