#![allow(clippy::expect_used)]
#![allow(
    clippy::disallowed_methods,
    reason = "tests write fixtures to a temporary directory and stamp them with the wall clock"
)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use mttx_config::{Asset, AssetFile, DefinitionSourceSpec, DiskFiles, resolve};
use mttx_domain::{SecretInfo, SecretName, SecretVersion, Sha256, TenantId, Timestamp};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let unique = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "mttx-config-test-{}-{}",
            std::process::id(),
            unique
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }

    fn write(&self, relative: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, contents).expect("write test file");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Bytes that start with a PNG signature, so they pass as an `icon`.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nlogo";

fn secret(name: &str) -> SecretName {
    SecretName::parse(name).expect("valid secret name")
}

fn first_code(diagnostics: &mttx_config::Diagnostics, code: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.issue.code == code)
}

#[test]
fn yaml_tags_and_files_resolve() {
    let dir = TempDir::new();
    dir.write("logo.bin", PNG);
    dir.write("support-name.txt", "Acme Support\n");
    let config_path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
  icon: !File ./logo.bin
  domain: Acme.example.
  support:
    name: !File ./support-name.txt
    email: !Secret support-email@1"#,
    );

    let resolved = resolve(&config_path, &DiskFiles).expect("config should resolve");

    assert_eq!(resolved.config.tenant.name, "Acme");
    let icon = resolved
        .config
        .tenant
        .icon
        .as_ref()
        .expect("icon should resolve");
    let expected_sha = Sha256::from_bytes(PNG);
    assert_eq!(icon.file.sha256, expected_sha);
    assert_eq!(icon.file.size, PNG.len() as u64);
    assert_eq!(icon.file.name, "logo.bin");
    assert_eq!(
        resolved.assets().cloned().collect::<Vec<_>>(),
        vec![icon.file.clone()]
    );

    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .map(|domain| domain.as_str()),
        Some("acme.example")
    );
    let support = resolved
        .config
        .tenant
        .support
        .as_ref()
        .expect("support should resolve");
    assert_eq!(support.name.as_plain(), Some("Acme Support\n"));
    assert_eq!(support.email.secret_name(), Some(&secret("support-email")));

    let names: Vec<_> = resolved
        .secret_refs
        .iter()
        .map(|site| site.name().clone())
        .collect();
    assert_eq!(names, vec![secret("support-email")]);
    assert!(
        resolved
            .secret_refs
            .iter()
            .all(|site| site.reference.version.get() == 1)
    );
    assert_eq!(resolved.sources.len(), 1);

    let missing = resolved.check_secrets(&[]);
    assert_eq!(missing.len(), 1);
    assert!(missing.iter().all(|d| d.issue.code == "missing-secret"));
    let rendered = missing.render();
    assert!(rendered.contains("missing-secret"));
    assert!(rendered.contains("mttx secret create support-email"));
}

#[test]
fn extends_merges_and_reports_conflicts() {
    let dir = TempDir::new();
    dir.write(
        "base.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
  support:
    name: Base Support
    email: support@example.com"#,
    );
    let merged_path = dir.write(
        "mattrax.yaml",
        r#"extends: ./base.yaml
tenant:
  id: tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV
  domain: example.com
"#,
    );

    let resolved = resolve(&merged_path, &DiskFiles).expect("merged config should resolve");
    assert_eq!(resolved.config.tenant.name, "Acme");
    assert_eq!(
        resolved.config.tenant.id,
        Some(TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("valid id"))
    );
    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .map(|domain| domain.as_str()),
        Some("example.com")
    );
    assert_eq!(resolved.sources.len(), 2);

    let conflict_path = dir.write(
        "conflict.yaml",
        r#"extends:
  - ./base.yaml
tenant:
  access:
    - provider: mattrax
      email: other@example.com
      role: administrator
  name: Other
"#,
    );
    let diagnostics = resolve(&conflict_path, &DiskFiles).expect_err("duplicate leaf must fail");
    let conflict = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.issue.code == "extends-conflict")
        .expect("extends-conflict diagnostic");
    assert_eq!(conflict.secondary.len(), 1);
    assert_eq!(conflict.secondary[0].label, "previously defined here");
    let rendered = diagnostics.render();
    assert!(rendered.contains("extends-conflict"));
    assert!(rendered.contains("base.yaml"));
    assert!(rendered.contains("conflict.yaml"));

    let array_conflict = dir.write(
        "array-conflict.yaml",
        r#"extends: ./base.yaml
tenant:
  access:
    - provider: mattrax
      email: other@example.com
      role: administrator"#,
    );
    let diagnostics = resolve(&array_conflict, &DiskFiles).expect_err("duplicate array must fail");
    assert!(first_code(&diagnostics, "extends-conflict"));
}

#[test]
fn extends_diamond_loads_shared_file_once() {
    let dir = TempDir::new();
    dir.write(
        "shared.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme"#,
    );
    dir.write(
        "left.yaml",
        r#"extends: ./shared.yaml
tenant:
  domain: example.com
"#,
    );
    dir.write(
        "right.yaml",
        r#"extends: ./shared.yaml
tenant:
  support:
    name: Support
    email: support@example.com
"#,
    );
    let root = dir.write(
        "mattrax.yaml",
        r#"extends:
  - ./left.yaml
  - ./right.yaml
"#,
    );

    let resolved = resolve(&root, &DiskFiles).expect("diamond extends should resolve");
    assert_eq!(resolved.config.tenant.name, "Acme");
    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .map(|domain| domain.as_str()),
        Some("example.com")
    );
    assert_eq!(resolved.sources.len(), 4);
}

#[test]
fn icon_must_be_an_image() {
    let dir = TempDir::new();
    dir.write("logo.txt", "not an image");
    let config_path = dir.write(
        "mattrax.yaml",
        "tenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme\n  icon: !File ./logo.txt\n",
    );

    let diagnostics = resolve(&config_path, &DiskFiles).expect_err("a text icon must fail");
    assert!(first_code(&diagnostics, "asset-not-image"));
}

#[test]
fn extends_cycle_is_an_error() {
    let dir = TempDir::new();
    dir.write("a.yaml", "extends: ./b.yaml\n");
    let b = dir.write("b.yaml", "extends: ./a.yaml\n");

    let diagnostics = resolve(&b, &DiskFiles).expect_err("cycle must fail");
    assert!(first_code(&diagnostics, "extends-cycle"));
    let rendered = diagnostics.render();
    assert!(rendered.contains("extends-cycle"));
    assert!(rendered.contains("a.yaml"));
    assert!(rendered.contains("b.yaml"));
}

#[test]
fn json_tags_resolve() {
    let dir = TempDir::new();
    dir.write("logo.bin", PNG);
    dir.write("support.txt", "Support team");
    let config_path = dir.write(
        "mattrax.json",
        r#"{
  "tenant": {
    "access": [{ "provider": "mattrax", "email": "admin@example.com", "role": "administrator" }],
    "name": "Acme",
    "icon": { "$file": "./logo.bin" },
    "domain": "acme.example",
    "support": {
      "name": { "$file": "./support.txt" },
      "email": { "$secret": "support-email", "version": 1 }
    }
  },
}"#,
    );

    let resolved = resolve(&config_path, &DiskFiles).expect("JSON config should resolve");
    let icon = resolved.config.tenant.icon.as_ref().expect("icon");
    assert_eq!(icon.file.sha256, Sha256::from_bytes(PNG));
    assert_eq!(icon.file.size, PNG.len() as u64);
    assert_eq!(icon.file.name, "logo.bin");
    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .map(|domain| domain.as_str()),
        Some("acme.example")
    );
    let support = resolved.config.tenant.support.as_ref().expect("support");
    assert_eq!(support.name.as_plain(), Some("Support team"));
    assert_eq!(support.email.secret_name(), Some(&secret("support-email")));
    assert_eq!(resolved.secret_refs.len(), 1);

    let value = serde_json::to_value(&resolved.config).expect("serialize config");
    assert_eq!(value["tenant"]["icon"]["$file"]["name"], "logo.bin");
    assert_eq!(value["tenant"]["domain"], "acme.example");
    let asset: Asset =
        serde_json::from_value(value["tenant"]["icon"].clone()).expect("asset roundtrip");
    assert_eq!(
        asset.file,
        AssetFile {
            sha256: Sha256::from_bytes(PNG),
            size: PNG.len() as u64,
            name: "logo.bin".to_owned(),
        }
    );
}

#[test]
fn unknown_and_reserved_tags_are_reported() {
    let dir = TempDir::new();
    let unknown_tag = dir.write(
        "unknown-tag.yaml",
        r#"tenant:
  name: !Bogus Acme
"#,
    );
    let diagnostics = resolve(&unknown_tag, &DiskFiles).expect_err("unknown tag must fail");
    assert!(first_code(&diagnostics, "unknown-tag"));
    let rendered = diagnostics.render();
    assert!(rendered.contains("unknown-tag"));
    assert!(rendered.contains("!Bogus"));

    let reserved = dir.write(
        "reserved.json",
        r#"{
  "tenant": {
    "name": "Acme",
    "domain": { "$mystery": "value" }
  }
}"#,
    );
    let diagnostics = resolve(&reserved, &DiskFiles).expect_err("reserved key must fail");
    assert!(first_code(&diagnostics, "reserved-key"));
    let rendered = diagnostics.render();
    assert!(rendered.contains("reserved-key"));
    assert!(rendered.contains("$mystery"));

    let bad_secret = dir.write(
        "bad-secret.yaml",
        r#"tenant:
  name: Acme
  domain: !Secret INVALID
"#,
    );
    let diagnostics = resolve(&bad_secret, &DiskFiles).expect_err("invalid secret name must fail");
    assert!(first_code(&diagnostics, "invalid-tag"));
}

#[test]
fn schema_errors_point_at_the_offending_field() {
    let dir = TempDir::new();
    let config_path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  name: Acme
  support:
    name: Support
    emial: support@example.com
"#,
    );
    let diagnostics = resolve(&config_path, &DiskFiles).expect_err("typo must fail");
    let schema = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.issue.code == "schema")
        .expect("schema diagnostic");
    assert!(
        schema.issue.message.contains("unknown field") && schema.issue.message.contains("emial"),
        "unexpected message: {}",
        schema.issue.message
    );
    assert_eq!(schema.primary.start.line, 5);
    assert!(diagnostics.render().contains("error[schema]"));

    let type_error = dir.write("wrong-type.yaml", "tenant:\n  name: 42\n");
    let diagnostics = resolve(&type_error, &DiskFiles).expect_err("wrong type must fail");
    let schema = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.issue.code == "schema")
        .expect("schema diagnostic");
    assert_eq!(schema.primary.start.line, 2);
}

#[test]
fn missing_file_diagnostic_renders_code_file_and_line() {
    let dir = TempDir::new();
    let config_path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  name: Acme
  icon: !File ./missing.png
"#,
    );
    let diagnostics = resolve(&config_path, &DiskFiles).expect_err("missing file must fail");
    let missing = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.issue.code == "missing-file")
        .expect("missing-file diagnostic");
    assert_eq!(missing.primary.start.line, 3);

    let rendered = diagnostics.render();
    assert!(rendered.contains("missing-file"));
    assert!(rendered.contains("mattrax.yaml"));
    assert!(rendered.contains("3:"));
    assert!(rendered.contains("missing.png"));
}

#[test]
fn not_a_file_and_non_utf8_are_reported() {
    let dir = TempDir::new();
    fs::create_dir_all(dir.path("folder")).expect("create folder");
    let config_path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  name: Acme
  icon: !File ./folder
"#,
    );
    let diagnostics = resolve(&config_path, &DiskFiles).expect_err("directory must fail");
    assert!(first_code(&diagnostics, "not-a-file"));

    dir.write("text.bin", [0xff, 0xfe, 0xfd]);
    let config_path = dir.write(
        "non-utf8.yaml",
        r#"tenant:
  name: !File ./text.bin
"#,
    );
    let diagnostics = resolve(&config_path, &DiskFiles).expect_err("binary text must fail");
    assert!(first_code(&diagnostics, "non-utf8"));
}

#[test]
fn apple_policies_conditions_and_warnings() {
    let dir = TempDir::new();
    dir.write(
        "policies/hello_android.yaml",
        "type: android\npayload:\n  cameraDisabled: true\n",
    );
    dir.write(
        "policies/apple/wifi.mobileconfig",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>PayloadContent</key>
  <array>
    <dict>
      <key>PayloadType</key>
      <string>com.apple.wifi.managed</string>
      <key>SSID_STR</key>
      <string>Acme</string>
    </dict>
  </array>
  <key>PayloadDisplayName</key>
  <string>Wi-Fi</string>
  <key>PayloadIdentifier</key>
  <string>com.acme.wifi</string>
  <key>PayloadType</key>
  <string>Configuration</string>
  <key>PayloadUUID</key>
  <string>12345678-1234-1234-1234-123456789ABC</string>
  <key>PayloadVersion</key>
  <integer>1</integer>
</dict>
</plist>
"#,
    );
    dir.write(
        "policies/apple/restrictions.mobileconfig",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadIdentifier</key><string>com.acme.restrictions</string>
  <key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABD</string>
  <key>PayloadVersion</key><integer>1</integer>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.applicationaccess</string>
  </dict></array>
</dict></plist>
"#,
    );
    dir.write(
        "policies/apple/decl.json",
        r#"{"Type":"com.apple.configuration.custom","Payload":{"Enabled":true}}"#,
    );
    dir.write(
        "policies/apple/root.pem",
        "-----BEGIN CERTIFICATE-----\nMIIEGDCCAwCgAwIBAgIIBLn7ZZFKmGkwDQYJKoZIhvcNAQELBQAwYjELMAkGA1UE\nBhMCVVMxEzARBgNVBAoTCkFwcGxlIEluYy4xJjAkBgNVBAsTHUFwcGxlIENlcnRp\nZmljYXRpb24gQXV0aG9yaXR5MRYwFAYDVQQDEw1BcHBsZSBSb290IENBMB4XDTEz\nMDUyNDE3NDMzN1oXDTI4MDUyNDE3NDMzN1owgYwxQDA+BgNVBAMMN0FwcGxlIEFw\ncGxpY2F0aW9uIEludGVncmF0aW9uIDIgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkx\nJjAkBgNVBAsMHUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9yaXR5MRMwEQYDVQQK\nDApBcHBsZSBJbmMuMQswCQYDVQQGEwJVUzCCASIwDQYJKoZIhvcNAQEBBQADggEP\nADCCAQoCggEBALhIoWdsVgid5XDFRvSvheO9Ot6h59moNjwZYqV8FaBHs2uBGxCs\n/th05g41sFhPdNij/u0t7qRzJVnUltwmz50ni1Sc3JKx4DMSGGKZyLmvNhikaoGR\npxVt3d0PLcwFgR19EMwpiaPJDJmqouzZAWdpBwI8F79EKCSxxCw11rECAAgl71Cn\nB9slxsNPb1uHvirxk6fUbF6yOS4EqeFtHDuuOXE/BPO59FedIwBPmYNen/AMAVi+\ntdHs17J+wmXi8ew8pvxu21az7goGsgtLyaLw8TH2rt41bMOAXlBjkLa6bVzA458m\ng0od3pupsFpv+5trgezd3zLe/C5Cosp4WtcCAwEAAaOBpjCBozAdBgNVHQ4EFgQU\n9758IWCR2z0be9g6MoFp355sf5swDwYDVR0TAQH/BAUwAwEB/zAfBgNVHSMEGDAW\ngBQr0GlHlHYJ/vRrjS5ApvdHTX8IXjAuBgNVHR8EJzAlMCOgIaAfhh1odHRwOi8v\nY3JsLmFwcGxlLmNvbS9yb290LmNybDAOBgNVHQ8BAf8EBAMCAQYwEAYKKoZIhvdj\nZAYCAwQCBQAwDQYJKoZIhvcNAQELBQADggEBAJXNjf2kXfXxwIdJh92zM5OthBLQ\nIZPj2dbarwkigmANPFlC8S0Bk7Y///Qq9O4VanjBLvs7TBCuZUPLz6gO6z03kEUv\nCEqNqIhrGRcR4prb72e4B/Hk2IYLcXfT84ngr6TqKAWkPzR5ZTaDVBJBcdcdEiHc\nUFVFzo6899xV0LPKKFGsc1EHrHl/i26SoDcJYTEvodG66+FcN8DY0RsM5+AQUkKk\nlH+L9mAiYHygwD/BlYXVwidjsGJWme0l9MyImZncVBwXBQG3eeiBhThAwrkI7U1i\n1Cv2KQbxZ6HhHQWNcgx3DvaglCtRiBKEU/LzkgkIhPPov6ETJs/8F5I3u0A=\n-----END CERTIFICATE-----\n",
    );
    let config_path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
policies:
  - policies/hello_android.yaml
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/restrictions.mobileconfig
    raw: true
  - path: policies/apple/decl.json
    kind: declaration
  - path: policies/apple/root.pem
    kind: certificate"#,
    );

    let resolved = resolve(&config_path, &DiskFiles).expect("config should resolve");
    assert_eq!(resolved.config.policies.len(), 5);
    match &resolved.config.policies[0] {
        mttx_config::PolicyEntry::Android(policy) => {
            assert_eq!(policy.source.as_str(), "policies/hello_android.yaml")
        }
        other => panic!("expected Android policy, got {other:?}"),
    }
    let apple: Vec<_> = resolved
        .config
        .policies
        .iter()
        .filter_map(|entry| match entry {
            mttx_config::PolicyEntry::Apple(policy) => Some(policy),
            _ => None,
        })
        .collect();
    assert_eq!(apple.len(), 4);
    assert_eq!(apple[0].source.as_str(), "policies/apple/wifi.mobileconfig");
    assert_eq!(apple[0].kind, apple_dm_policy::ApplePolicyKind::Profile);
    assert!(!apple[0].raw);
    let conditions = apple[0].conditions.as_ref().expect("conditions");
    assert_eq!(conditions.os, Some(apple_dm_policy::Os::Ios));
    assert_eq!(
        conditions.os_version,
        Some(apple_dm_policy::VersionConstraint::parse(">= 17").expect("valid"))
    );
    assert!(apple[0].content.bytes.starts_with(b"<?xml"));
    assert!(apple[1].raw);
    assert_eq!(apple[2].kind, apple_dm_policy::ApplePolicyKind::Declaration);
    assert_eq!(apple[3].kind, apple_dm_policy::ApplePolicyKind::Certificate);

    assert_eq!(resolved.warnings.len(), 1);
    assert_eq!(resolved.warnings[0].issue.code, "unverified-profile");

    let bad_condition = dir.write(
        "bad-condition.yaml",
        r#"tenant:
  name: Acme
policies:
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: plan9
      version: "1"
"#,
    );
    let diagnostics = resolve(&bad_condition, &DiskFiles).expect_err("bad conditions must fail");
    assert!(first_code(&diagnostics, "policy-invalid-condition"));

    dir.write(
        "policies/apple/mdm.mobileconfig",
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadIdentifier</key><string>com.acme.mdm</string>
  <key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABE</string>
  <key>PayloadVersion</key><integer>1</integer>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.mdm</string>
  </dict></array>
</dict></plist>
"#,
    );
    let mdm_path = dir.write(
        "mdm.yaml",
        "tenant:\n  name: Acme\npolicies:\n  - path: policies/apple/mdm.mobileconfig\n    raw: true\n",
    );
    let diagnostics =
        resolve(&mdm_path, &DiskFiles).expect_err("com.apple.mdm must be rejected even with raw");
    assert!(first_code(&diagnostics, "profile-mdm-payload"));

    let unclassified = dir.write(
        "unclassified.yaml",
        "tenant:\n  name: Acme\npolicies:\n  - policies/apple/thing.bin\n",
    );
    let diagnostics = resolve(&unclassified, &DiskFiles).expect_err("unknown extension must fail");
    assert!(first_code(&diagnostics, "policy-unclassified"));
}

#[test]
fn validate_false_skips_apple_checks_and_is_rejected_for_android() {
    let dir = TempDir::new();
    let mdm = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>PayloadType</key><string>Configuration</string>
  <key>PayloadIdentifier</key><string>com.acme.mdm</string>
  <key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABE</string>
  <key>PayloadVersion</key><integer>1</integer>
  <key>PayloadContent</key><array><dict>
    <key>PayloadType</key><string>com.apple.mdm</string>
  </dict></array>
</dict></plist>
"#;
    dir.write("policies/apple/mdm.mobileconfig", mdm);
    dir.write("policies/apple/broken.pem", "not a certificate");
    dir.write(
        "policies/hello_android.yaml",
        "type: android\npayload:\n  cameraDisabled: true\n",
    );
    let access = "tenant:\n  name: Acme\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\npolicies:\n";
    let apple_config = dir.write(
        "apple.yaml",
        format!(
            "{access}  - path: policies/apple/mdm.mobileconfig\n    validate: false\n  - path: policies/apple/broken.pem\n    kind: certificate\n    validate: false\n"
        ),
    );
    let resolved = resolve(&apple_config, &DiskFiles).expect("unvalidated Apple policies resolve");
    assert!(resolved.warnings.is_empty());
    let apple: Vec<_> = resolved
        .config
        .policies
        .iter()
        .filter_map(|entry| match entry {
            mttx_config::PolicyEntry::Apple(policy) => Some(policy),
            _ => None,
        })
        .collect();
    assert_eq!(apple.len(), 2);
    assert!(apple.iter().all(|policy| !policy.validate));
    assert_eq!(apple[0].content.bytes, mdm.as_bytes());

    let android_config = dir.write(
        "android.yaml",
        format!("{access}  - path: policies/hello_android.yaml\n    validate: false\n"),
    );
    let resolved =
        resolve(&android_config, &DiskFiles).expect("unvalidated Android policies resolve");
    let android: Vec<_> = resolved
        .config
        .policies
        .iter()
        .filter_map(|entry| match entry {
            mttx_config::PolicyEntry::Android(policy) => Some(policy),
            _ => None,
        })
        .collect();
    assert_eq!(android.len(), 1);
    assert!(!android[0].validate);
}

#[test]
fn android_enrollment_config_defaults_and_overrides() {
    let dir = TempDir::new();
    let defaults_path = dir.write(
        "defaults.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
  android:
    enrollment: {}"#,
    );
    let resolved = resolve(&defaults_path, &DiskFiles).expect("defaults should resolve");
    let enrollment = resolved
        .config
        .tenant
        .android
        .as_ref()
        .and_then(|android| android.enrollment.as_ref())
        .expect("android enrollment");
    assert_eq!(
        enrollment.mode,
        mttx_config::AndroidEnrollmentMode::DeviceOwner
    );

    let explicit_path = dir.write(
        "explicit.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
  android:
    enrollment:
      mode: work_profile"#,
    );
    let resolved = resolve(&explicit_path, &DiskFiles).expect("explicit config should resolve");
    let enrollment = resolved
        .config
        .tenant
        .android
        .as_ref()
        .and_then(|android| android.enrollment.as_ref())
        .expect("android enrollment");
    assert_eq!(
        enrollment.mode,
        mttx_config::AndroidEnrollmentMode::WorkProfile
    );
}

fn codes(diagnostics: &mttx_config::Diagnostics) -> Vec<String> {
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.issue.code.to_string())
        .collect()
}

const ANDROID_POLICY: &str = "type: android\npayload:\n  cameraDisabled: true\n";

#[test]
fn policies_in_an_extended_file_resolve_from_that_file() {
    let dir = TempDir::new();
    dir.write("shared/android.yaml", ANDROID_POLICY);
    dir.write("shared/base.yaml", "policies:\n  - ./android.yaml\n");
    // A file with the same name next to the root must not be picked instead.
    dir.write(
        "android.yaml",
        "type: android\npayload:\n  cameraDisabled: false\n",
    );
    let root = dir.write(
        "mattrax.yaml",
        "extends: shared/base.yaml\ntenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme",
    );

    let resolved = resolve(&root, &DiskFiles).expect("config should resolve");
    let [mttx_config::PolicyEntry::Android(policy)] = resolved.config.policies.as_slice() else {
        panic!(
            "expected one Android policy: {:?}",
            resolved.config.policies
        );
    };
    // The source stays relative to the configuration root so it is a stable identity.
    assert_eq!(policy.source.as_str(), "shared/android.yaml");
    assert_eq!(
        serde_json::to_value(&policy.document).expect("policy json")["payload"]["cameraDisabled"],
        serde_json::Value::Bool(true)
    );
}

#[test]
fn policy_sources_are_normalised_so_one_file_has_one_identity() {
    let dir = TempDir::new();
    dir.write("policies/android.yaml", ANDROID_POLICY);
    let root = dir.write(
        "mattrax.yaml",
        "tenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme\npolicies:\n  - ./policies/../policies/android.yaml",
    );
    let resolved = resolve(&root, &DiskFiles).expect("config should resolve");
    let [mttx_config::PolicyEntry::Android(policy)] = resolved.config.policies.as_slice() else {
        panic!("expected one Android policy");
    };
    assert_eq!(policy.source.as_str(), "policies/android.yaml");
}

#[test]
fn files_in_an_extended_file_resolve_from_that_file() {
    let dir = TempDir::new();
    dir.write("brand/logo.png", PNG);
    dir.write("brand/brand.yaml", "tenant:\n  icon: !File ./logo.png\n");
    let root = dir.write(
        "mattrax.yaml",
        "extends: brand/brand.yaml\ntenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme",
    );

    let resolved = resolve(&root, &DiskFiles).expect("config should resolve");
    let icon = resolved.config.tenant.icon.expect("icon");
    assert_eq!(icon.file.sha256, Sha256::from_bytes(PNG));
    assert_eq!(resolved.asset_paths.len(), 1);
    assert!(resolved.asset_paths[0].path.ends_with("brand/logo.png"));
}

#[test]
fn duplicate_keys_are_rejected_instead_of_overwritten() {
    let dir = TempDir::new();
    let yaml = dir.write("dup.yaml", "tenant:\n  name: Acme\n  name: Evil\n");
    assert_eq!(
        codes(&resolve(&yaml, &DiskFiles).expect_err("duplicate yaml key")),
        ["parse"]
    );
    let json = dir.write(
        "dup.json",
        r#"{"tenant": {"name": "Acme", "name": "Evil"}}"#,
    );
    assert_eq!(
        codes(&resolve(&json, &DiskFiles).expect_err("duplicate json key")),
        ["parse"]
    );
}

#[test]
fn documents_must_be_a_single_non_empty_mapping() {
    let dir = TempDir::new();
    let empty = dir.write("empty.yaml", "");
    assert_eq!(
        codes(&resolve(&empty, &DiskFiles).expect_err("empty")),
        ["parse"]
    );
    let multi = dir.write(
        "multi.yaml",
        "tenant:\n  name: A\n---\ntenant:\n  name: B\n",
    );
    assert_eq!(
        codes(&resolve(&multi, &DiskFiles).expect_err("two documents")),
        ["parse"]
    );
    let list = dir.write("list.yaml", "- tenant\n");
    assert_eq!(
        codes(&resolve(&list, &DiskFiles).expect_err("not a mapping")),
        ["schema"]
    );
    let null_tenant = dir.write("null.yaml", "tenant:\n");
    assert_eq!(
        codes(&resolve(&null_tenant, &DiskFiles).expect_err("null tenant")),
        ["schema"]
    );
}

#[test]
fn extends_problems_point_at_the_extends_entry() {
    let dir = TempDir::new();
    let missing = dir.write(
        "missing.yaml",
        "extends:\n  - ./nope.yaml\ntenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme",
    );
    let diagnostics = resolve(&missing, &DiskFiles).expect_err("missing extends");
    assert_eq!(codes(&diagnostics), ["io"]);
    let span = &diagnostics.diagnostics()[0].primary;
    assert_eq!(&*span.file, missing.as_path());
    assert_eq!(span.start.line, 2);

    let not_path = dir.write(
        "bad.yaml",
        "extends:\n  - 3\ntenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme",
    );
    assert_eq!(
        codes(&resolve(&not_path, &DiskFiles).expect_err("bad extends")),
        ["schema"]
    );

    let self_extend = dir.write(
        "self.yaml",
        "extends: ./self.yaml\ntenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme",
    );
    assert_eq!(
        codes(&resolve(&self_extend, &DiskFiles).expect_err("self cycle")),
        ["extends-cycle"]
    );
}

#[test]
fn secret_references_must_name_a_valid_positive_version() {
    let dir = TempDir::new();
    let cases = [
        ("!Secret domain", "secret-version-required"),
        ("!Secret domain@", "invalid-tag"),
        ("!Secret domain@0", "invalid-tag"),
        ("!Secret domain@-1", "invalid-tag"),
        ("!Secret domain@4294967296", "invalid-tag"),
        ("!Secret Domain@1", "invalid-tag"),
        ("!Secret [domain]", "invalid-tag"),
        (r#"{"$secret": "domain"}"#, "secret-version-required"),
        (r#"{"$secret": "domain", "version": 0}"#, "invalid-tag"),
        (r#"{"$secret": "domain", "version": "1"}"#, "invalid-tag"),
        (r#"{"$secret": "domain", "version": 1.5}"#, "invalid-tag"),
        (
            r#"{"$secret": "domain", "version": 1, "value": "leak"}"#,
            "invalid-tag",
        ),
        (r#"{"$secret": 7, "version": 1}"#, "invalid-tag"),
    ];
    for (index, (value, code)) in cases.into_iter().enumerate() {
        let path = dir.write(
            &format!("case-{index}.yaml"),
            format!("tenant:\n  name: Acme\n  domain: {value}\n"),
        );
        let diagnostics = resolve(&path, &DiskFiles).expect_err(value);
        assert!(
            codes(&diagnostics).contains(&code.to_owned()),
            "{value}: expected {code}, got {:?}",
            codes(&diagnostics)
        );
    }
}

#[test]
fn secret_references_are_collected_in_source_order_from_every_form() {
    let dir = TempDir::new();
    dir.write(
        "base.yaml",
        "tenant:\n  support:\n    name: Help\n    email: !Secret support@3\n",
    );
    let root = dir.write(
        "mattrax.yaml",
        r#"extends: ./base.yaml
tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
  domain: acme.example
  providers:
      - id: okta
        oidc:
          issuer: https://example.okta.com
          client_id: abc
          client_secret: {"$secret": "okta-secret", "version": 1}"#,
    );
    let resolved = resolve(&root, &DiskFiles).expect("config should resolve");
    let refs: Vec<String> = resolved
        .secret_refs
        .iter()
        .map(|site| format!("{}@{}", site.name(), site.reference.version))
        .collect();
    assert_eq!(refs, ["okta-secret@1", "support@3"]);
    let support = resolved.secret_refs.last().expect("support ref");
    assert!(support.span.file.ends_with("base.yaml"));
    assert_eq!(support.span.start.line, 4);
}

#[test]
fn file_objects_cannot_be_written_by_hand() {
    // A hand-written `$file` object would let a configuration reference an
    // asset hash without the CLI ever reading (and uploading) the file.
    let dir = TempDir::new();
    let path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  name: Acme
  icon: {"$file": {"sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "size": 0, "name": "x"}}"#,
    );
    assert_eq!(
        codes(&resolve(&path, &DiskFiles).expect_err("hand-written $file")),
        ["invalid-tag"]
    );
}

#[test]
fn binary_files_are_only_allowed_as_assets() {
    let dir = TempDir::new();
    dir.write("logo.png", [0xffu8, 0xfe, 0x00]);
    let path = dir.write("mattrax.yaml", "tenant:\n  name: !File ./logo.png\n");
    assert!(
        codes(&resolve(&path, &DiskFiles).expect_err("binary text"))
            .contains(&"non-utf8".to_owned())
    );

    let secret_icon = dir.write(
        "secret-icon.yaml",
        "tenant:\n  name: Acme\n  icon: !Secret logo@1\n",
    );
    assert_eq!(
        codes(&resolve(&secret_icon, &DiskFiles).expect_err("secret icon")),
        ["schema"]
    );
}

#[test]
fn apns_is_not_configuration() {
    let dir = TempDir::new();
    let path = dir.write(
        "mattrax.yaml",
        "tenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: Acme\n  max_devices: 5\n  apple:\n    enrollment: {}",
    );
    resolve(&path, &DiskFiles).expect("apple enrollment needs no apns block");

    let path = dir.write(
        "mattrax.yaml",
        "tenant:\n  name: Acme\n  apple:\n    apns:\n      apple_id: it@acme.example\n",
    );
    assert_eq!(
        codes(&resolve(&path, &DiskFiles).expect_err("apns block")),
        ["schema"]
    );
}

#[test]
fn malformed_policy_entries_are_reported() {
    let dir = TempDir::new();
    dir.write("android.yaml", ANDROID_POLICY);
    let cases = [
        ("- 42", "schema"),
        ("- raw: true", "schema"),
        ("- path: 7", "schema"),
        ("- path: android.yaml\n    raw: \"yes\"", "schema"),
        ("- path: android.yaml\n    colour: blue", "schema"),
        (
            "- path: android.yaml\n    kind: script",
            "policy-invalid-kind",
        ),
        ("- missing.yaml", "io"),
        (
            "- path: android.yaml\n    conditions: ios",
            "policy-invalid-condition",
        ),
    ];
    for (index, (entry, code)) in cases.into_iter().enumerate() {
        let path = dir.write(
            &format!("case-{index}.yaml"),
            format!("tenant:\n  name: Acme\npolicies:\n  {entry}\n"),
        );
        let diagnostics = resolve(&path, &DiskFiles).expect_err(entry);
        assert!(
            codes(&diagnostics).contains(&code.to_owned()),
            "{entry}: expected {code}, got {:?}",
            codes(&diagnostics)
        );
    }
}

fn secret_info(name: &str, latest_version: u32, deleted: bool) -> SecretInfo {
    let now = Timestamp::now();
    SecretInfo {
        name: secret(name),
        latest_version: SecretVersion::new(latest_version).expect("version"),
        created_at: now,
        updated_at: now,
        deleted_at: deleted.then_some(now),
    }
}

#[test]
fn check_secrets_requires_the_latest_version_of_a_live_secret() {
    let dir = TempDir::new();
    let path = dir.write(
        "mattrax.yaml",
        r#"tenant:
  name: Acme
  access:
    - provider: mattrax
      email: admin@example.com
      role: administrator
  domain: acme.example
  support:
    name: !Secret stale@1
    email: !Secret deleted@1"#,
    );
    let resolved = resolve(&path, &DiskFiles).expect("config should resolve");
    let diagnostics = resolved.check_secrets(&[
        secret_info("current", 2, false),
        secret_info("stale", 2, false),
        secret_info("deleted", 1, true),
    ]);
    assert_eq!(codes(&diagnostics), ["stale-secret", "missing-secret"]);
    assert!(diagnostics.render().contains("!Secret stale@2"));
}

fn providers_config(providers: &str) -> String {
    format!(
        "tenant:\n  name: Acme\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  providers:\n{providers}"
    )
}

const OIDC: &str =
    "        oidc:\n          issuer: https://idp.example.com\n          client_id: mattrax\n";

#[test]
fn provider_ids_must_be_unique_and_non_empty() {
    let dir = TempDir::new();
    let duplicate = dir.write(
        "dup.yaml",
        providers_config(&format!("      - id: okta\n{OIDC}      - id: okta\n{OIDC}")),
    );
    assert_eq!(
        codes(&resolve(&duplicate, &DiskFiles).expect_err("duplicate id")),
        ["provider-duplicate-id", "provider-duplicate-identity"]
    );

    let empty = dir.write(
        "empty.yaml",
        providers_config(&format!("      - id: \" \"\n{OIDC}")),
    );
    assert_eq!(
        codes(&resolve(&empty, &DiskFiles).expect_err("empty id")),
        ["provider-invalid-id"]
    );
}

#[test]
fn a_tenant_provider_cannot_take_the_mattrax_id() {
    let dir = TempDir::new();
    let reserved = dir.write(
        "reserved.yaml",
        providers_config(&format!("      - id: mattrax\n{OIDC}")),
    );
    assert_eq!(
        codes(&resolve(&reserved, &DiskFiles).expect_err("reserved id")),
        ["provider-invalid-id"]
    );
}

#[test]
fn providers_need_settings_for_their_protocol() {
    let dir = TempDir::new();
    let path = dir.write("bare.yaml", providers_config("      - id: okta\n"));
    assert_eq!(
        codes(&resolve(&path, &DiskFiles).expect_err("no settings")),
        ["provider-missing-settings"]
    );

    let metadata = dir.write(
        "metadata.yaml",
        providers_config("      - id: adfs\n        saml:\n          metadata_url: https://adfs.example.com/metadata\n"),
    );
    assert!(resolve(&metadata, &DiskFiles).is_ok());
}

#[test]
fn identity_settings_are_plain_text() {
    let dir = TempDir::new();
    let issuer = dir.write(
        "issuer.yaml",
        providers_config("      - id: okta\n        oidc:\n          issuer: !Secret okta-issuer@1\n          client_id: mattrax\n"),
    );
    let diagnostics = resolve(&issuer, &DiskFiles).expect_err("secret issuer");
    assert_eq!(codes(&diagnostics), ["schema"]);
    assert!(
        diagnostics
            .render()
            .contains("`issuer` is plain text; only `client_secret` takes a secret reference")
    );

    let audience = dir.write(
        "audience.yaml",
        providers_config("      - id: github\n        oidc:\n          issuer: https://token.example.com\n          audience: !Secret github-audience@1\n"),
    );
    let diagnostics = resolve(&audience, &DiskFiles).expect_err("secret audience");
    assert_eq!(codes(&diagnostics), ["schema"]);

    let domain = dir.write(
        "domain.yaml",
        "tenant:\n  name: Acme\n  domain: !Secret acme-domain@1\n",
    );
    let diagnostics = resolve(&domain, &DiskFiles).expect_err("secret domain");
    assert_eq!(codes(&diagnostics), ["schema"]);
    assert!(diagnostics.render().contains("`domain` is plain text"));
}

#[test]
fn tenant_name_must_not_be_blank() {
    let dir = TempDir::new();
    let path = dir.write(
        "mattrax.yaml",
        "tenant:\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\n  name: \"  \"",
    );
    assert_eq!(
        codes(&resolve(&path, &DiskFiles).expect_err("blank name")),
        ["missing-name"]
    );
}

#[test]
fn a_configuration_must_grant_an_administrator_through_a_sign_in_provider() {
    let dir = TempDir::new();
    let path = dir.write("mattrax.yaml", "tenant:\n  name: Acme\n");
    assert_eq!(
        codes(&resolve(&path, &DiskFiles).expect_err("no administrator")),
        ["sign-in-admin-required"]
    );
}

fn definitions_config(definitions: &str) -> String {
    format!(
        "tenant:\n  name: Acme\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\ndefinitions:\n{definitions}"
    )
}

#[test]
fn definition_sources_keep_their_specs_and_resolve_paths_from_the_file_that_lists_them() {
    let dir = TempDir::new();
    let path = dir.write(
        "nested/mattrax.yaml",
        definitions_config(
            "  - github: mattrax/configurations@1.0.0\n  - git: https://github.com/acme/mdm-definitions\n    rev: v2.0.1\n    path: definitions\n  - path: definitions/acme\n",
        ),
    );

    let resolved = resolve(&path, &DiskFiles).expect("config should resolve");

    let specs = &resolved.definition_specs;
    assert_eq!(specs.len(), 3);
    assert_eq!(
        specs[0].spec,
        DefinitionSourceSpec::Github {
            github: "mattrax/configurations@1.0.0".to_owned()
        }
    );
    assert_eq!(
        specs[1].spec,
        DefinitionSourceSpec::Git {
            git: "https://github.com/acme/mdm-definitions".to_owned(),
            rev: "v2.0.1".to_owned(),
            path: Some("definitions".to_owned()),
        }
    );
    assert_eq!(
        specs[2].spec,
        DefinitionSourceSpec::Path {
            path: "definitions/acme".to_owned()
        }
    );
    assert!(specs.iter().all(|site| site.base == dir.path("nested")));
    assert!(resolved.config.definitions.is_empty());
}

#[test]
fn a_github_definition_source_must_name_an_exact_semantic_version() {
    let dir = TempDir::new();
    for (index, spec) in [
        "mattrax/configurations@1.0",
        "mattrax/configurations@v1.0.0",
        "mattrax/configurations",
        "configurations@1.0.0",
    ]
    .into_iter()
    .enumerate()
    {
        let path = dir.write(
            &format!("case-{index}.yaml"),
            definitions_config(&format!("  - github: {spec}\n")),
        );
        let diagnostics = resolve(&path, &DiskFiles).expect_err(spec);
        assert_eq!(codes(&diagnostics), ["schema"], "{spec}");
        assert!(diagnostics.render().contains("MAJOR.MINOR.PATCH"), "{spec}");
    }
}

#[test]
fn a_git_definition_source_needs_a_revision_and_no_unknown_keys() {
    let dir = TempDir::new();
    let missing_rev = dir.write(
        "missing-rev.yaml",
        definitions_config("  - git: https://github.com/acme/mdm-definitions\n"),
    );
    let diagnostics = resolve(&missing_rev, &DiskFiles).expect_err("no rev");
    assert_eq!(codes(&diagnostics), ["schema"]);
    assert!(diagnostics.render().contains("path: <directory>"));

    let unknown_key = dir.write(
        "unknown-key.yaml",
        definitions_config("  - path: definitions\n    rev: v1\n"),
    );
    let diagnostics = resolve(&unknown_key, &DiskFiles).expect_err("unknown key");
    assert_eq!(codes(&diagnostics), ["schema"]);
}

#[test]
fn only_one_file_in_an_extends_chain_may_list_definitions() {
    let dir = TempDir::new();
    dir.write(
        "base.yaml",
        definitions_config("  - path: definitions/base\n"),
    );
    let path = dir.write(
        "mattrax.yaml",
        "extends: ./base.yaml\ndefinitions:\n  - path: definitions/child\n",
    );
    let diagnostics = resolve(&path, &DiskFiles).expect_err("two lists");
    assert!(codes(&diagnostics).contains(&"extends-conflict".to_owned()));
}

const APPLE_YAML_PROFILE: &str = "name: Wi-Fi\npayloads:\n  - type: com.apple.wifi.managed\n    name: Acme\n    settings:\n      SSID_STR: Acme\n";

const WINDOWS_POLICY: &str = "scope: device\nsettings:\n  DeviceLock/MinDevicePasswordLength: 8\n";

#[test]
fn apple_yaml_profiles_and_windows_policies_resolve() {
    let dir = TempDir::new();
    dir.write("policies/wifi.apple.yaml", APPLE_YAML_PROFILE);
    dir.write("policies/lock.windows.yaml", WINDOWS_POLICY);
    let path = dir.write(
        "mattrax.yaml",
        "tenant:\n  name: Acme\n  access:\n    - provider: mattrax\n      email: admin@example.com\n      role: administrator\npolicies:\n  - policies/wifi.apple.yaml\n  - policies/lock.windows.yaml\n",
    );
    let resolved = resolve(&path, &DiskFiles).expect("policies resolve");
    let [
        mttx_config::PolicyEntry::Apple(apple),
        mttx_config::PolicyEntry::Windows(windows),
    ] = resolved.config.policies.as_slice()
    else {
        panic!("expected an Apple and a Windows policy");
    };
    assert_eq!(apple.kind, apple_dm_policy::ApplePolicyKind::YamlProfile);
    assert_eq!(apple.source.as_str(), "policies/wifi.apple.yaml");
    assert_eq!(apple.content.bytes, APPLE_YAML_PROFILE.as_bytes());
    assert_eq!(windows.source.as_str(), "policies/lock.windows.yaml");
    assert_eq!(windows.windows.bytes, WINDOWS_POLICY.as_bytes());
    assert!(
        resolved
            .config
            .has_policies(mttx_config::PolicyPlatform::Windows)
    );
}

#[test]
fn structurally_invalid_apple_yaml_and_windows_policies_point_at_the_problem() {
    let dir = TempDir::new();
    dir.write(
        "policies/bad.apple.yaml",
        "name: Wi-Fi\ncolour: blue\npayloads:\n  - type: com.apple.wifi.managed\n",
    );
    dir.write(
        "policies/bad.windows.yaml",
        "scope: device\ncolour: blue\nsettings:\n  DeviceLock/MinDevicePasswordLength: 8\n",
    );
    for (entry, file) in [
        ("policies/bad.apple.yaml", "policies/bad.apple.yaml"),
        ("policies/bad.windows.yaml", "policies/bad.windows.yaml"),
    ] {
        let path = dir.write(
            "mattrax.yaml",
            format!("tenant:\n  name: Acme\npolicies:\n  - {entry}\n"),
        );
        let diagnostics = resolve(&path, &DiskFiles).expect_err("invalid policy must fail");
        let schema = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.issue.code == "policy-schema")
            .expect("policy-schema diagnostic");
        assert_eq!(schema.primary.start.line, 2, "{entry}");
        assert!(
            schema.issue.message.contains("colour"),
            "{}",
            schema.issue.message
        );
        assert_eq!(&*schema.primary.file, dir.path(file).as_path());
        assert!(diagnostics.render().contains("error[policy-schema]"));
    }
}

#[test]
fn windows_policies_reject_conditions_kind_and_raw() {
    let dir = TempDir::new();
    dir.write("policies/lock.windows.yaml", WINDOWS_POLICY);
    let cases = [
        (
            "    conditions:\n      os: ios\n",
            "policy-invalid-condition",
        ),
        ("    kind: profile\n", "policy-invalid-kind"),
        ("    raw: true\n", "policy-invalid-kind"),
    ];
    for (index, (options, code)) in cases.into_iter().enumerate() {
        let path = dir.write(
            &format!("case-{index}.yaml"),
            format!(
                "tenant:\n  name: Acme\npolicies:\n  - path: policies/lock.windows.yaml\n{options}"
            ),
        );
        let diagnostics = resolve(&path, &DiskFiles).expect_err(options);
        assert!(
            codes(&diagnostics).contains(&code.to_owned()),
            "{options}: expected {code}, got {:?}",
            codes(&diagnostics)
        );
    }
}

#[test]
fn apple_yaml_profiles_reject_raw() {
    let dir = TempDir::new();
    dir.write("policies/wifi.apple.yaml", APPLE_YAML_PROFILE);
    let path = dir.write(
        "mattrax.yaml",
        "tenant:\n  name: Acme\npolicies:\n  - path: policies/wifi.apple.yaml\n    raw: true\n",
    );
    let diagnostics = resolve(&path, &DiskFiles).expect_err("raw must be rejected");
    assert!(codes(&diagnostics).contains(&"policy-invalid-kind".to_owned()));
}
