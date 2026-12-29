//! Definition sources, loaded the way `mttx` loads them: the same resolver,
//! `attach` and cache directory, so a source either tool fetched is reused by
//! the other. Loading runs on a background thread and reports back to the UI.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};
use std::thread;

use mttx_client::definitions::attach;
use mttx_client::{Context, Files, Mode};
use mttx_config::{
    ConfigFiles, DefinitionSourceSpec, DefinitionSpecSite, DiskFiles, Resolved, ResolvedConfig,
    TenantConfig, discover, resolve,
};
use mttx_definitions::Source;
use mttx_domain::{SystemClock, SystemEntropy};
use mttx_egress::{Egress, Error as EgressError, Policy, Request, ReqwestEgress, SendFuture};
use rune::{AppHandle, Tx};

use crate::state::State;

pub enum Origin {
    Standalone,
    Folder(Box<Resolved>),
}

/// Reads the configuration from memory when `text` is given for `config`, and from disk otherwise.
pub struct Overlay {
    config: PathBuf,
    text: Option<Vec<u8>>,
}

impl Overlay {
    pub fn new(config: &Path, text: Option<Vec<u8>>) -> Self {
        Self {
            config: config.to_path_buf(),
            text,
        }
    }

    fn in_memory(&self, path: &Path) -> bool {
        self.text.is_some() && path == self.config
    }
}

impl ConfigFiles for Overlay {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        match &self.text {
            Some(text) if path == self.config => Ok(text.clone()),
            _ => fs::read(path),
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        if self.in_memory(path) {
            return Ok(path.to_path_buf());
        }
        fs::canonicalize(path)
    }

    fn is_file(&self, path: &Path) -> io::Result<bool> {
        if self.in_memory(path) {
            return Ok(true);
        }
        Ok(fs::metadata(path)?.is_file())
    }
}

/// The default definition source, the one `mttx init` writes into a new configuration.
const STANDALONE_DEFINITIONS: &str = "mattrax/configurations@1.0.0-beta.1";

/// The resolved configuration a standalone session loads definitions for. It is
/// built directly rather than resolved from a file, since there is no tenant.
fn standalone_resolved() -> Result<Resolved, String> {
    let tenant: TenantConfig = serde_json::from_value(serde_json::json!({ "name": "Standalone" }))
        .map_err(|error| error.to_string())?;
    Ok(Resolved {
        config: ResolvedConfig {
            tenant,
            policies: Vec::new(),
            definitions: Vec::new(),
        },
        policy_paths: Vec::new(),
        secret_refs: Vec::new(),
        asset_paths: Vec::new(),
        definition_specs: vec![DefinitionSpecSite {
            spec: DefinitionSourceSpec::Github {
                github: STANDALONE_DEFINITIONS.to_owned(),
            },
            base: PathBuf::new(),
        }],
        sources: Vec::new(),
        warnings: Vec::new(),
    })
}

fn load(mut resolved: Resolved) -> Result<Vec<Source>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    let context = Context {
        clock: Arc::new(SystemClock),
        entropy: Arc::new(SystemEntropy),
        egress: Arc::new(LazyEgress::default()),
        files: Arc::new(FsFiles),
        credentials_path: PathBuf::new(),
        oidc_token: None,
        github_oidc: None,
        services_url: None,
    };
    let cache = mttx_client::definitions::cache_dir()?;
    runtime
        .block_on(attach(&context, &mut resolved, &cache, false))
        .map_err(|error| error.to_string())
}

/// The definitions of `origin`, loaded on the calling thread.
fn run(origin: Origin) -> Result<Vec<Source>, String> {
    match origin {
        Origin::Standalone => standalone_resolved().and_then(load),
        Origin::Folder(resolved) => load(*resolved),
    }
}

/// The resolved configuration in `dir`, found the way the window finds it when it opens a folder.
fn resolve_folder(dir: &Path) -> Result<Resolved, String> {
    let config =
        discover(&DiskFiles, dir).ok_or_else(|| format!("No mattrax.yaml in {}", dir.display()))?;
    resolve(&config, &Overlay::new(&config, None))
        .map_err(|_| "mattrax.yaml has errors, so its definitions were not loaded".to_owned())
}

/// A definition load started before the window exists: for the standalone session, or the folder
/// the editor was started with.
pub struct Preload {
    pub standalone: bool,
    pub receiver: Receiver<Result<Vec<Source>, String>>,
}

/// Starts loading the definitions of `initial` on a background thread, when the command line alone
/// says which they are: no path, or a folder. Other paths load once the window has opened.
pub fn preload(initial: Option<&Path>) -> Option<Preload> {
    let (standalone, folder) = match initial {
        None => (true, None),
        Some(dir) if dir.is_dir() => (false, Some(dir.to_path_buf())),
        Some(_) => return None,
    };
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = match folder {
            None => run(Origin::Standalone),
            Some(dir) => resolve_folder(&dir).and_then(load),
        };
        let _ = sender.send(result);
    });
    Some(Preload {
        standalone,
        receiver,
    })
}

/// Loads `origin`'s definitions on a background thread and hands the result to `finish_definitions`.
/// A `preloaded` load is awaited first; if it failed to report, `origin` is loaded instead.
pub fn spawn(
    handle: AppHandle<State>,
    generation: u64,
    origin: Origin,
    preloaded: Option<Receiver<Result<Vec<Source>, String>>>,
) {
    thread::spawn(move || {
        let result = match preloaded.map(|receiver| receiver.recv()) {
            Some(Ok(result)) => result,
            Some(Err(_)) | None => run(origin),
        };
        handle.update(move |state: &mut State, _tx: &mut Tx| {
            state.finish_definitions(generation, result);
        });
    });
}

/// The network seam, built on first use: a cached definition source never sends a request, so the
/// HTTP clients (and their TLS roots) are only paid for when one is fetched.
#[derive(Default)]
struct LazyEgress(OnceLock<Result<ReqwestEgress, String>>);

impl LazyEgress {
    fn client(&self) -> Result<&ReqwestEgress, EgressError> {
        match self.0.get_or_init(|| {
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            ReqwestEgress::new(concat!("mattrax-editor/", env!("CARGO_PKG_VERSION")))
                .map_err(|error| error.to_string())
        }) {
            Ok(egress) => Ok(egress),
            Err(error) => Err(EgressError::new(error.clone())),
        }
    }
}

impl Egress for LazyEgress {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        Box::pin(async move { self.client()?.send(policy, request).await })
    }
}

/// `mttx`'s files seam on the local disk.
struct FsFiles;

impl Files for FsFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8], _mode: Mode) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)
    }

    fn create_new(&self, path: &Path) -> io::Result<bool> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }
}
