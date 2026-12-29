#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The generated OpenAPI document.

use std::collections::BTreeSet;

use mttx_api::operation_errors;
use mttx_testkit::TestServer;
use serde_json::{Value, json};

const TYPED_ERROR: &str = "A typed error response.";
const DECODE_DEFAULT: &str = "The request could not be decoded.";

const COMMITTED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../packages/api/openapi.json"
);

#[tokio::test]
async fn committed_document_matches_the_server() {
    let server = TestServer::new().await;
    let spec = ruse_openapi::generate(
        &server.router,
        ruse_openapi::Info::new("Mattrax", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    let generated = format!(
        "{}\n",
        serde_json::to_string_pretty(spec.as_value()).unwrap()
    );
    if std::env::var_os("MATTRAX_UPDATE_OPENAPI").is_some() {
        std::fs::write(COMMITTED, &generated).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(COMMITTED).unwrap_or_default();
    assert!(
        committed == generated,
        "packages/api/openapi.json is out of date; run `pnpm api:generate`"
    );
}

#[tokio::test]
async fn internal_endpoints_are_excluded_from_openapi() {
    let server = TestServer::new().await;
    let spec =
        ruse_openapi::generate(&server.router, ruse_openapi::Info::new("Mattrax", "test")).unwrap();
    let document = spec.as_value();
    let paths = document["paths"].as_object().unwrap();

    assert!(paths.contains_key("/api/v1/health"));
    assert!(paths.contains_key("/api/v1/tenants/{tenant}/enrollment"));
    assert!(paths.contains_key("/oauth/token"));

    let internal: Vec<&String> = paths
        .keys()
        .filter(|path| {
            path.starts_with("/api/v1/blobs")
                || path.starts_with("/internal/blobs")
                || path.starts_with("/enroll")
                || path.starts_with("/mdm")
        })
        .collect();
    assert_eq!(internal, Vec::<&String>::new(), "internal paths in OpenAPI");
}

#[tokio::test]
async fn policies_are_described_as_objects() {
    let server = TestServer::new().await;
    let spec =
        ruse_openapi::generate(&server.router, ruse_openapi::Info::new("Mattrax", "test")).unwrap();
    let schemas = &spec.as_value()["components"]["schemas"];

    assert_eq!(
        schemas["PolicyEntry"]["anyOf"].as_array().map(Vec::len),
        Some(3)
    );
    assert_eq!(schemas["ApplePolicy"]["type"], "object");
    assert_eq!(schemas["AndroidPolicy"]["type"], "object");
    assert_eq!(
        schemas["AndroidPolicy"]["properties"]["document"]["type"],
        "object"
    );
}

const CONFIG_TYPES: [&str; 15] = [
    "ResolvedConfig",
    "TenantConfig",
    "Provider",
    "OidcConfig",
    "SamlConfig",
    "AccessEntry",
    "PolicyEntry",
    "PolicyConditions",
    "ApplePolicy",
    "ApplePolicyContent",
    "AndroidPolicy",
    "AndroidConfig",
    "AndroidEnrollment",
    "AppleConfig",
    "Os",
];

async fn document() -> Value {
    let server = TestServer::new().await;
    ruse_openapi::generate(&server.router, ruse_openapi::Info::new("Mattrax", "test"))
        .unwrap()
        .into_value()
}

fn operation<'a>(document: &'a Value, operation_id: &str) -> &'a Value {
    document["paths"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_object)
        .flat_map(|item| item.values())
        .find(|operation| operation["operationId"] == operation_id)
        .unwrap_or_else(|| panic!("no operation {operation_id}"))
}

fn collect_refs<'a>(value: &'a Value, refs: &mut Vec<&'a str>) {
    match value {
        Value::Object(map) => {
            if let Some(reference) = map.get("$ref").and_then(Value::as_str) {
                refs.push(reference);
            }
            map.values().for_each(|child| collect_refs(child, refs));
        }
        Value::Array(items) => items.iter().for_each(|item| collect_refs(item, refs)),
        _ => {}
    }
}

#[tokio::test]
async fn tenant_configuration_is_one_schema_per_type() {
    let document = document().await;
    let schemas = document["components"]["schemas"].as_object().unwrap();

    for name in CONFIG_TYPES {
        assert!(schemas.contains_key(name), "{name} is not a component");
        assert!(!schemas.contains_key(&format!("{name}_Serialize")));
        assert!(!schemas.contains_key(&format!("{name}_Deserialize")));
    }
    assert_eq!(schemas["ResolvedConfig"]["title"], "ResolvedConfig");
}

#[tokio::test]
async fn configuration_requests_and_responses_share_resolved_config() {
    let document = document().await;
    let schemas = &document["components"]["schemas"];

    let create_tenant = operation(&document, "createTenant");
    assert_eq!(
        create_tenant["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/CreateTenantRequest"
    );
    assert_eq!(
        schemas["CreateTenantRequest"]["properties"]["config"]["anyOf"][0]["$ref"],
        "#/components/schemas/ResolvedConfig"
    );

    let create_deployment = operation(&document, "createDeployment");
    assert_eq!(
        create_deployment["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/CreateDeploymentRequest"
    );
    assert_eq!(
        schemas["CreateDeploymentRequest"]["properties"]["config"]["$ref"],
        "#/components/schemas/ResolvedConfig"
    );

    let deployment_config = operation(&document, "getDeploymentConfig");
    assert_eq!(
        deployment_config["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ResolvedConfig"
    );
}

#[tokio::test]
async fn every_reference_resolves_to_a_component() {
    let document = document().await;
    let schemas = document["components"]["schemas"].as_object().unwrap();
    let mut refs = Vec::new();
    collect_refs(&document["paths"], &mut refs);
    collect_refs(&document["components"], &mut refs);

    assert!(!refs.is_empty());
    for reference in refs {
        let name = reference
            .strip_prefix("#/components/schemas/")
            .unwrap_or_else(|| panic!("{reference} is not a schema reference"));
        assert!(schemas.contains_key(name), "{reference} does not resolve");
    }
}

#[tokio::test]
async fn resolved_config_keeps_field_docs_and_optional_fields() {
    let document = document().await;
    let schemas = &document["components"]["schemas"];

    assert_eq!(
        schemas["ResolvedConfig"]["required"],
        serde_json::json!(["tenant"])
    );
    assert_eq!(
        schemas["TenantConfig"]["required"],
        serde_json::json!(["name"])
    );
    let id = &schemas["TenantConfig"]["properties"]["id"];
    assert_eq!(id["type"], "string");
    assert_eq!(
        id["description"],
        "The Mattrax tenant identifier. Optional while a repository is being set up."
    );
    assert_eq!(
        schemas["TenantConfig"]["properties"]["providers"]["items"]["$ref"],
        "#/components/schemas/Provider"
    );
}

fn each_operation(document: &Value) -> Vec<&Value> {
    document["paths"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_object)
        .flat_map(|item| item.values())
        .filter(|operation| operation.get("operationId").is_some())
        .collect()
}

fn error_schema_of(operation: &Value) -> &str {
    let content = operation["responses"]["500"]["content"]
        .as_object()
        .unwrap();
    let reference = content.values().next().unwrap()["schema"]["$ref"]
        .as_str()
        .unwrap();
    reference.strip_prefix("#/components/schemas/").unwrap()
}

#[tokio::test]
async fn every_error_response_has_a_specific_description() {
    let document = document().await;
    for operation in each_operation(&document) {
        let id = operation["operationId"].as_str().unwrap();
        for (status, response) in operation["responses"].as_object().unwrap() {
            if status.parse::<u16>().unwrap() < 400 {
                continue;
            }
            let description = response["description"]
                .as_str()
                .unwrap_or_else(|| panic!("{id} {status} has no description"));
            assert!(
                !description.is_empty()
                    && description != TYPED_ERROR
                    && description != DECODE_DEFAULT,
                "{id} {status} is generic: {description:?}"
            );
        }
    }
}

#[tokio::test]
async fn each_typed_error_status_lists_its_codes() {
    let document = document().await;
    let mut checked = 0;
    for operation in each_operation(&document) {
        let id = operation["operationId"].as_str().unwrap();
        let Some(errors) = operation_errors(id) else {
            continue;
        };
        checked += 1;
        let statuses: BTreeSet<u16> = errors.iter().map(|info| info.status).collect();
        for status in statuses {
            let description = operation["responses"][status.to_string()]["description"]
                .as_str()
                .unwrap_or_else(|| panic!("{id} has no {status} response"));
            assert!(
                !description.starts_with(&status.to_string()),
                "{id} {status} repeats its status: {description}"
            );
            for info in errors.iter().filter(|info| info.status == status) {
                assert!(
                    description.contains(&format!("- `{}` — {}", info.code, info.description)),
                    "{id} {status} does not describe {}",
                    info.code
                );
            }
        }
    }
    assert!(checked > 30, "only {checked} operations have typed errors");
}

#[tokio::test]
async fn every_error_schema_describes_each_variant() {
    let document = document().await;
    let schemas = document["components"]["schemas"].as_object().unwrap();
    for (name, schema) in schemas.iter().filter(|(name, _)| name.ends_with("Error")) {
        let Some(variants) = schema.get("anyOf").and_then(Value::as_array) else {
            continue;
        };
        for variant in variants {
            assert!(
                variant["description"].as_str().is_some(),
                "{name} has an undescribed variant: {variant}"
            );
        }
    }
    for operation in each_operation(&document) {
        let id = operation["operationId"].as_str().unwrap();
        let Some(errors) = operation_errors(id) else {
            continue;
        };
        let variants = schemas[error_schema_of(operation)]["anyOf"]
            .as_array()
            .unwrap_or_else(|| panic!("{id} errors are not a union"));
        for info in errors {
            let variant = variants
                .iter()
                .find(|variant| {
                    variant["properties"]
                        .as_object()
                        .into_iter()
                        .flat_map(|properties| properties.values())
                        .any(|property| property["const"] == info.code)
                })
                .unwrap_or_else(|| panic!("{id} has no variant for {}", info.code));
            assert_eq!(
                variant["description"], info.description,
                "{id} {}",
                info.code
            );
        }
    }
}

#[tokio::test]
async fn oauth_token_errors_are_documented_as_json() {
    let document = document().await;
    let operation = operation(&document, "oauthToken");
    let expected = [
        (
            "400",
            vec![
                "authorization_pending",
                "access_denied",
                "expired_token",
                "invalid_grant",
            ],
        ),
        ("500", vec!["server_error"]),
    ];
    for (status, codes) in expected {
        let response = &operation["responses"][status];
        assert_eq!(
            response["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/PostOAuthTokenError"
        );
        assert!(
            response["content"]
                .get("application/problem+json")
                .is_none()
        );
        let description = response["description"].as_str().unwrap();
        for code in codes {
            assert!(
                description.contains(&format!("`{code}`")),
                "{status} lacks {code}"
            );
        }
    }
}

#[tokio::test]
async fn undecodable_requests_explain_the_decode_error_body() {
    let document = document().await;
    let response = &operation(&document, "restoreTenant")["responses"]["400"];
    let description = response["description"].as_str().unwrap();
    assert!(description.contains("The request is malformed"));
    assert!(description.contains("`location`"));
    assert!(description.contains("`invalid-tenant`"));
    assert_eq!(
        response["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/DecodeError"
    );
    assert_eq!(
        response["content"]["application/problem+json"]["schema"]["$ref"],
        "#/components/schemas/RestoreTenantError"
    );
}

#[tokio::test]
async fn no_schema_is_split_by_phase() {
    let document = document().await;
    let schemas = document["components"]["schemas"].as_object().unwrap();
    for name in schemas.keys() {
        assert!(
            !name.ends_with("_Serialize") && !name.ends_with("_Deserialize"),
            "{name} is a phase twin"
        );
    }
}

#[tokio::test]
async fn device_action_type_is_one_schema_with_optional_string_fields() {
    let document = document().await;
    let schemas = &document["components"]["schemas"];
    let action_type = &schemas["DeviceActionType"];
    assert_eq!(action_type["title"], "DeviceActionType");

    let variants = action_type["oneOf"].as_array().unwrap();
    for (kind, fields) in [
        ("lock", vec!["message", "phone_number"]),
        (
            "enable_lost_mode",
            vec!["message", "phone_number", "footnote"],
        ),
    ] {
        let variant = variants
            .iter()
            .find(|variant| variant["properties"]["type"]["const"] == kind)
            .unwrap_or_else(|| panic!("no {kind} variant"));
        assert_eq!(variant["required"], serde_json::json!(["type"]));
        for field in fields {
            let property = &variant["properties"][field];
            assert_eq!(property["type"], "string", "{kind}.{field}");
            assert!(
                property.get("anyOf").is_none(),
                "{kind}.{field} is nullable"
            );
        }
    }
}

#[tokio::test]
async fn device_action_type_is_referenced_by_request_and_response() {
    let document = document().await;
    let schemas = &document["components"]["schemas"];
    let reference = "#/components/schemas/DeviceActionType";

    let create = operation(&document, "createDeviceAction");
    assert_eq!(
        create["requestBody"]["content"]["application/json"]["schema"]["$ref"],
        reference
    );

    let mut refs = Vec::new();
    collect_refs(&schemas["DeviceAction"], &mut refs);
    assert!(
        refs.contains(&reference),
        "DeviceAction does not reference {reference}"
    );
}

#[tokio::test]
async fn sign_in_protocol_is_its_own_group_and_internal_routes_are_marked() {
    let document = document().await;

    for (path, method) in [
        ("/auth/sso/callback", "get"),
        ("/auth/sso/acs", "post"),
        ("/auth/sso/metadata", "get"),
    ] {
        assert_eq!(
            document["paths"][path][method]["tags"],
            json!(["Protocol"]),
            "{path}"
        );
    }
    for (path, method) in [
        ("/internal/auth/sso/start", "post"),
        ("/internal/handoffs/{handoff}", "get"),
        ("/internal/handoffs/{handoff}/confirm", "post"),
        ("/internal/handoffs/{handoff}/deny", "post"),
    ] {
        assert_eq!(
            document["paths"][path][method]["x-mattrax-internal"],
            json!(true),
            "{path}"
        );
    }
}

#[tokio::test]
async fn public_document_leaves_out_internal_operations() {
    let document = document().await;
    let mut public = document.clone();
    mttx_api::openapi::hide_internal(&mut public);

    let visible = each_operation(&public);
    assert!(
        visible
            .iter()
            .all(|operation| operation["x-mattrax-internal"] != json!(true))
    );
    let expected = each_operation(&document)
        .into_iter()
        .filter(|operation| operation["x-mattrax-internal"] != json!(true))
        .count();
    assert_eq!(visible.len(), expected);
    assert!(
        public["paths"]
            .as_object()
            .unwrap()
            .keys()
            .all(|path| !path.starts_with("/internal"))
    );
    assert!(public["paths"]["/auth/sso/callback"]["get"].is_object());
}

fn tag_names(document: &Value) -> Vec<&str> {
    document["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tag| tag["name"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn tags_are_in_sidebar_order_with_internal_last() {
    let document = document().await;
    let tags = tag_names(&document);
    assert_eq!(
        tags,
        [
            "Tenants",
            "Deployments",
            "Secrets",
            "Domains",
            "Devices",
            "Audit",
            "Apple",
            "Auth",
            "OAuth",
            "Protocol",
            "Internal",
        ]
    );

    let mut public = document.clone();
    mttx_api::openapi::hide_internal(&mut public);
    assert_eq!(tag_names(&public), &tags[..10]);
}

#[tokio::test]
async fn health_is_untagged() {
    let document = document().await;
    let health = &document["paths"]["/api/v1/health"]["get"];
    assert_eq!(health["operationId"], "getHealth");
    assert!(health.get("tags").is_none(), "health has tags: {health}");
}
