fn main() {
    if let Err(error) = ruse_static_build::bundle!(web, "web/dist") {
        panic!(
            "could not bundle the web UI: {error} (run `pnpm --filter @mattrax/web build` to build it)"
        );
    }
}
