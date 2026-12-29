//! Policies checked against definitions.
//!
//! Every policy format parses into the span-carrying [`mttx_source::Node`] tree:
//! Apple profiles (XML property lists, signed or not), Apple declarations,
//! Apple YAML profiles, Windows YAML policies and Android policies. Linting
//! walks that tree against a [`Catalog`] of definitions for a [`Target`] and
//! returns [`Lint`]s located by JSON pointer, each with a suggested [`Fix`]
//! when one is known. Lints never block; validity (the file parses and
//! compiles) is separate.

mod catalog;
mod check;
mod compile;
mod document;
mod edit;
mod lint;
mod plist_node;
mod signature;
mod target;

pub use catalog::Catalog;
pub use check::{CheckedPolicy, check_policy};
pub use compile::{Invalid, WindowsCommand, WindowsPolicy, compile_apple_yaml, compile_windows};
pub use document::{DocumentKind, ParsedPolicy, parse_policy};
pub use edit::apply_edit;
pub use lint::{Edit, Fix, Lint, lint};
pub use plist_node::{parse_plist, unwrap_signed};
pub use signature::{SignatureStatus, Signer, trust_roots, verify_signature};
pub use target::{Platform, Target};
