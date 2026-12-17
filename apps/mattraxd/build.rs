fn main() {
    println!("cargo:rerun-if-env-changed=MATTRAX_VERSION");

    let version = std::env::var("MATTRAX_VERSION")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());

    println!("cargo:rustc-env=MATTRAX_VERSION={version}");
}
