//! A deterministic in-memory import fetcher for testing.
//!
//! `MockHttpFetcher` wraps `DefaultFetcher` and intercepts remote URL fetches,
//! serving them from a pre-registered in-memory map. Local file and env var
//! imports are delegated to `DefaultFetcher`.
//!
//! This enables CORS and other network-dependent tests to run without
//! actual HTTP requests — suitable for CI and pure Nix builds.

use std::collections::BTreeMap;

use dhall::error::{Error, ImportError};
use dhall::semantics::{
    Import, ImportContent, ImportFetcher, ImportLocation, ImportLocationKind,
    ImportResponse, ResponseHeaders,
};
use dhall::syntax::ImportMode;

use crate::fetcher::DefaultFetcher;

/// A mock HTTP response entry.
#[derive(Debug, Clone)]
pub struct MockResponse {
    pub body: String,
    pub headers: ResponseHeaders,
}

/// A fetcher that intercepts remote HTTP fetches from a pre-registered map,
/// while delegating local file and env var resolution to `DefaultFetcher`.
pub struct MockHttpFetcher {
    mock_urls: BTreeMap<String, MockResponse>,
}

impl MockHttpFetcher {
    pub fn new() -> Self {
        MockHttpFetcher {
            mock_urls: BTreeMap::new(),
        }
    }

    /// Register a URL with a body and response headers.
    pub fn with_url(mut self, url: &str, body: &str, headers: &[(&str, &str)]) -> Self {
        self.mock_urls.insert(
            url.to_string(),
            MockResponse {
                body: body.to_string(),
                headers: headers
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
        );
        self
    }
}

impl Default for MockHttpFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ImportFetcher for MockHttpFetcher {
    fn chain(
        &self,
        base: &ImportLocation,
        import: &Import,
    ) -> Result<ImportLocation, Error> {
        // Delegate all path resolution to DefaultFetcher
        DefaultFetcher.chain(base, import)
    }

    fn fetch(
        &self,
        location: &ImportLocation,
        mode: ImportMode,
    ) -> Result<ImportResponse, Error> {
        match location.kind() {
            #[cfg(not(target_arch = "wasm32"))]
            ImportLocationKind::Remote(url) => {
                let url_str = url.as_str();
                match self.mock_urls.get(url_str) {
                    Some(resp) => {
                        let content = match mode {
                            ImportMode::RawBytes => {
                                ImportContent::Bytes(resp.body.as_bytes().to_vec())
                            }
                            _ => ImportContent::Text(resp.body.clone()),
                        };
                        Ok(ImportResponse {
                            content,
                            headers: resp.headers.clone(),
                        })
                    }
                    None => Err(ImportError::Missing.into()),
                }
            }
            // For local files and env vars, delegate to DefaultFetcher
            _ => DefaultFetcher.fetch(location, mode),
        }
    }
}
