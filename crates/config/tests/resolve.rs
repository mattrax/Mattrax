#![allow(clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use mttx_config::{Asset, AssetFile, Diagnostics, Resolved, Text, resolve};
use mttx_domain::{SecretInfo, SecretName, Sha256, TenantId, Timestamp};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "mttx-config-test-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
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

fn secret(name: &str) -> SecretName {
    SecretName::parse(name).expect("valid secret name")
}

fn ok(dir: &TempDir, name: &str, contents: &str) -> Resolved {
    resolve(&dir.write(name, contents)).expect("config should resolve")
}

fn fail(dir: &TempDir, name: &str, contents: &str) -> Diagnostics {
    resolve(&dir.write(name, contents)).expect_err("config should fail")
}

fn codes(diagnostics: &Diagnostics) -> Vec<&'static str> {
    diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect()
}

fn has(diagnostics: &Diagnostics, code: &str) -> bool {
    diagnostics.iter().any(|diagnostic| diagnostic.code == code)
}

fn secret_info(name: &str, latest_version: u32, deleted: bool) -> SecretInfo {
    let now = Timestamp::now();
    SecretInfo {
        name: secret(name),
        latest_version,
        created_at: now,
        updated_at: now,
        deleted_at: deleted.then_some(now),
    }
}

const ANDROID_POLICY: &str = "type: android\npayload:\n  cameraDisabled: true\n";
const ROOT_PEM: &str = "-----BEGIN CERTIFICATE-----\nMIIEGDCCAwCgAwIBAgIIBLn7ZZFKmGkwDQYJKoZIhvcNAQELBQAwYjELMAkGA1UE\nBhMCVVMxEzARBgNVBAoTCkFwcGxlIEluYy4xJjAkBgNVBAsTHUFwcGxlIENlcnRp\nZmljYXRpb24gQXV0aG9yaXR5MRYwFAYDVQQDEw1BcHBsZSBSb290IENBMB4XDTEz\nMDUyNDE3NDMzN1oXDTI4MDUyNDE3NDMzN1owgYwxQDA+BgNVBAMMN0FwcGxlIEFw\ncGxpY2F0aW9uIEludGVncmF0aW9uIDIgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkx\nJjAkBgNVBAsMHUFwcGxlIENlcnRpZmljYXRpb24gQXV0aG9yaXR5MRMwEQYDVQQK\nDApBcHBsZSBJbmMuMQswCQYDVQQGEwJVUzCCASIwDQYJKoZIhvcNAQEBBQADggEP\nADCCAQoCggEBALhIoWdsVgid5XDFRvSvheO9Ot6h59moNjwZYqV8FaBHs2uBGxCs\n/th05g41sFhPdNij/u0t7qRzJVnUltwmz50ni1Sc3JKx4DMSGGKZyLmvNhikaoGR\npxVt3d0PLcwFgR19EMwpiaPJDJmqouzZAWdpBwI8F79EKCSxxCw11rECAAgl71Cn\nB9slxsNPb1uHvirxk6fUbF6yOS4EqeFtHDuuOXE/BPO59FedIwBPmYNen/AMAVi+\ntdHs17J+wmXi8ew8pvxu21az7goGsgtLyaLw8TH2rt41bMOAXlBjkLa6bVzA458m\ng0od3pupsFpv+5trgezd3zLe/C5Cosp4WtcCAwEAAaOBpjCBozAdBgNVHQ4EFgQU\n9758IWCR2z0be9g6MoFp355sf5swDwYDVR0TAQH/BAUwAwEB/zAfBgNVHSMEGDAW\ngBQr0GlHlHYJ/vRrjS5ApvdHTX8IXjAuBgNVHR8EJzAlMCOgIaAfhh1odHRwOi8v\nY3JsLmFwcGxlLmNvbS9yb290LmNybDAOBgNVHQ8BAf8EBAMCAQYwEAYKKoZIhvdj\nZAYCAwQCBQAwDQYJKoZIhvcNAQELBQADggEBAJXNjf2kXfXxwIdJh92zM5OthBLQ\nIZPj2dbarwkigmANPFlC8S0Bk7Y///Qq9O4VanjBLvs7TBCuZUPLz6gO6z03kEUv\nCEqNqIhrGRcR4prb72e4B/Hk2IYLcXfT84ngr6TqKAWkPzR5ZTaDVBJBcdcdEiHc\nUFVFzo6899xV0LPKKFGsc1EHrHl/i26SoDcJYTEvodG66+FcN8DY0RsM5+AQUkKk\nlH+L9mAiYHygwD/BlYXVwidjsGJWme0l9MyImZncVBwXBQG3eeiBhThAwrkI7U1i\n1Cv2KQbxZ6HhHQWNcgx3DvaglCtRiBKEU/LzkgkIhPPov6ETJs/8F5I3u0A=\n-----END CERTIFICATE-----\n";

#[test]
fn yaml_tags_and_files_resolve() {
    let dir = TempDir::new();
    dir.write("logo.bin", [0u8, 1, 2, 255]);
    dir.write("support-name.txt", "Acme Support\n");
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        r#"tenant:
  name: Acme
  icon: !File ./logo.bin
  domain: !Secret acme-domain@1
  support:
    name: !File ./support-name.txt
    email: !Secret support-email@1
  ci:
    github:
      - repository: acme/mdm
        ref: refs/heads/main
        environment: production
accounts:
  - email: !Secret admin-email@1
    name: Admin
"#,
    );
    assert_eq!(resolved.config.tenant.name, "Acme");
    let icon = resolved
        .config
        .tenant
        .icon
        .as_ref()
        .expect("icon should resolve");
    assert_eq!(
        (
            icon.file.sha256.clone(),
            icon.file.size,
            icon.file.name.as_str()
        ),
        (Sha256::from_bytes(&[0, 1, 2, 255]), 4, "logo.bin")
    );
    assert_eq!(resolved.assets, vec![icon.file.clone()]);
    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .and_then(Text::secret_name),
        Some(&secret("acme-domain"))
    );
    let support = resolved
        .config
        .tenant
        .support
        .as_ref()
        .expect("support should resolve");
    assert_eq!(support.name.as_plain(), Some("Acme Support\n"));
    assert_eq!(support.email.secret_name(), Some(&secret("support-email")));
    let ci = resolved
        .config
        .tenant
        .ci
        .as_ref()
        .expect("ci should resolve");
    assert_eq!(
        (
            ci.github[0].repository.as_str(),
            ci.github[0].git_ref.as_deref(),
            ci.github[0].environment.as_deref()
        ),
        ("acme/mdm", Some("refs/heads/main"), Some("production"))
    );
    assert_eq!(ci.github.len(), 1);
    assert_eq!(resolved.config.accounts.len(), 1);
    assert_eq!(
        resolved.config.accounts[0].email.secret_name(),
        Some(&secret("admin-email"))
    );
    assert_eq!(
        resolved.config.accounts[0]
            .name
            .as_ref()
            .and_then(Text::as_plain),
        Some("Admin")
    );
    let names: Vec<_> = resolved
        .secret_refs
        .iter()
        .map(|site| site.name().clone())
        .collect();
    assert_eq!(
        names,
        vec![
            secret("acme-domain"),
            secret("support-email"),
            secret("admin-email")
        ]
    );
    assert!(resolved.secret_refs.iter().all(|site| site.version() == 1));
    assert_eq!(resolved.sources.len(), 1);

    let missing = resolved.check_secrets(&[secret_info("support-email", 1, false)]);
    assert_eq!(missing.len(), 2);
    assert!(missing.iter().all(|d| d.code == "missing-secret"));
    let rendered = missing.render();
    assert!(rendered.contains("missing-secret"));
    assert!(rendered.contains("mttx secret create acme-domain"));
}

#[test]
fn json_tags_resolve() {
    let dir = TempDir::new();
    dir.write("logo.bin", [9u8, 8, 7]);
    dir.write("support.txt", "Support team");
    let resolved = ok(
        &dir,
        "mattrax.json",
        r#"{
  "tenant": {
    "name": "Acme",
    "icon": { "$file": "./logo.bin" },
    "domain": { "$secret": "acme-domain", "version": 1 },
    "support": {
      "name": { "$file": "./support.txt" },
      "email": { "$secret": "support-email", "version": 1 }
    }
  },
  "accounts": [
    { "email": { "$secret": "admin-email", "version": 1 }, "name": "Admin" }
  ]
}"#,
    );
    let icon = resolved.config.tenant.icon.as_ref().expect("icon");
    assert_eq!(
        (
            icon.file.sha256.clone(),
            icon.file.size,
            icon.file.name.as_str()
        ),
        (Sha256::from_bytes(&[9, 8, 7]), 3, "logo.bin")
    );
    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .and_then(Text::secret_name),
        Some(&secret("acme-domain"))
    );
    let support = resolved.config.tenant.support.as_ref().expect("support");
    assert_eq!(support.name.as_plain(), Some("Support team"));
    assert_eq!(support.email.secret_name(), Some(&secret("support-email")));
    assert_eq!(resolved.secret_refs.len(), 3);

    let value = serde_json::to_value(&resolved.config).expect("serialize config");
    assert_eq!(value["tenant"]["icon"]["$file"]["name"], "logo.bin");
    assert_eq!(value["tenant"]["domain"]["$secret"], "acme-domain");
    assert_eq!(value["tenant"]["domain"]["version"], 1);
    let asset: Asset =
        serde_json::from_value(value["tenant"]["icon"].clone()).expect("asset roundtrip");
    assert_eq!(
        asset.file,
        AssetFile {
            sha256: Sha256::from_bytes(&[9, 8, 7]),
            size: 3,
            name: "logo.bin".to_owned()
        }
    );
}

#[test]
fn extends_merges_and_reports_conflicts() {
    let dir = TempDir::new();
    dir.write(
        "base.yaml",
        r#"tenant:
  name: Acme
  support:
    name: Base Support
    email: support@example.com
accounts:
  - email: admin@example.com
"#,
    );
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        r#"extends: ./base.yaml
tenant:
  id: tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV
  domain: example.com
"#,
    );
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
            .and_then(Text::as_plain),
        Some("example.com")
    );
    assert_eq!(
        (resolved.config.accounts.len(), resolved.sources.len()),
        (1, 2)
    );

    let diagnostics = fail(
        &dir,
        "conflict.yaml",
        r#"extends:
  - ./base.yaml
tenant:
  name: Other
"#,
    );
    let conflict = diagnostics
        .iter()
        .find(|d| d.code == "extends-conflict")
        .expect("extends-conflict diagnostic");
    assert_eq!(conflict.secondary.len(), 1);
    assert_eq!(conflict.secondary[0].label, "previously defined here");
    let rendered = diagnostics.render();
    assert!(
        rendered.contains("extends-conflict")
            && rendered.contains("base.yaml")
            && rendered.contains("conflict.yaml")
    );
    let diagnostics = fail(
        &dir,
        "array-conflict.yaml",
        r#"extends: ./base.yaml
accounts:
  - email: other@example.com
"#,
    );
    assert!(has(&diagnostics, "extends-conflict"));
}

#[test]
fn extends_diamond_loads_shared_file_once() {
    let dir = TempDir::new();
    dir.write("shared.yaml", "tenant:\n  name: Acme\n");
    dir.write(
        "left.yaml",
        "extends: ./shared.yaml\ntenant:\n  domain: example.com\n",
    );
    dir.write("right.yaml", "extends: ./shared.yaml\ntenant:\n  support:\n    name: Support\n    email: support@example.com\n");
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        "extends:\n  - ./left.yaml\n  - ./right.yaml\n",
    );
    assert_eq!(resolved.config.tenant.name, "Acme");
    assert_eq!(
        resolved
            .config
            .tenant
            .domain
            .as_ref()
            .and_then(Text::as_plain),
        Some("example.com")
    );
    assert_eq!(resolved.sources.len(), 4);
}

#[test]
fn tags_schema_and_document_shape_are_validated() {
    let dir = TempDir::new();
    let unknown = fail(&dir, "unknown-tag.yaml", "tenant:\n  name: !Bogus Acme\n");
    assert!(has(&unknown, "unknown-tag"));
    let rendered = unknown.render();
    assert!(rendered.contains("unknown-tag") && rendered.contains("!Bogus"));
    let reserved = fail(
        &dir,
        "reserved.json",
        r#"{"tenant": {"name": "Acme", "domain": {"$mystery": "value"}}}"#,
    );
    assert!(has(&reserved, "reserved-key"));
    let rendered = reserved.render();
    assert!(rendered.contains("reserved-key") && rendered.contains("$mystery"));
    assert!(has(
        &fail(
            &dir,
            "bad-secret.yaml",
            "tenant:\n  name: Acme\n  domain: !Secret INVALID\n"
        ),
        "invalid-tag"
    ));

    let typo = fail(
        &dir,
        "typo.yaml",
        r#"tenant:
  name: Acme
  support:
    name: Support
    emial: support@example.com
"#,
    );
    let schema = typo
        .iter()
        .find(|d| d.code == "schema")
        .expect("schema diagnostic");
    assert!(
        schema.message.contains("unknown field") && schema.message.contains("emial"),
        "unexpected message: {}",
        schema.message
    );
    assert_eq!(schema.primary.start.line, 5);
    assert!(typo.render().contains("error[schema]"));
    let wrong_type = fail(&dir, "wrong-type.yaml", "tenant:\n  name: 42\n");
    let schema = wrong_type
        .iter()
        .find(|d| d.code == "schema")
        .expect("schema diagnostic");
    assert_eq!(schema.primary.start.line, 2);

    for (name, contents, expected) in [
        ("dup.yaml", "tenant:\n  name: Acme\n  name: Evil\n", "parse"),
        (
            "dup.json",
            r#"{"tenant": {"name": "Acme", "name": "Evil"}}"#,
            "parse",
        ),
        ("empty.yaml", "", "parse"),
        (
            "multi.yaml",
            "tenant:\n  name: A\n---\ntenant:\n  name: B\n",
            "parse",
        ),
        ("list.yaml", "- tenant\n", "schema"),
        ("null.yaml", "tenant:\n", "schema"),
    ] {
        assert_eq!(codes(&fail(&dir, name, contents)), [expected], "{name}");
    }
    assert_eq!(
        codes(&fail(
            &dir,
            "handwritten.yaml",
            r#"tenant:
  name: Acme
  icon: {"$file": {"sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "size": 0, "name": "x"}}
"#
        )),
        ["invalid-tag"]
    );
}

#[test]
fn file_diagnostics_report_code_file_and_line() {
    let dir = TempDir::new();
    let diagnostics = fail(
        &dir,
        "missing.yaml",
        r#"tenant:
  name: Acme
  icon: !File ./missing.png
"#,
    );
    let missing = diagnostics
        .iter()
        .find(|d| d.code == "missing-file")
        .expect("missing-file diagnostic");
    assert_eq!(missing.primary.start.line, 3);
    let rendered = diagnostics.render();
    assert!(
        rendered.contains("missing-file")
            && rendered.contains("missing.yaml")
            && rendered.contains("3:")
            && rendered.contains("missing.png")
    );

    fs::create_dir_all(dir.path("folder")).expect("create folder");
    assert!(has(
        &fail(
            &dir,
            "directory.yaml",
            "tenant:\n  name: Acme\n  icon: !File ./folder\n"
        ),
        "not-a-file"
    ));
    dir.write("text.bin", [0xff, 0xfe, 0xfd]);
    assert!(has(
        &fail(&dir, "non-utf8.yaml", "tenant:\n  name: !File ./text.bin\n"),
        "non-utf8"
    ));
    dir.write("logo.png", [0xffu8, 0xfe, 0x00]);
    assert!(has(
        &fail(&dir, "binary.yaml", "tenant:\n  name: !File ./logo.png\n"),
        "non-utf8"
    ));
    assert_eq!(
        codes(&fail(
            &dir,
            "secret-icon.yaml",
            "tenant:\n  name: Acme\n  icon: !Secret logo@1\n"
        )),
        ["schema"]
    );
}

#[test]
fn extends_problems_point_at_the_extends_entry() {
    let dir = TempDir::new();
    dir.write("a.yaml", "extends: ./b.yaml\n");
    dir.write("b.yaml", "extends: ./a.yaml\n");
    let diagnostics = resolve(&dir.path("b.yaml")).expect_err("cycle must fail");
    assert!(has(&diagnostics, "extends-cycle"));
    let rendered = diagnostics.render();
    assert!(
        rendered.contains("extends-cycle")
            && rendered.contains("a.yaml")
            && rendered.contains("b.yaml")
    );

    let missing = fail(
        &dir,
        "missing.yaml",
        "extends:\n  - ./nope.yaml\ntenant:\n  name: Acme\n",
    );
    assert_eq!(codes(&missing), ["io"]);
    let span = &missing.diagnostics()[0].primary;
    assert_eq!(
        (span.file.clone(), span.start.line),
        (dir.path("missing.yaml"), 2)
    );
    assert_eq!(
        codes(&fail(
            &dir,
            "bad.yaml",
            "extends:\n  - 3\ntenant:\n  name: Acme\n"
        )),
        ["schema"]
    );
    assert_eq!(
        codes(&fail(
            &dir,
            "self.yaml",
            "extends: ./self.yaml\ntenant:\n  name: Acme\n"
        )),
        ["extends-cycle"]
    );
}

#[test]
fn apple_policies_conditions_and_warnings() {
    let dir = TempDir::new();
    dir.write("policies/hello_android.yaml", ANDROID_POLICY);
    dir.write(
        "policies/apple/wifi.mobileconfig",
        r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>PayloadContent</key><array><dict><key>PayloadType</key><string>com.apple.wifi.managed</string><key>SSID_STR</key><string>Acme</string></dict></array><key>PayloadDisplayName</key><string>Wi-Fi</string><key>PayloadIdentifier</key><string>com.acme.wifi</string><key>PayloadType</key><string>Configuration</string><key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABC</string><key>PayloadVersion</key><integer>1</integer></dict></plist>"#,
    );
    dir.write(
        "policies/apple/restrictions.mobileconfig",
        r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>PayloadType</key><string>Configuration</string><key>PayloadIdentifier</key><string>com.acme.restrictions</string><key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABD</string><key>PayloadVersion</key><integer>1</integer><key>PayloadContent</key><array><dict><key>PayloadType</key><string>com.apple.applicationaccess</string></dict></array></dict></plist>"#,
    );
    dir.write(
        "policies/apple/decl.json",
        r#"{"Type":"com.apple.configuration.custom","Payload":{"Enabled":true}}"#,
    );
    dir.write("policies/apple/root.pem", ROOT_PEM);
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        r#"tenant:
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
    kind: certificate
"#,
    );
    assert_eq!(resolved.config.policies.len(), 5);
    match &resolved.config.policies[0] {
        mttx_config::PolicyEntry::Android(policy) => {
            assert_eq!(policy.source, "policies/hello_android.yaml")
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
    assert_eq!(apple[0].source, "policies/apple/wifi.mobileconfig");
    assert_eq!(apple[0].kind, apple_dm_policy::ApplePolicyKind::Profile);
    assert!(!apple[0].raw);
    let conditions = apple[0].conditions.as_ref().expect("conditions");
    assert_eq!(
        (conditions.os, conditions.os_version.as_deref()),
        (Some(apple_dm_policy::Os::Ios), Some(">= 17"))
    );
    assert!(apple[0].content.bytes.starts_with(b"<?xml"));
    assert_eq!(
        apple[0].content.sha256,
        Sha256::from_bytes(&apple[0].content.bytes)
    );
    assert!(apple[1].raw);
    assert_eq!(apple[2].kind, apple_dm_policy::ApplePolicyKind::Declaration);
    assert_eq!(apple[3].kind, apple_dm_policy::ApplePolicyKind::Certificate);
    // The unsigned non-raw profile produces a non-blocking warning.
    assert_eq!(resolved.warnings.len(), 1);
    assert_eq!(resolved.warnings[0].code, "unverified-profile");

    let diagnostics = fail(
        &dir,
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
    assert!(has(&diagnostics, "policy-invalid-condition"));
    assert_eq!(
        diagnostics
            .iter()
            .filter(|d| d.code == "policy-invalid-condition")
            .count(),
        2
    );

    dir.write("policies/apple/mdm.mobileconfig", r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>PayloadType</key><string>Configuration</string><key>PayloadIdentifier</key><string>com.acme.mdm</string><key>PayloadUUID</key><string>12345678-1234-1234-1234-123456789ABE</string><key>PayloadVersion</key><integer>1</integer><key>PayloadContent</key><array><dict><key>PayloadType</key><string>com.apple.mdm</string></dict></array></dict></plist>"#);
    let diagnostics = fail(
        &dir,
        "mdm.yaml",
        "tenant:\n  name: Acme\npolicies:\n  - path: policies/apple/mdm.mobileconfig\n    raw: true\n",
    );
    assert!(has(&diagnostics, "profile-mdm-payload"));
    let diagnostics = fail(
        &dir,
        "unclassified.yaml",
        "tenant:\n  name: Acme\npolicies:\n  - policies/apple/thing.bin\n",
    );
    assert!(has(&diagnostics, "policy-unclassified"));
}

#[test]
fn android_enrollment_config_defaults_and_overrides() {
    let dir = TempDir::new();
    let resolved = ok(
        &dir,
        "defaults.yaml",
        "tenant:\n  name: Acme\n  android:\n    enrollment: {}\n",
    );
    let enrollment = resolved
        .config
        .tenant
        .android
        .as_ref()
        .and_then(|a| a.enrollment.as_ref())
        .expect("android enrollment");
    assert_eq!(
        enrollment.mode,
        mttx_config::AndroidEnrollmentMode::DeviceOwner
    );
    assert_eq!(enrollment.token_ttl_minutes, None);
    let resolved = ok(
        &dir,
        "explicit.yaml",
        "tenant:\n  name: Acme\n  android:\n    enrollment:\n      mode: work_profile\n      token_ttl_minutes: 30\n",
    );
    let enrollment = resolved
        .config
        .tenant
        .android
        .as_ref()
        .and_then(|a| a.enrollment.as_ref())
        .expect("android enrollment");
    assert_eq!(
        enrollment.mode,
        mttx_config::AndroidEnrollmentMode::WorkProfile
    );
    assert_eq!(enrollment.token_ttl_minutes, Some(30));
}

#[test]
fn extended_file_paths_stay_relative_and_policy_sources_are_normalised() {
    let dir = TempDir::new();
    dir.write("shared/android.yaml", ANDROID_POLICY);
    dir.write("shared/base.yaml", "policies:\n  - ./android.yaml\n");
    dir.write(
        "android.yaml",
        "type: android\npayload:\n  cameraDisabled: false\n",
    );
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        "extends: shared/base.yaml\ntenant:\n  name: Acme\n",
    );
    let [mttx_config::PolicyEntry::Android(policy)] = resolved.config.policies.as_slice() else {
        panic!(
            "expected one Android policy: {:?}",
            resolved.config.policies
        );
    };
    // The source stays relative to the configuration root so it is a stable identity.
    assert_eq!(policy.source, "shared/android.yaml");
    assert_eq!(
        serde_json::to_value(&policy.document).expect("policy json")["payload"]["cameraDisabled"],
        serde_json::Value::Bool(true)
    );

    let dir = TempDir::new();
    dir.write("policies/android.yaml", ANDROID_POLICY);
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        "tenant:\n  name: Acme\npolicies:\n  - ./policies/../policies/android.yaml\n",
    );
    let [mttx_config::PolicyEntry::Android(policy)] = resolved.config.policies.as_slice() else {
        panic!("expected one Android policy");
    };
    assert_eq!(policy.source, "policies/android.yaml");

    let dir = TempDir::new();
    dir.write("brand/logo.png", [1u8, 2, 3]);
    dir.write("brand/brand.yaml", "tenant:\n  icon: !File ./logo.png\n");
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        "extends: brand/brand.yaml\ntenant:\n  name: Acme\n",
    );
    let icon = resolved.config.tenant.icon.expect("icon");
    assert_eq!(icon.file.sha256, Sha256::from_bytes(&[1, 2, 3]));
    assert_eq!(resolved.asset_paths.len(), 1);
    assert!(resolved.asset_paths[0].path.ends_with("brand/logo.png"));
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
        let diagnostics = fail(
            &dir,
            &format!("case-{index}.yaml"),
            &format!("tenant:\n  name: Acme\n  domain: {value}\n"),
        );
        assert!(
            codes(&diagnostics).contains(&code),
            "{value}: expected {code}, got {:?}",
            codes(&diagnostics)
        );
    }
}

#[test]
fn secret_references_are_collected_in_source_order_and_checked() {
    let dir = TempDir::new();
    dir.write(
        "base.yaml",
        "tenant:\n  support:\n    name: Help\n    email: !Secret support@3\n",
    );
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        r#"extends: ./base.yaml
tenant:
  name: Acme
  domain: {"$secret": "domain", "version": 2}
  sso:
    providers:
      - id: okta
        protocol: oidc
        oidc:
          issuer: https://example.okta.com
          client_id: abc
          client_secret: {"$secret": "okta-secret", "version": 1}
"#,
    );
    let refs: Vec<String> = resolved
        .secret_refs
        .iter()
        .map(|site| format!("{}@{}", site.name(), site.version()))
        .collect();
    assert_eq!(refs, ["domain@2", "okta-secret@1", "support@3"]);
    let support = resolved.secret_refs.last().expect("support ref");
    assert!(support.span.file.ends_with("base.yaml"));
    assert_eq!(support.span.start.line, 4);

    let dir = TempDir::new();
    let resolved = ok(
        &dir,
        "mattrax.yaml",
        r#"tenant:
  name: Acme
  domain: !Secret current@2
  support:
    name: !Secret stale@1
    email: !Secret deleted@1
accounts:
  - email: admin@example.com
    name: !Secret missing@1
"#,
    );
    let diagnostics = resolved.check_secrets(&[
        secret_info("current", 2, false),
        secret_info("stale", 2, false),
        secret_info("deleted", 1, true),
    ]);
    assert_eq!(
        codes(&diagnostics),
        ["stale-secret", "missing-secret", "missing-secret"]
    );
    assert!(diagnostics.render().contains("!Secret stale@2"));
}

#[test]
fn malformed_policy_entries_and_apns_are_reported() {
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
        let diagnostics = fail(
            &dir,
            &format!("case-{index}.yaml"),
            &format!("tenant:\n  name: Acme\npolicies:\n  {entry}\n"),
        );
        assert!(
            codes(&diagnostics).contains(&code),
            "{entry}: expected {code}, got {:?}",
            codes(&diagnostics)
        );
    }
    resolve(&dir.write(
        "apple.yaml",
        "tenant:\n  name: Acme\n  apple:\n    enrollment:\n      max_devices: 5\n",
    ))
    .expect("apple enrollment needs no apns block");
    assert_eq!(
        codes(&fail(
            &dir,
            "apns.yaml",
            "tenant:\n  name: Acme\n  apple:\n    apns:\n      apple_id: it@acme.example\n"
        )),
        ["schema"]
    );
}
