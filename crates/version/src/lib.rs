//! Compile-time version resolution shared by the Mattrax binaries and server.
//!
//! Resolving `MATTRAX_VERSION` at the call site through `option_env!` lets
//! rustc record the environment dependency directly, so changing the variable
//! rebuilds the crate without a `build.rs`.

/// Resolves a version override, ignoring surrounding ASCII whitespace and
/// empty values, or falls back to the crate version.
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

/// Resolves the compile-time Mattrax version for the calling crate.
///
/// The `option_env!` and `env!` macros expand in the calling crate so Cargo
/// tracks `MATTRAX_VERSION` as a dependency of that crate.
#[macro_export]
macro_rules! version {
    () => {
        $crate::resolve(option_env!("MATTRAX_VERSION"), env!("CARGO_PKG_VERSION"))
    };
}

#[cfg(test)]
mod tests {
    use super::resolve;

    #[test]
    fn resolves_overrides_like_the_former_build_script() {
        assert_eq!(resolve(None, "0.1.0"), "0.1.0");
        assert_eq!(resolve(Some(""), "0.1.0"), "0.1.0");
        assert_eq!(resolve(Some(" \n\t"), "0.1.0"), "0.1.0");
        assert_eq!(
            resolve(Some(" 1.2.3+sha.abcdef0\n"), "0.1.0"),
            "1.2.3+sha.abcdef0"
        );
    }
}
