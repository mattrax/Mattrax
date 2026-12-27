#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The generated OpenAPI document.

use mttx_testkit::TestServer;
use serde_json::Value;

#[tokio::test]
async fn internal_endpoints_are_excluded_from_openapi() {
    let server = TestServer::new().await;
    let spec =
        ruse_openapi::generate(&server.router, ruse_openapi::Info::new("Mattrax", "test")).unwrap();
    let document = spec.as_value();
    let paths = document["paths"].as_object().unwrap();

    assert!(paths.contains_key("/api/v1/health"));
    assert!(paths.contains_key("/api/v1/enrollments/{tenant}"));
    assert!(paths.contains_key("/oauth/token"));

    let internal: Vec<&String> = paths
        .keys()
        .filter(|path| {
            path.starts_with("/api/v1/blobs")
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
        Some(2)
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
