#![allow(clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use mttx_config::{Asset, AssetFile, Text, resolve};
use mttx_domain::{SecretName, Sha256, TenantId};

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

fn secret(name: &str) -> SecretName {
    SecretName::parse(name).expect("valid secret name")
}

fn first_code(diagnostics: &mttx_config::Diagnostics, code: &str) -> bool {
    diagnostics.iter().any(|diagnostic| diagnostic.code == code)
}

#[test]
fn yaml_tags_and_files_resolve() {
    let dir = TempDir::new();
    dir.write("logo.bin", [0u8, 1, 2, 255]);
    dir.write("support-name.txt", "Acme Support\n");
    let config_path = dir.write(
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

    let resolved = resolve(&config_path).expect("config should resolve");

    assert_eq!(resolved.config.tenant.name, "Acme");
    let icon = resolved
        .config
        .tenant
        .icon
        .as_ref()
        .expect("icon should resolve");
    let expected_sha = Sha256::from_bytes(&[0u8, 1, 2, 255]);
    assert_eq!(icon.file.sha256, expected_sha);
    assert_eq!(icon.file.size, 4);
    assert_eq!(icon.file.name, "logo.bin");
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
    assert_eq!(ci.github.len(), 1);
    assert_eq!(ci.github[0].repository, "acme/mdm");
    assert_eq!(ci.github[0].git_ref.as_deref(), Some("refs/heads/main"));
    assert_eq!(ci.github[0].environment.as_deref(), Some("production"));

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

    let now = mttx_domain::Timestamp::now();
    let known = vec![mttx_domain::SecretInfo {
        name: secret("support-email"),
        latest_version: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
    }];
    let missing = resolved.check_secrets(&known);
    assert_eq!(missing.len(), 2);
    assert!(missing.iter().all(|d| d.code == "missing-secret"));
    let rendered = missing.render();
    assert!(rendered.contains("missing-secret"));
    assert!(rendered.contains("mttx secret create acme-domain"));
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
    let merged_path = dir.write(
        "mattrax.yaml",
        r#"extends: ./base.yaml
tenant:
  id: tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV
  domain: example.com
"#,
    );

    let resolved = resolve(&merged_path).expect("merged config should resolve");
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
    assert_eq!(resolved.config.accounts.len(), 1);
    assert_eq!(resolved.sources.len(), 2);

    let conflict_path = dir.write(
        "conflict.yaml",
        r#"extends:
  - ./base.yaml
tenant:
  name: Other
"#,
    );
    let diagnostics = resolve(&conflict_path).expect_err("duplicate leaf must fail");
    let conflict = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "extends-conflict")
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
accounts:
  - email: other@example.com
"#,
    );
    let diagnostics = resolve(&array_conflict).expect_err("duplicate array must fail");
    assert!(first_code(&diagnostics, "extends-conflict"));
}

#[test]
fn extends_diamond_loads_shared_file_once() {
    let dir = TempDir::new();
    dir.write(
        "shared.yaml",
        r#"tenant:
  name: Acme
"#,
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

    let resolved = resolve(&root).expect("diamond extends should resolve");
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
fn extends_cycle_is_an_error() {
    let dir = TempDir::new();
    dir.write("a.yaml", "extends: ./b.yaml\n");
    let b = dir.write("b.yaml", "extends: ./a.yaml\n");

    let diagnostics = resolve(&b).expect_err("cycle must fail");
    assert!(first_code(&diagnostics, "extends-cycle"));
    let rendered = diagnostics.render();
    assert!(rendered.contains("extends-cycle"));
    assert!(rendered.contains("a.yaml"));
    assert!(rendered.contains("b.yaml"));
}

#[test]
fn json_tags_resolve() {
    let dir = TempDir::new();
    dir.write("logo.bin", [9u8, 8, 7]);
    dir.write("support.txt", "Support team");
    let config_path = dir.write(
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

    let resolved = resolve(&config_path).expect("JSON config should resolve");
    let icon = resolved.config.tenant.icon.as_ref().expect("icon");
    assert_eq!(icon.file.sha256, Sha256::from_bytes(&[9u8, 8, 7]));
    assert_eq!(icon.file.size, 3);
    assert_eq!(icon.file.name, "logo.bin");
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
            sha256: Sha256::from_bytes(&[9u8, 8, 7]),
            size: 3,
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
    let diagnostics = resolve(&unknown_tag).expect_err("unknown tag must fail");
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
    let diagnostics = resolve(&reserved).expect_err("reserved key must fail");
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
    let diagnostics = resolve(&bad_secret).expect_err("invalid secret name must fail");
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
    let diagnostics = resolve(&config_path).expect_err("typo must fail");
    let schema = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "schema")
        .expect("schema diagnostic");
    assert!(
        schema.message.contains("unknown field") && schema.message.contains("emial"),
        "unexpected message: {}",
        schema.message
    );
    assert_eq!(schema.primary.start.line, 5);
    assert!(diagnostics.render().contains("error[schema]"));

    let type_error = dir.write("wrong-type.yaml", "tenant:\n  name: 42\n");
    let diagnostics = resolve(&type_error).expect_err("wrong type must fail");
    let schema = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "schema")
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
    let diagnostics = resolve(&config_path).expect_err("missing file must fail");
    let missing = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "missing-file")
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
    let diagnostics = resolve(&config_path).expect_err("directory must fail");
    assert!(first_code(&diagnostics, "not-a-file"));

    dir.write("text.bin", [0xff, 0xfe, 0xfd]);
    let config_path = dir.write(
        "non-utf8.yaml",
        r#"tenant:
  name: !File ./text.bin
"#,
    );
    let diagnostics = resolve(&config_path).expect_err("binary text must fail");
    assert!(first_code(&diagnostics, "non-utf8"));
}
