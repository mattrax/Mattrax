pub const fn resolve(
    override_version: Option<&'static str>,
    fallback: &'static str,
) -> &'static str {
    match override_version {
        Some(version) => {
            let version = version.trim_ascii();
            if version.is_empty() {
                fallback
            } else {
                version
            }
        }
        None => fallback,
    }
}
#[macro_export]
macro_rules! version {
    () => {
        $crate::resolve(option_env!("MATTRAX_VERSION"), env!("CARGO_PKG_VERSION"))
    };
}
