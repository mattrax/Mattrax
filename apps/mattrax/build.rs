#![expect(
    clippy::disallowed_methods,
    reason = "a build script reads Cargo's build environment (debug assertions and MATTRAX_SKIP_WEB_BUILD), which is not a server setting"
)]

use std::env;
use std::path::Path;
use std::process::Command;

/// Rebuild the auth web UI in debug builds so `mattrax serve` never serves a
/// stale frontend. Release builds embed `web/dist` and expect the UI to have
/// been built beforehand (mirroring the release workflow).
fn build_web_ui(manifest_dir: &Path) {
    if env::var_os("MATTRAX_SKIP_WEB_BUILD").is_some() {
        return;
    }

    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("apps/mattrax is inside the workspace root");
    for path in [
        "apps/mattrax/web/src",
        "apps/mattrax/web/index.html",
        "apps/mattrax/web/package.json",
        "apps/mattrax/web/vite.config.ts",
        "packages/ui/src",
    ] {
        println!(
            "cargo:rerun-if-changed={}",
            workspace_root.join(path).display()
        );
    }

    let output = match Command::new("pnpm")
        .args(["--filter", "@mattrax/web", "build"])
        .current_dir(workspace_root)
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "cargo:warning=pnpm was not found; skipping the web UI build. Run `pnpm build` to refresh apps/mattrax/web/dist."
            );
            return;
        }
        Err(error) => panic!("could not run pnpm to build the web UI: {error}"),
    };
    if !output.status.success() {
        panic!(
            "could not build the web UI: {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=MATTRAX_SKIP_WEB_BUILD");
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    if env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        build_web_ui(manifest_dir);
        return;
    }
    if let Err(error) = ruse_static_build::bundle!(web, "web/dist") {
        panic!(
            "could not bundle the web UI: {error} (run `pnpm --filter @mattrax/web build` to build it)"
        );
    }
}
