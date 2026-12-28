//! The Mattrax configuration as a definition, so editors can build forms for `mattrax.yaml`.

use mttx_definitions::{Availability, Definition, DefinitionKind, settings_from_json_schema};
use serde_json::Value;

use crate::SourceConfig;

/// The definition of `mattrax.yaml`, with settings derived from the JSON Schema of [`SourceConfig`].
pub fn config_definition() -> Definition {
    let schema = schemars::schema_for!(SourceConfig).to_value();
    Definition {
        id: "mattrax/config".to_owned(),
        kind: DefinitionKind::MattraxConfig,
        target: "mattrax.yaml".to_owned(),
        title: "Mattrax configuration".to_owned(),
        description: schema
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned),
        documentation: None,
        availability: Availability::default(),
        settings: settings_from_json_schema(&schema),
    }
}

pub(crate) fn apple_policy_kind_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf": [
        {"type": "string", "enum": ["profile", "yaml_profile", "declaration", "certificate"]},
        {"type": "null"}
    ]})
}

pub(crate) fn apple_policy_conditions_schema(
    _: &mut schemars::SchemaGenerator,
) -> schemars::Schema {
    schemars::json_schema!({"anyOf": [
        {
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "os": {"anyOf": [
                    {"type": "string", "enum": ["macos", "ios", "ipados", "tvos", "visionos"]},
                    {"type": "null"}
                ]},
                "os_version": {"type": ["string", "null"]}
            }
        },
        {"type": "null"}
    ]})
}

#[cfg(test)]
mod tests {
    use mttx_definitions::check_definition;

    use super::config_definition;

    #[test]
    fn config_definition_passes_checks_and_describes_the_file() {
        let definition = config_definition();
        let problems = check_definition(&definition);
        assert!(problems.is_empty(), "{problems:?}");
        let keys: Vec<&str> = definition
            .settings
            .iter()
            .map(|setting| setting.key.as_str())
            .collect();
        assert!(
            keys.contains(&"tenant") && keys.contains(&"policies") && keys.contains(&"definitions")
        );
        let tenant = definition
            .settings
            .iter()
            .find(|setting| setting.key == "tenant");
        assert!(
            tenant
                .is_some_and(|tenant| tenant.settings.iter().any(|setting| setting.key == "name"))
        );
    }
}
