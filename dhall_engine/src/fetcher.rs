//! Default filesystem/HTTP/env import fetcher.
//!
//! This implements the standard Dhall import resolution behavior:
//! local files, environment variables, HTTP(S) remote imports.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use dhall::error::{Error, ImportError};
use dhall::semantics::{
    Canonicalize, Import, ImportContent, ImportFetcher, ImportLocation,
    ImportLocationKind, ImportResponse,
};
use dhall::syntax::{FilePath, FilePrefix, ImportMode, ImportTarget};

#[cfg(feature = "std")]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use url::Url;

/// The standard Dhall import fetcher: resolves local files, env vars, and HTTP imports.
pub struct DefaultFetcher;

/// A fetcher that tries `primary` first, falling back to `fallback` on error.
pub struct FallbackFetcher<A, B> {
    pub primary: A,
    pub fallback: B,
}

impl<A: ImportFetcher, B: ImportFetcher> ImportFetcher
    for FallbackFetcher<A, B>
{
    fn chain(
        &self,
        base: &ImportLocation,
        import: &Import,
    ) -> Result<ImportLocation, Error> {
        self.primary
            .chain(base, import)
            .or_else(|_| self.fallback.chain(base, import))
    }
    fn fetch(
        &self,
        location: &ImportLocation,
        mode: ImportMode,
        request_headers: &[(String, String)],
    ) -> Result<ImportResponse, Error> {
        self.primary
            .fetch(location, mode, request_headers)
            .or_else(|_| self.fallback.fetch(location, mode, request_headers))
    }
}

impl ImportFetcher for DefaultFetcher {
    fn chain(
        &self,
        base: &ImportLocation,
        import: &Import,
    ) -> Result<ImportLocation, Error> {
        // Makes no sense to chain an import if the current file is not dhall code.
        assert!(matches!(base.mode(), ImportMode::Code));
        if matches!(base.kind(), ImportLocationKind::NoImport) {
            return Err(ImportError::UnexpectedImport(import.clone()).into());
        }

        let kind = match &import.location {
            ImportTarget::Local(prefix, path) => {
                chain_local(base.kind(), *prefix, path)?
            }
            #[cfg(not(target_arch = "wasm32"))]
            ImportTarget::Remote(remote) => {
                // Remote-to-remote imports are allowed; CORS is enforced
                // after fetching in the resolver. Only block remote→local
                // and remote→env (handled separately below).
                let mut url = Url::parse(&format!(
                    "{}://{}",
                    remote.scheme, remote.authority
                ))?;
                use itertools::Itertools;
                url.set_path(&remote.path.file_path.iter().join("/"));
                url.set_query(remote.query.as_ref().map(String::as_ref));
                ImportLocationKind::Remote(url)
            }
            ImportTarget::Env(var_name) => {
                #[cfg(not(target_arch = "wasm32"))]
                if matches!(base.kind(), ImportLocationKind::Remote(..))
                    && !matches!(import.mode, ImportMode::Location)
                {
                    return Err(ImportError::SanityCheck.into());
                }
                ImportLocationKind::Env(var_name.clone())
            }
            ImportTarget::Missing => ImportLocationKind::Missing,
        };
        Ok(ImportLocation::new(kind, import.mode))
    }

    fn fetch(
        &self,
        location: &ImportLocation,
        mode: ImportMode,
        request_headers: &[(String, String)],
    ) -> Result<ImportResponse, Error> {
        match mode {
            ImportMode::RawBytes => {
                fetch_bytes(location.kind(), request_headers)
            }
            _ => fetch_text(location.kind(), request_headers),
        }
    }
}

#[cfg(feature = "std")]
fn chain_local(
    base: &ImportLocationKind,
    prefix: FilePrefix,
    path: &FilePath,
) -> Result<ImportLocationKind, Error> {
    Ok(match base {
        ImportLocationKind::Local(..)
        | ImportLocationKind::Env(..)
        | ImportLocationKind::Missing => {
            let dir = match base {
                ImportLocationKind::Local(path) => {
                    path.parent().unwrap().to_owned()
                }
                ImportLocationKind::Env(..) | ImportLocationKind::Missing => {
                    std::env::current_dir()?
                }
                _ => unreachable!(),
            };
            let mut dir: Vec<String> = dir
                .components()
                .map(|component| {
                    component.as_os_str().to_string_lossy().into_owned()
                })
                .collect();
            let root = match prefix {
                FilePrefix::Here => dir,
                FilePrefix::Parent => {
                    dir.push("..".to_string());
                    dir
                }
                FilePrefix::Absolute => vec![],
                FilePrefix::Home => vec![],
            };
            let path: Vec<_> = root
                .into_iter()
                .chain(path.file_path.iter().cloned())
                .collect();
            let path = (FilePath { file_path: path }).canonicalize().file_path;
            let prefix = match prefix {
                FilePrefix::Here | FilePrefix::Parent => ".",
                FilePrefix::Absolute => "/",
                FilePrefix::Home => "~",
            };
            let path =
                Some(prefix.to_string()).into_iter().chain(path).collect();
            ImportLocationKind::Local(path)
        }
        #[cfg(not(target_arch = "wasm32"))]
        ImportLocationKind::Remote(url) => {
            let mut url = url.clone();
            match prefix {
                FilePrefix::Here => {}
                FilePrefix::Parent => {
                    url = url.join("..")?;
                }
                FilePrefix::Absolute => panic!("error"),
                FilePrefix::Home => panic!("error"),
            }
            url = url.join(&path.file_path.join("/"))?;
            ImportLocationKind::Remote(url)
        }
        ImportLocationKind::NoImport => unreachable!(),
    })
}

#[cfg(not(feature = "std"))]
fn chain_local(
    _base: &ImportLocationKind,
    _prefix: FilePrefix,
    _path: &FilePath,
) -> Result<ImportLocationKind, Error> {
    Err(ImportError::Missing.into())
}

#[cfg(feature = "std")]
pub(crate) fn resolve_home(
    path: impl AsRef<std::path::Path>,
) -> Result<PathBuf, Error> {
    let mut f = PathBuf::new();
    match path.as_ref().strip_prefix("~") {
        Ok(rest) => {
            let home = home::home_dir()
                .ok_or_else(|| Error::from(ImportError::MissingHome))?;
            f.push(home);
            f.push(rest);
        }
        Err(_) => {
            f.push(path);
        }
    }
    Ok(f)
}

#[cfg(feature = "std")]
fn fetch_text(
    kind: &ImportLocationKind,
    request_headers: &[(String, String)],
) -> Result<ImportResponse, Error> {
    Ok(match kind {
        ImportLocationKind::Local(path) => {
            let path = resolve_home(path)?;
            ImportResponse::text(std::fs::read_to_string(path)?)
        }
        #[cfg(not(target_arch = "wasm32"))]
        ImportLocationKind::Remote(url) => {
            download_http(url.clone(), request_headers)?
        }
        ImportLocationKind::Env(var_name) => match std::env::var(var_name) {
            Ok(val) => ImportResponse::text(val),
            Err(_) => return Err(ImportError::MissingEnvVar.into()),
        },
        ImportLocationKind::Missing => return Err(ImportError::Missing.into()),
        ImportLocationKind::NoImport => unreachable!(),
    })
}

#[cfg(not(feature = "std"))]
fn fetch_text(
    _kind: &ImportLocationKind,
    _request_headers: &[(String, String)],
) -> Result<ImportResponse, Error> {
    Err(ImportError::Missing.into())
}

#[cfg(feature = "std")]
fn fetch_bytes(
    kind: &ImportLocationKind,
    request_headers: &[(String, String)],
) -> Result<ImportResponse, Error> {
    Ok(match kind {
        ImportLocationKind::Local(path) => {
            let path = resolve_home(path)?;
            ImportResponse::bytes(std::fs::read(path)?)
        }
        #[cfg(not(target_arch = "wasm32"))]
        ImportLocationKind::Remote(url) => {
            // For remote bytes, fetch as text and convert
            let resp = download_http(url.clone(), request_headers)?;
            match resp.content {
                ImportContent::Text(s) => ImportResponse {
                    content: ImportContent::Bytes(s.into_bytes()),
                    headers: resp.headers,
                },
                ImportContent::Bytes(_) => resp,
            }
        }
        ImportLocationKind::Env(var_name) => match std::env::var(var_name) {
            Ok(val) => ImportResponse::bytes(val.into_bytes()),
            Err(_) => return Err(ImportError::MissingEnvVar.into()),
        },
        ImportLocationKind::Missing => return Err(ImportError::Missing.into()),
        ImportLocationKind::NoImport => unreachable!(),
    })
}

#[cfg(not(feature = "std"))]
fn fetch_bytes(
    _kind: &ImportLocationKind,
    _request_headers: &[(String, String)],
) -> Result<ImportResponse, Error> {
    Err(ImportError::Missing.into())
}

#[cfg(all(not(target_arch = "wasm32"), feature = "std", feature = "reqwest"))]
pub(crate) fn download_http(
    url: Url,
    request_headers: &[(String, String)],
) -> Result<ImportResponse, Error> {
    let client = reqwest::blocking::Client::new();
    let mut req = client.get(url);
    for (key, value) in request_headers {
        req = req.header(key.as_str(), value.as_str());
    }
    let resp = req.send().unwrap();
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|(k, v)| {
            (k.as_str().to_owned(), v.to_str().unwrap_or("").to_owned())
        })
        .collect();
    let text = resp.text().unwrap();
    Ok(ImportResponse::text_with_headers(text, headers))
}

#[cfg(all(
    not(target_arch = "wasm32"),
    feature = "std",
    not(feature = "reqwest")
))]
pub(crate) fn download_http(
    _url: Url,
    _request_headers: &[(String, String)],
) -> Result<ImportResponse, Error> {
    panic!("Remote imports are disabled in this build of dhall-rust")
}
