//! The definition format, version 1.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The major version of the definition format this build understands.
pub const FORMAT: u64 = 1;

/// The file at the root of a definition source that names and versions it.
pub const MANIFEST_FILE: &str = "definitions.yaml";

/// A definition source: its manifest and every definition it contains.
///
/// A processed bundle is this value serialised as JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub manifest: Manifest,
    pub definitions: Vec<Definition>,
}

/// Names and versions a definition source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Major version of the definition format the source is written in.
    pub format: u64,
    /// Name of the source, such as `mattrax/configurations`.
    pub name: String,
    /// Semantic version of the source, such as `1.4.2`.
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Describes one configurable thing: an Apple payload or declaration, a
/// Windows CSP, an Android setting group or app configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    /// Unique within the source, such as `apple/com.apple.applicationaccess`.
    pub id: String,
    pub kind: DefinitionKind,
    /// What the definition configures: an Apple payload or declaration type,
    /// a Windows CSP path such as `Policy/Config/DeviceLock`, or an Android
    /// package name.
    pub target: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Link to upstream documentation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documentation: Option<String>,
    /// Where the definition applies. Settings inherit it.
    #[serde(default, skip_serializing_if = "Availability::is_empty")]
    pub availability: Availability,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Setting>,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DefinitionKind {
    /// A payload inside an Apple configuration profile.
    ApplePayload,
    /// An Apple declarative management declaration.
    AppleDeclaration,
    /// A Windows configuration service provider node and its children.
    WindowsCsp,
    /// Android settings applied by the Mattrax agent.
    AndroidSetting,
    /// An Android app's managed configuration.
    AndroidAppConfig,
    /// Part of a Mattrax configuration file.
    MattraxConfig,
}

/// One key and the value it accepts.
///
/// Constraints only apply to the types they make sense for; checks report any
/// that don't fit the type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// The key as written in the policy. Empty for array items.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(rename = "type")]
    pub value_type: ValueType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// Smallest allowed number, for `int` and `real`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// Largest allowed number, for `int` and `real`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// Shortest allowed length, for `string`, `data` and `array`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u64>,
    /// Longest allowed length, for `string`, `data` and `array`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    /// Regular expression a `string` must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    /// The only values allowed, for `int`, `real` and `string`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<Choice>,
    /// The type of each element, for `array`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<Setting>>,
    /// The keys inside, for `dict`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Setting>,
    /// Windows node details, for settings of a `windows_csp` definition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<WindowsNode>,
    /// Narrows where the setting applies, per platform, on top of the
    /// definition's availability.
    #[serde(default, skip_serializing_if = "Availability::is_empty")]
    pub availability: Availability,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ValueType {
    Bool,
    Int,
    Real,
    String,
    Data,
    Date,
    Array,
    Dict,
    /// Any value; not checked.
    Any,
}

/// One allowed value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub value: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// How a Windows CSP node is written in SyncML.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WindowsNode {
    pub format: WindowsFormat,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access: Vec<WindowsAccess>,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WindowsFormat {
    Int,
    Chr,
    Bool,
    B64,
    Xml,
    Float,
    Null,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WindowsAccess {
    Add,
    Get,
    Replace,
    Delete,
    Exec,
}

/// Where something applies, per platform. A platform that isn't listed is
/// unsupported, unless nothing is listed at all, which means no restriction is
/// known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Availability {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ios: Option<Box<AppleSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipados: Option<Box<AppleSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos: Option<Box<AppleSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tvos: Option<Box<AppleSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visionos: Option<Box<AppleSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watchos: Option<Box<AppleSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Box<WindowsSupport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android: Option<Box<AndroidSupport>>,
}

impl Availability {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Support on one Apple OS. Versions are dot-separated numbers, such as `17.4`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AppleSupport {
    /// `false` when a setting isn't available on this OS even though its
    /// definition is.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<String>,
    /// Only applies to supervised devices.
    #[serde(default, skip_serializing_if = "is_false")]
    pub supervised: bool,
    /// Only applies to devices enrolled through Automated Device Enrollment.
    #[serde(default, skip_serializing_if = "is_false")]
    pub automated_enrollment: bool,
    /// Only applies when the user approved MDM enrollment (macOS).
    #[serde(default, skip_serializing_if = "is_false")]
    pub user_approved: bool,
    /// Channels it can be sent on. Empty means unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_enrollment: Option<Allowance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_ipad: Option<Allowance>,
}

/// Support on Windows. Versions are build numbers, such as `10.0.22621`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WindowsSupport {
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<String>,
    /// Editions it works on. Empty means unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editions: Vec<WindowsEdition>,
    /// Channels it can be sent on. Empty means unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<Scope>,
}

/// Support on Android.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AndroidSupport {
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub supported: bool,
    /// Lowest API level it works on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<u32>,
    /// Management modes it works in. Empty means unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<AndroidMode>,
    /// `device` for the whole device, `user` for the work profile or user.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<Scope>,
}

/// Which management channel a setting is sent on.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Device,
    User,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Allowance {
    Allowed,
    Forbidden,
    Required,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WindowsEdition {
    Home,
    Pro,
    ProEducation,
    Enterprise,
    Education,
    IotEnterprise,
    Se,
    Holographic,
    Team,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AndroidMode {
    WorkProfile,
    DeviceOwner,
}

impl Default for AppleSupport {
    fn default() -> Self {
        Self {
            supported: true,
            introduced: None,
            deprecated: None,
            removed: None,
            supervised: false,
            automated_enrollment: false,
            user_approved: false,
            scopes: Vec::new(),
            user_enrollment: None,
            shared_ipad: None,
        }
    }
}

impl Default for WindowsSupport {
    fn default() -> Self {
        Self {
            supported: true,
            introduced: None,
            deprecated: None,
            removed: None,
            editions: Vec::new(),
            scopes: Vec::new(),
        }
    }
}

impl Default for AndroidSupport {
    fn default() -> Self {
        Self {
            supported: true,
            introduced: None,
            deprecated: None,
            removed: None,
            modes: Vec::new(),
            scopes: Vec::new(),
        }
    }
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}
