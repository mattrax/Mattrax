#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "tests write a definition source to a temporary directory and fake the network"
)]

//! Attaching definition sources to a configuration: bundles are cached by hash and reused.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use mttx_client::Context;
use mttx_client::definitions::attach;
use mttx_config::{DiskFiles, resolve};
use mttx_definitions::{FORMAT, Manifest, Source, bundle};
use mttx_domain::Sha256;
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use support::{MemoryFiles, clock_at, context};

const RELEASE_URL: &str =
    "https://github.com/mattrax/configurations/releases/download/v1.0.0/definitions.json";

const ACCESS: &str = "tenant:\n  name: Acme\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n";

fn directory(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "mttx-client-definitions-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn write(path: &Path, contents: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn release_bundle() -> Vec<u8> {
    bundle(&Source {
        manifest: Manifest {
            format: FORMAT,
            name: "mattrax/configurations".to_owned(),
            version: "1.0.0".to_owned(),
            description: None,
        },
        definitions: Vec::new(),
    })
}

struct Releases {
    body: Vec<u8>,
    requests: Mutex<Vec<String>>,
}

impl Egress for Releases {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        self.requests.lock().unwrap().push(request.url.to_string());
        let body = Bytes::from(self.body.clone());
        Box::pin(async move {
            Ok(Response {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body,
            })
        })
    }
}

#[tokio::test]
async fn a_path_source_is_bundled_into_the_cache_and_attached() {
    let root = directory("path");
    write(
        &root.join("definitions/definitions.yaml"),
        "format: 1\nname: acme/definitions\nversion: 1.0.0\n",
    );
    let config = root.join("mattrax.yaml");
    write(
        &config,
        format!("{ACCESS}definitions:\n  - path: definitions\n"),
    );
    let cache = root.join("cache");
    let clock = clock_at(0);
    let files = Arc::new(MemoryFiles::new(clock.clone()));
    let mut resolved = resolve(&config, &DiskFiles).unwrap();

    let sources = attach(&context(files.clone(), clock), &mut resolved, &cache, false)
        .await
        .unwrap();

    assert_eq!(sources.len(), 1);
    let [definition] = resolved.config.definitions.as_slice() else {
        panic!("one definition source");
    };
    let sha256 = &definition.bundle.file.sha256;
    let stored = files
        .contents(&cache.join(format!("{sha256}.json")))
        .unwrap();
    assert_eq!(Sha256::from_bytes(&stored), *sha256);
    assert!(
        resolved
            .asset_paths
            .iter()
            .any(|asset| asset.file.sha256 == *sha256
                && asset.path == cache.join(format!("{sha256}.json")))
    );
}

#[tokio::test]
async fn a_release_is_fetched_once_and_then_reused_offline() {
    let root = directory("release");
    let config = root.join("mattrax.yaml");
    write(
        &config,
        format!("{ACCESS}definitions:\n  - github: mattrax/configurations@1.0.0\n"),
    );
    let cache = root.join("cache");
    let clock = clock_at(0);
    let files = Arc::new(MemoryFiles::new(clock.clone()));
    let releases = Arc::new(Releases {
        body: release_bundle(),
        requests: Mutex::new(Vec::new()),
    });
    let online = Context {
        egress: releases.clone(),
        ..context(files.clone(), clock.clone())
    };
    let mut fetched = resolve(&config, &DiskFiles).unwrap();
    attach(&online, &mut fetched, &cache, false).await.unwrap();
    assert_eq!(*releases.requests.lock().unwrap(), [RELEASE_URL]);

    let mut reused = resolve(&config, &DiskFiles).unwrap();
    attach(&context(files.clone(), clock), &mut reused, &cache, true)
        .await
        .unwrap();

    assert_eq!(releases.requests.lock().unwrap().len(), 1);
    assert_eq!(reused.config.definitions, fetched.config.definitions);
}

#[tokio::test]
async fn offline_refuses_a_release_that_is_not_cached() {
    let root = directory("uncached");
    let config = root.join("mattrax.yaml");
    write(
        &config,
        format!("{ACCESS}definitions:\n  - github: mattrax/configurations@1.0.0\n"),
    );
    let clock = clock_at(0);
    let files = Arc::new(MemoryFiles::new(clock.clone()));
    let mut resolved = resolve(&config, &DiskFiles).unwrap();

    let error = attach(
        &context(files, clock),
        &mut resolved,
        &root.join("cache"),
        true,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("is not cached"), "{error}");
}
