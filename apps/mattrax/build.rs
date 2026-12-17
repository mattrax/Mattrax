use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=MATTRAX_VERSION");

    let version = env::var("MATTRAX_VERSION")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());

    println!("cargo:rustc-env=MATTRAX_VERSION={version}");

    emit_web_assets();
}

/// Generates the list of web UI files embedded into release builds.
///
/// Debug builds read `web/dist` from disk on each request, so they do not need
/// the frontend to be built before compiling the server. Release builds embed
/// the files at compile time and fail with a clear message when the frontend
/// has not been built.
fn emit_web_assets() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dist = manifest_dir.join("web/dist");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let release = env::var("PROFILE").as_deref() == Ok("release");

    println!("cargo:rerun-if-changed=web/dist");

    if !dist.is_dir() {
        if release {
            panic!(
                "{} is missing; build the web UI with `pnpm --filter @mattrax/web build` before building a release binary",
                dist.display()
            );
        }
        return;
    }

    let mut files = Vec::new();
    collect_files(&dist, &dist, &mut files);
    files.sort();

    let mut generated = String::new();
    generated.push_str("pub static WEB_ASSETS: &[ruse_static::EmbeddedFile] = &[\n");
    for relative in files {
        let absolute = dist.join(&relative);
        println!("cargo:rerun-if-changed={}", absolute.display());
        writeln!(
            generated,
            "    ruse_static::EmbeddedFile {{ path: {relative:?}, bytes: include_bytes!({:?}) }},",
            absolute.to_string_lossy()
        )
        .expect("writing to a String cannot fail");
    }
    generated.push_str("];\n");

    fs::write(out_dir.join("web_assets.rs"), generated)
        .expect("could not write the generated web asset list");
}

fn collect_files(root: &Path, directory: &Path, files: &mut Vec<String>) {
    println!("cargo:rerun-if-changed={}", directory.display());

    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => panic!("could not read {}: {error}", directory.display()),
    };

    for entry in entries {
        let entry = entry.expect("could not read a web asset directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, files);
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .expect("a walked path is inside the web dist directory")
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            files.push(relative);
        }
    }
}
