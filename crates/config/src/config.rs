//! The document itself and turning it into checked values.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::Error;
use crate::file::{FileRef, ValidatedFile};

/// `mattrax.yaml`: the deployment a CLI, daemon or server is configured from.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The `org:` block.
    pub org: Org,
    /// Directory relative [`FileRef`]s resolve against.
    ///
    /// Not part of the document: [`Config::load`] sets it to the config file's
    /// directory and [`Config::from_yaml`] takes it as an argument.
    #[serde(skip)]
    base: PathBuf,
}

impl Config {
    /// Parse a YAML document.
    ///
    /// Relative paths resolve against `base`, normally the directory holding
    /// the config file.
    pub fn from_yaml(yaml: &str, base: impl Into<PathBuf>) -> Result<Self, Error> {
        let mut config: Self = serde_norway::from_str(yaml).map_err(Error::Parse)?;
        config.base = base.into();
        Ok(config)
    }

    /// Read and parse a config file, resolving its paths against its directory.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let yaml = fs::read_to_string(path).map_err(|source| Error::Read {
            path: path.to_path_buf(),
            source,
        })?;

        Self::from_yaml(&yaml, path.parent().unwrap_or(Path::new(".")))
    }

    /// The directory relative paths resolve against.
    pub fn base(&self) -> &Path {
        if self.base.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &self.base
        }
    }

    /// Check every path the document references.
    ///
    /// Secrets are not part of the schema yet, so this is synchronous; when the
    /// first `!Secret` field lands it takes a [`crate::SecretStore`] and becomes
    /// async.
    pub fn resolve(&self) -> Result<Resolved, Error> {
        Ok(Resolved {
            org: self.org.resolve(self.base())?,
        })
    }
}

/// The `org:` block.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Org {
    /// Display name for the deployment.
    pub name: String,
    /// Who users are told to contact.
    pub support: Option<Support>,
    /// Image used for the org's branding.
    pub logo: Option<FileRef>,
}

impl Org {
    fn resolve(&self, base: &Path) -> Result<ResolvedOrg, Error> {
        Ok(ResolvedOrg {
            name: self.name.clone(),
            support: self.support.clone(),
            logo: match &self.logo {
                Some(logo) => Some(logo.validate("org.logo", base)?),
                None => None,
            },
        })
    }
}

/// The `org.support:` block.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Support {
    /// Address users can write to.
    pub email: String,
}

/// A config whose paths were found on disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// The resolved `org:` block.
    pub org: ResolvedOrg,
}

/// [`Org`], with [`FileRef`]s turned into [`ValidatedFile`]s.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedOrg {
    /// Display name for the deployment.
    pub name: String,
    /// Who users are told to contact.
    pub support: Option<Support>,
    /// The org's branding image, checked on disk.
    pub logo: Option<ValidatedFile>,
}
