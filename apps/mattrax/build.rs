use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=MATTRAX_VERSION");

    let version = env::var("MATTRAX_VERSION")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());

    println!("cargo:rustc-env=MATTRAX_VERSION={version}");

    if let Err(error) = ruse_static_build::bundle!(web, "web/dist") {
        panic!(
            "could not bundle the web UI: {error} (run `pnpm --filter @mattrax/web build` to build it)"
        );
    }
}
