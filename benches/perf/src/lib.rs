use std::path::{Path, PathBuf};
use std::sync::Arc;

use mttx_config::{DiskFiles, resolve};
use mttx_definitions::{Source, bundle, load, load_bundle, load_dir, read_dir};
use mttx_policy::{
    Catalog, DocumentKind, Target, check_policy, compile_apple_yaml, compile_windows,
};
use mttx_source::{Diagnostic, parse_document};

pub mod alloc;
pub mod fixtures;

pub struct Scenario {
    pub area: &'static str,
    pub name: &'static str,
    pub run: Box<dyn Fn()>,
}

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

pub fn definitions_dir() -> PathBuf {
    fixtures().join("definitions")
}

pub fn tenant_config() -> PathBuf {
    fixtures().join("tenant/mattrax.yaml")
}

pub fn policy_path(name: &str) -> PathBuf {
    fixtures().join("tenant/policies").join(name)
}

pub fn definitions_bundle() -> Vec<u8> {
    let files = read_dir(&definitions_dir()).expect("definitions fixture");
    let loaded = load(files);
    let source = loaded.source.expect("definitions fixture is valid");
    bundle(&source)
}

fn catalog(bytes: &[u8]) -> Catalog {
    let source: Source = load_bundle(bytes).expect("bundle fixture is valid");
    Catalog::new([source])
}

fn policy_node(name: &str) -> mttx_source::Node {
    let path = policy_path(name);
    let text = std::fs::read_to_string(&path).expect("policy fixture");
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    parse_document(&path, &text, &mut diagnostics).expect("policy fixture parses")
}

pub fn scenarios() -> Vec<Scenario> {
    let bundle_bytes: Arc<Vec<u8>> = Arc::new(definitions_bundle());
    let catalog = Arc::new(catalog(&bundle_bytes));
    let apple_node = Arc::new(policy_node("restrictions.apple.yaml"));
    let windows_node = Arc::new(policy_node("device-lock.windows.yaml"));
    let config = Arc::new(
        resolve(tenant_config(), &DiskFiles)
            .expect("tenant fixture resolves")
            .config,
    );
    let config_json: Arc<Vec<u8>> =
        Arc::new(serde_json::to_vec(&*config).expect("config serialises"));

    let mut out = Vec::new();

    out.push(Scenario {
        area: "definitions",
        name: "read_and_load_yaml_dir",
        run: Box::new(|| {
            std::hint::black_box(load_dir(&definitions_dir()).expect("definitions"));
        }),
    });
    out.push(Scenario {
        area: "definitions",
        name: "read_and_load_yaml_dir_sequential",
        run: Box::new(|| {
            let files = read_dir(&definitions_dir()).expect("definitions");
            std::hint::black_box(load(files));
        }),
    });
    {
        let bytes = bundle_bytes.clone();
        out.push(Scenario {
            area: "definitions",
            name: "load_bundle",
            run: Box::new(move || {
                std::hint::black_box(load_bundle(&bytes).expect("bundle"));
            }),
        });
    }
    {
        let bytes = bundle_bytes.clone();
        out.push(Scenario {
            area: "definitions",
            name: "json_value_parse_only",
            run: Box::new(move || {
                std::hint::black_box(
                    serde_json::from_slice::<serde_json::Value>(&bytes).expect("json"),
                );
            }),
        });
    }
    {
        let bytes = bundle_bytes.clone();
        let source: Source = load_bundle(&bytes).expect("bundle");
        out.push(Scenario {
            area: "definitions",
            name: "bundle_encode",
            run: Box::new(move || {
                std::hint::black_box(bundle(&source));
            }),
        });
    }
    out.push(Scenario {
        area: "config",
        name: "resolve_example_tenant",
        run: Box::new(|| {
            std::hint::black_box(resolve(tenant_config(), &DiskFiles).expect("tenant"));
        }),
    });
    {
        let config = config.clone();
        out.push(Scenario {
            area: "config",
            name: "resolved_json_encode",
            run: Box::new(move || {
                std::hint::black_box(serde_json::to_vec(&*config).expect("encode"));
            }),
        });
    }
    {
        let bytes = config_json.clone();
        out.push(Scenario {
            area: "config",
            name: "resolved_json_decode",
            run: Box::new(move || {
                std::hint::black_box(
                    serde_json::from_slice::<mttx_config::ResolvedConfig>(&bytes).expect("decode"),
                );
            }),
        });
    }
    {
        let catalog = catalog.clone();
        let node = apple_node.clone();
        out.push(Scenario {
            area: "policy",
            name: "compile_apple_restrictions",
            run: Box::new(move || {
                std::hint::black_box(
                    compile_apple_yaml(&node, &catalog, "perf").expect("compiles"),
                );
            }),
        });
    }
    {
        let catalog = catalog.clone();
        let node = windows_node.clone();
        out.push(Scenario {
            area: "policy",
            name: "compile_windows_device_lock",
            run: Box::new(move || {
                std::hint::black_box(compile_windows(&node, &catalog, "perf").expect("compiles"));
            }),
        });
    }
    {
        let catalog = catalog.clone();
        let path = fixtures().join("editor/restrictions-typo.apple.yaml");
        let bytes = std::fs::read(&path).expect("typo fixture");
        out.push(Scenario {
            area: "policy",
            name: "lint_apple_restrictions_typo",
            run: Box::new(move || {
                std::hint::black_box(editor_check(
                    DocumentKind::AppleYaml,
                    &path,
                    &bytes,
                    &catalog,
                ));
            }),
        });
    }
    {
        let catalog = catalog.clone();
        let path = policy_path("restrictions.apple.yaml");
        let bytes = std::fs::read(&path).expect("apple policy fixture");
        out.push(Scenario {
            area: "policy",
            name: "lint_apple_restrictions_valid",
            run: Box::new(move || {
                std::hint::black_box(editor_check(
                    DocumentKind::AppleYaml,
                    &path,
                    &bytes,
                    &catalog,
                ));
            }),
        });
    }
    {
        let catalog = catalog.clone();
        let path = policy_path("device-lock.windows.yaml");
        let bytes = std::fs::read(&path).expect("windows policy fixture");
        out.push(Scenario {
            area: "policy",
            name: "lint_windows_device_lock",
            run: Box::new(move || {
                std::hint::black_box(editor_check(
                    DocumentKind::WindowsPolicy,
                    &path,
                    &bytes,
                    &catalog,
                ));
            }),
        });
    }
    {
        let node = policy_android_text("hello_android.yaml");
        out.push(Scenario {
            area: "android",
            name: "parse_validate_hello_policy",
            run: Box::new(move || {
                let document =
                    mttx_android_policy::PolicyDocument::parse(&node, false).expect("parses");
                std::hint::black_box(document.validate().expect("validates"));
            }),
        });
    }
    {
        let body = Arc::new(checkin_declarative_management());
        out.push(Scenario {
            area: "apple",
            name: "checkin_plist_decode",
            run: Box::new(move || {
                std::hint::black_box(
                    mttx_apple_protocol::CheckinRequest::from_plist(&body).expect("decodes"),
                );
            }),
        });
    }
    {
        let query = AUDIT_QUERY;
        out.push(Scenario {
            area: "audit",
            name: "query_parse",
            run: Box::new(move || {
                let now = mttx_domain::Timestamp::from_unix_timestamp(1_800_000_000).expect("time");
                std::hint::black_box(mttx_domain::audit::query::parse(query, now).expect("parses"));
            }),
        });
    }
    {
        let bundle = Arc::new(apple_bundle(&catalog, &apple_node, 10));
        let encoded: Arc<Vec<u8>> = Arc::new(serde_json::to_vec(&*bundle).expect("bundle encodes"));
        let facts = Arc::new(apple_dm_policy::DeviceFacts {
            os: Some("macos".to_owned()),
            os_version: Some("26.3".to_owned()),
            product_name: Some("Mac16,12".to_owned()),
            model: Some("MacBook Air".to_owned()),
            serial_number: Some("PERFSERIAL01".to_owned()),
            udid: Some("00008112-001A2C3D4E5F6071".to_owned()),
        });
        {
            let bundle = bundle.clone();
            let facts = facts.clone();
            out.push(Scenario {
                area: "apple",
                name: "build_manifest_10_policies",
                run: Box::new(move || {
                    std::hint::black_box(mttx_api_backend::apple_deploy::build_manifest(
                        &bundle,
                        &facts,
                        "Example School",
                        "https://manage.example.com",
                    ));
                }),
            });
        }
        out.push(Scenario {
            area: "apple",
            name: "stored_bundle_json_decode_10_policies",
            run: Box::new(move || {
                std::hint::black_box(
                    serde_json::from_slice::<mttx_api_backend::apple_deploy::AppleDeploymentBundle>(&encoded)
                        .expect("decodes"),
                );
            }),
        });
    }
    out
}

fn editor_check(kind: DocumentKind, path: &Path, bytes: &[u8], catalog: &Catalog) -> usize {
    let checked = match check_policy(kind, path, bytes, &Target::default(), catalog, 0, false) {
        Ok(checked) => checked,
        Err(diagnostics) => return diagnostics.len(),
    };
    let node = checked.parsed.document;
    let json = node.to_json(&mut Vec::new());
    let invalid = match kind {
        _ if catalog.is_empty() => None,
        DocumentKind::AppleYaml => compile_apple_yaml(&node, catalog, "perf").err(),
        DocumentKind::WindowsPolicy => compile_windows(&node, catalog, "perf").err(),
        _ => None,
    };
    usize::from(json.is_some()) + invalid.map_or(0, |items| items.len()) + checked.lints.len()
}

fn apple_bundle(
    catalog: &Catalog,
    node: &mttx_source::Node,
    count: usize,
) -> mttx_api_backend::apple_deploy::AppleDeploymentBundle {
    let mut bundle = mttx_api_backend::apple_deploy::AppleDeploymentBundle::default();
    for index in 0..count {
        let source = format!("policies/restrictions-{index}.apple.yaml");
        let bytes = compile_apple_yaml(node, catalog, &source).expect("compiles");
        let compiled = apple_dm_policy::compile_policy(
            &source,
            apple_dm_policy::ApplePolicyKind::Profile,
            &bytes,
            "https://manage.example.com",
            false,
        )
        .expect("compiles to a declaration");
        bundle
            .policies
            .push(mttx_api_backend::apple_deploy::StoredApplePolicy {
                source: compiled.source,
                kind: compiled.kind,
                conditions: None,
                declaration: compiled.declaration,
                asset: None,
            });
    }
    bundle
}

const AUDIT_QUERY: &str = "kind:deployment.* (outcome:failure OR actor:\"ci@example.com\") after:-24h device:dev_01J9ZK3Y4F5G6H7J8K9M0N1P2Q";

fn policy_android_text(name: &str) -> String {
    std::fs::read_to_string(policy_path(name)).expect("android policy fixture")
}

fn checkin_declarative_management() -> Vec<u8> {
    let report = serde_json::json!({
        "StatusItems": {
            "management": {"declarationItemsEndpoint": "https://manage.example.com/mdm/ddm/declaration-items"},
            "device": {"model": {"name": "MacBook Air"}, "operatingSystem": {"name": "macOS", "version": "26.3"}}
        },
        "QueryResponses": {"Hardware": "Mac16,12"},
        "Errors": []
    });
    let mut dict = plist::Dictionary::new();
    dict.insert(
        "MessageType".into(),
        plist::Value::String("DeclarativeManagement".into()),
    );
    dict.insert(
        "UDID".into(),
        plist::Value::String("00008112-001A2C3D4E5F6071".into()),
    );
    dict.insert(
        "EnrollmentID".into(),
        plist::Value::String("9F3B1C2D-1111-2222-3333-444455556666".into()),
    );
    dict.insert(
        "Topic".into(),
        plist::Value::String("com.apple.mgmt.External.00000000-0000-0000-0000-000000000000".into()),
    );
    dict.insert(
        "Endpoint".into(),
        plist::Value::String("StatusReport".into()),
    );
    dict.insert(
        "Data".into(),
        plist::Value::Data(serde_json::to_vec(&report).expect("json")),
    );
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, &plist::Value::Dictionary(dict)).expect("plist");
    out
}
