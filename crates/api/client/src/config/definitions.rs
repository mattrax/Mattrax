//! Definition sources: fetched or read, bundled, cached, and attached to a resolved
//! configuration so each deployment uploads their bundles.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use http::header::ACCEPT;
use http::{HeaderValue, Method};
use mttx_config::{
    Asset, AssetFile, AssetPath, DefinitionSource, DefinitionSourceSpec, Resolved, parse_github,
};
use mttx_definitions::{Loaded, Source, bundle, load_bundle};
use mttx_domain::{Severity, Sha256};
use mttx_egress::{Policy, Request};
use serde::Deserialize;

use crate::error::Error;
use crate::host::context::Context;
use crate::host::files::Mode;
use crate::remote::transport::parse_url;

/// The release asset, and the file in a checkout, that holds a source's processed bundle.
const BUNDLE_FILE: &str = "definitions.json";

/// The cache index: a source's spec, mapped to the hash of its bundle.
const INDEX_FILE: &str = "index.json";

/// The operating system whose cache convention applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Windows,
    Other,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Other
        }
    }
}

/// Where definition bundles are cached for `os`: `$XDG_CACHE_HOME/mattrax/definitions` when that is
/// set, else the platform's cache directory. `env` gives a variable's value, or `None` when unset.
pub fn cache_dir_in(os: Os, env: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    if let Some(xdg) = env("XDG_CACHE_HOME") {
        return Ok(PathBuf::from(xdg).join("mattrax").join("definitions"));
    }
    let required = |name: &str| {
        env(name).ok_or_else(|| format!("{name} is not set; cannot locate the definitions cache"))
    };
    let base = match os {
        Os::MacOs => PathBuf::from(required("HOME")?)
            .join("Library")
            .join("Caches")
            .join("Mattrax"),
        Os::Windows => PathBuf::from(required("LOCALAPPDATA")?)
            .join("Mattrax")
            .join("cache"),
        Os::Other => PathBuf::from(required("HOME")?)
            .join(".cache")
            .join("mattrax"),
    };
    Ok(base.join("definitions"))
}

/// The definitions cache directory for this machine, from the process environment.
#[expect(
    clippy::disallowed_methods,
    reason = "production seam: reads the cache location once, from the process environment"
)]
pub fn cache_dir() -> Result<PathBuf, String> {
    cache_dir_in(Os::current(), |name| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
}

/// Attaches every definition source the configuration lists to `resolved`: each bundle is
/// written to `cache` by its hash, and uploaded with the deployment. Releases and commits are
/// immutable, so their bundles are reused from the cache without network. With `offline`, a
/// source that isn't cached is an error; a `path` source is always read from disk.
pub async fn attach(
    context: &Context,
    resolved: &mut Resolved,
    cache: &Path,
    offline: bool,
) -> Result<Vec<Source>, Error> {
    let mut index = Index::load(context, cache)?;
    let mut index_changed = false;
    let sites = resolved.definition_specs.clone();
    let mut definitions = Vec::with_capacity(sites.len());
    let mut sources = Vec::with_capacity(sites.len());
    for site in sites {
        let key = cache_key(&site.spec);
        let cached = key
            .as_deref()
            .and_then(|key| index.cached(context, cache, key));
        let (sha256, bytes, fetched) = match (cached, &key) {
            (Some((sha256, bytes)), _) => (sha256, bytes, false),
            (None, Some(_)) if offline => {
                return Err(Error::Other(format!(
                    "definition source {} is not cached; run `mttx validate` online once to fetch it",
                    describe(&site.spec)
                )));
            }
            (None, _) => {
                let bytes = fetch(context, cache, &site.spec, &site.base).await?;
                (Sha256::from_bytes(&bytes), bytes, true)
            }
        };
        let source = load_bundle(&bytes)
            .map_err(|message| Error::Other(format!("{}: {message}", describe(&site.spec))))?;
        if fetched {
            store(context, cache, &sha256, &bytes)?;
        }
        if let Some(key) = key
            && index.0.get(&key) != Some(&sha256)
        {
            index.0.insert(key, sha256.clone());
            index_changed = true;
        }

        let file = AssetFile {
            sha256: sha256.clone(),
            size: bytes.len() as u64,
            name: BUNDLE_FILE.to_owned(),
        };
        if !resolved
            .asset_paths
            .iter()
            .any(|asset| asset.file.sha256 == sha256)
        {
            resolved.asset_paths.push(AssetPath {
                path: cache_file(cache, &sha256),
                file: file.clone(),
            });
        }
        definitions.push(DefinitionSource {
            spec: site.spec,
            bundle: Asset { file },
        });
        sources.push(source);
    }
    if index_changed {
        index.save(context, cache)?;
    }
    resolved.config.definitions = definitions;
    Ok(sources)
}

/// The identity a source is cached under. Only releases and commits are cached: a `path`
/// source is read every time.
fn cache_key(spec: &DefinitionSourceSpec) -> Option<String> {
    match spec {
        DefinitionSourceSpec::Github { github } => Some(format!("github:{github}")),
        DefinitionSourceSpec::Git { git, rev, path } => Some(format!(
            "git:{git}@{rev}#{}",
            path.as_deref().unwrap_or_default()
        )),
        DefinitionSourceSpec::Path { .. } => None,
    }
}

fn describe(spec: &DefinitionSourceSpec) -> String {
    match spec {
        DefinitionSourceSpec::Github { github } => github.clone(),
        DefinitionSourceSpec::Git { git, rev, .. } => format!("{git}@{rev}"),
        DefinitionSourceSpec::Path { path } => path.clone(),
    }
}

/// A GitHub release, as far as definition sources care.
#[derive(Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
}

/// The releases of a GitHub repository, newest first.
pub async fn releases(context: &Context, owner: &str, repo: &str) -> Result<Vec<Release>, Error> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=100");
    let mut request = Request::new(Method::GET, parse_url(&url)?);
    request.headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    let response = context
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(Error::Http)?;
    if !response.status.is_success() {
        return Err(Error::Other(format!(
            "could not list the releases of {owner}/{repo}: {}",
            response.status
        )));
    }
    Ok(serde_json::from_slice(&response.body)?)
}

/// The bundle a source produces, as the bytes the server stores.
async fn fetch(
    context: &Context,
    cache: &Path,
    spec: &DefinitionSourceSpec,
    base: &Path,
) -> Result<Vec<u8>, Error> {
    match spec {
        DefinitionSourceSpec::Github { github } => release(context, github).await,
        DefinitionSourceSpec::Git { git, rev, path } => {
            let source = checkout(cache, git, rev, path.as_deref())?;
            Ok(bundle(&source))
        }
        DefinitionSourceSpec::Path { path } => {
            let source = load_dir(&base.join(path))?;
            Ok(bundle(&source))
        }
    }
}

async fn release(context: &Context, github: &str) -> Result<Vec<u8>, Error> {
    let source = parse_github(github).map_err(Error::Other)?;
    let url = format!(
        "https://github.com/{}/{}/releases/download/v{}/{BUNDLE_FILE}",
        source.owner, source.repo, source.version
    );
    let response = context
        .egress
        .send(Policy::Trusted, Request::new(Method::GET, parse_url(&url)?))
        .await
        .map_err(Error::Http)?;
    if !response.status.is_success() {
        return Err(Error::Other(format!(
            "could not download definition source {github} from {url}: {}",
            response.status
        )));
    }
    Ok(response.body.to_vec())
}

/// Clones `rev` of `git` into a directory beside the cache, reads the definitions under
/// `path`, and removes the checkout.
fn checkout(cache: &Path, git: &str, rev: &str, path: Option<&str>) -> Result<Source, Error> {
    let dir = cache.join(format!(
        "checkout-{}",
        Sha256::from_bytes(format!("{git}@{rev}").as_bytes()).as_hex()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let result = fetch_into(&dir, git, rev, path);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn fetch_into(dir: &Path, git: &str, rev: &str, path: Option<&str>) -> Result<Source, Error> {
    run_git(
        Command::new("git").arg("init").arg("--quiet").arg(dir),
        "git init",
    )?;
    run_git(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["fetch", "--quiet", "--depth", "1", git, rev]),
        &format!("git fetch {git} {rev}"),
    )?;
    run_git(
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["checkout", "--quiet", "FETCH_HEAD"]),
        &format!("git checkout {rev}"),
    )?;
    load_dir(&path.map_or_else(|| dir.to_path_buf(), |path| dir.join(path)))
}

fn run_git(command: &mut Command, what: &str) -> Result<(), Error> {
    let output = command
        .output()
        .map_err(|error| Error::Other(format!("could not run {what}: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    Err(Error::Other(format!(
        "{what} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    )))
}

/// Reads and checks the definition source in `root`, failing with its diagnostics.
fn load_dir(root: &Path) -> Result<Source, Error> {
    let Loaded {
        source,
        diagnostics,
    } = mttx_definitions::load_dir(root).map_err(|error| {
        Error::Other(format!(
            "could not read definitions in '{}': {error}",
            root.display()
        ))
    })?;
    match source {
        Some(source)
            if !diagnostics
                .iter()
                .any(|diagnostic| diagnostic.issue.severity == Severity::Error) =>
        {
            Ok(source)
        }
        _ => Err(Error::Config(diagnostics)),
    }
}

fn cache_file(cache: &Path, sha256: &Sha256) -> PathBuf {
    cache.join(format!("{sha256}.json"))
}

/// Writes a fetched bundle to the cache under its hash.
fn store(context: &Context, cache: &Path, sha256: &Sha256, bytes: &[u8]) -> Result<(), Error> {
    context
        .files
        .write(&cache_file(cache, sha256), bytes, Mode::Shared)
        .map_err(|error| Error::Other(format!("could not write the definitions cache: {error}")))
}

/// The cache index: each cached spec, with the hash of its bundle.
#[derive(Default)]
struct Index(BTreeMap<String, Sha256>);

impl Index {
    fn path(cache: &Path) -> PathBuf {
        cache.join(INDEX_FILE)
    }

    fn load(context: &Context, cache: &Path) -> Result<Self, Error> {
        match context.files.read(&Self::path(cache)) {
            Ok(bytes) => Ok(Self(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(Error::Other(format!(
                "could not read the definitions cache index: {error}"
            ))),
        }
    }

    fn save(&self, context: &Context, cache: &Path) -> Result<(), Error> {
        let bytes = serde_json::to_vec(&self.0)?;
        context
            .files
            .write(&Self::path(cache), &bytes, Mode::Shared)
            .map_err(|error| {
                Error::Other(format!(
                    "could not write the definitions cache index: {error}"
                ))
            })
    }

    /// The cached bundle for `key` and its hash, when its file is present and still has that hash.
    fn cached(&self, context: &Context, cache: &Path, key: &str) -> Option<(Sha256, Vec<u8>)> {
        let sha256 = self.0.get(key)?;
        let bytes = context.files.read(&cache_file(cache, sha256)).ok()?;
        (Sha256::from_bytes(&bytes) == *sha256).then(|| (sha256.clone(), bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_cache_home_wins_on_every_os() {
        for os in [Os::MacOs, Os::Windows, Os::Other] {
            let dir = cache_dir_in(os, |name| {
                (name == "XDG_CACHE_HOME").then(|| "/xdg".to_owned())
            });
            assert_eq!(
                dir,
                Ok(PathBuf::from("/xdg").join("mattrax").join("definitions"))
            );
        }
    }
}
