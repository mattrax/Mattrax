//! Checking a policy value against the setting it is given for.

use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_definitions::{Availability, Setting, ValueType};
use mttx_source::{Node, NodeKind};
use regex::Regex;
use serde_json::{Number, Value};

use super::{Edit, Fix, Linter, Owner, Settings, closest};

#[derive(Clone, Copy)]
enum Shape<'a> {
    Bool(bool),
    Int(i64),
    Real(f64),
    Text(&'a str),
    Data(&'a str),
    Date(&'a str),
    Seq(&'a [Node]),
    Map(&'a [mttx_source::MapEntry]),
    Other,
}

impl Linter<'_> {
    pub(super) fn value(
        &mut self,
        setting: &Setting,
        node: &Node,
        pointer: &str,
        name: &str,
        inherited: &Availability,
    ) {
        let Some(shape) = shape(node) else {
            return;
        };
        if !type_matches(setting.value_type, shape) {
            let fix = type_fix(setting.value_type, shape).map(|value| Fix {
                title: format!("Use `{value}`"),
                edit: Edit::Replace {
                    pointer: pointer.to_owned(),
                    value,
                },
            });
            self.push(
                "lint-type",
                pointer.to_owned(),
                format!(
                    "`{name}` should have type `{}`",
                    type_label(setting.value_type)
                ),
                fix,
            );
            return;
        }
        if matches!(
            setting.value_type,
            ValueType::Int | ValueType::Real | ValueType::String
        ) && !setting.values.is_empty()
        {
            self.choices(setting, shape, pointer, name);
        }
        match shape {
            Shape::Int(number) => self.number(setting, number as f64, pointer, name),
            Shape::Real(number) => self.number(setting, number, pointer, name),
            Shape::Text(text) => {
                self.length(setting, text.chars().count(), "characters", pointer, name);
                self.pattern(setting, text, pointer, name);
            }
            Shape::Data(text) => {
                self.length(setting, text.chars().count(), "characters", pointer, name);
            }
            Shape::Seq(items) => {
                self.length(setting, items.len(), "items", pointer, name);
                if let Some(item) = &setting.items {
                    for (index, element) in items.iter().enumerate() {
                        self.value(
                            item,
                            element,
                            &format!("{pointer}/{index}"),
                            name,
                            inherited,
                        );
                    }
                }
            }
            Shape::Map(entries) => {
                if !setting.settings.is_empty() {
                    self.settings_map(
                        Settings::Nested(&setting.settings),
                        Some(entries),
                        pointer,
                        Owner::Setting(name),
                        &[],
                        inherited,
                    );
                }
            }
            Shape::Bool(_) | Shape::Date(_) | Shape::Other => {}
        }
    }

    fn number(&mut self, setting: &Setting, number: f64, pointer: &str, name: &str) {
        if let Some(min) = setting.min
            && number < min
        {
            let fix = number_json(min).map(|value| Fix {
                title: format!("Set to `{value}`"),
                edit: Edit::Replace {
                    pointer: pointer.to_owned(),
                    value,
                },
            });
            self.push(
                "lint-range",
                pointer.to_owned(),
                format!("`{name}` must be at least {min}"),
                fix,
            );
        } else if let Some(max) = setting.max
            && number > max
        {
            let fix = number_json(max).map(|value| Fix {
                title: format!("Set to `{value}`"),
                edit: Edit::Replace {
                    pointer: pointer.to_owned(),
                    value,
                },
            });
            self.push(
                "lint-range",
                pointer.to_owned(),
                format!("`{name}` must be at most {max}"),
                fix,
            );
        }
    }

    fn length(&mut self, setting: &Setting, length: usize, unit: &str, pointer: &str, name: &str) {
        let length = u64::try_from(length).unwrap_or(u64::MAX);
        if let Some(min) = setting.min_length
            && length < min
        {
            self.push(
                "lint-length",
                pointer.to_owned(),
                format!("`{name}` must have at least {min} {unit}"),
                None,
            );
        } else if let Some(max) = setting.max_length
            && length > max
        {
            self.push(
                "lint-length",
                pointer.to_owned(),
                format!("`{name}` must have at most {max} {unit}"),
                None,
            );
        }
    }

    fn pattern(&mut self, setting: &Setting, text: &str, pointer: &str, name: &str) {
        let Some(pattern) = setting.pattern.as_deref() else {
            return;
        };
        let catalog = self.catalog;
        let Some(regex) = catalog.pattern(pattern) else {
            return;
        };
        if !regex.is_match(text) {
            self.push(
                "lint-pattern",
                pointer.to_owned(),
                format!("`{name}` must match `{pattern}`"),
                None,
            );
        }
    }

    fn choices(&mut self, setting: &Setting, shape: Shape<'_>, pointer: &str, name: &str) {
        let matched = setting
            .values
            .iter()
            .any(|choice| match (&choice.value, shape) {
                (Value::String(expected), Shape::Text(actual)) => expected.as_str() == actual,
                (Value::Number(expected), Shape::Int(actual)) => {
                    expected.as_f64() == Some(actual as f64)
                }
                (Value::Number(expected), Shape::Real(actual)) => expected.as_f64() == Some(actual),
                _ => false,
            });
        if matched {
            return;
        }
        let listed = setting
            .values
            .iter()
            .map(|choice| choice.value.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let fix = match shape {
            Shape::Text(actual) => closest(
                actual,
                setting
                    .values
                    .iter()
                    .filter_map(|choice| choice.value.as_str()),
            )
            .map(|choice| Fix {
                title: format!("Use `{choice}`"),
                edit: Edit::Replace {
                    pointer: pointer.to_owned(),
                    value: Value::String(choice.to_owned()),
                },
            }),
            _ => None,
        };
        self.push(
            "lint-value",
            pointer.to_owned(),
            format!("`{name}` must be one of {listed}"),
            fix,
        );
    }
}

fn shape(node: &Node) -> Option<Shape<'_>> {
    Some(match &node.kind {
        NodeKind::Null => Shape::Other,
        NodeKind::Bool(value) => Shape::Bool(*value),
        NodeKind::Int(value) => Shape::Int(*value),
        NodeKind::Float(value) => Shape::Real(*value),
        NodeKind::String(value) => Shape::Text(value),
        NodeKind::Seq(items) => Shape::Seq(items),
        NodeKind::Map(entries) => Shape::Map(entries),
        NodeKind::Tagged { tag, value } => {
            let text = value.as_string()?;
            match tag.as_str() {
                "!data" | "!b64" => Shape::Data(text),
                "!date" => Shape::Date(text),
                "!xml" => Shape::Text(text),
                _ => return None,
            }
        }
    })
}

fn type_matches(value_type: ValueType, shape: Shape<'_>) -> bool {
    match (value_type, shape) {
        (ValueType::Any, _)
        | (ValueType::Bool, Shape::Bool(_))
        | (ValueType::Int, Shape::Int(_))
        | (ValueType::Real, Shape::Int(_) | Shape::Real(_))
        | (ValueType::String, Shape::Text(_))
        | (ValueType::Data, Shape::Data(_))
        | (ValueType::Array, Shape::Seq(_))
        | (ValueType::Dict, Shape::Map(_)) => true,
        (ValueType::Data, Shape::Text(text)) => STANDARD.decode(text).is_ok(),
        (ValueType::Date, Shape::Date(text) | Shape::Text(text)) => is_rfc3339(text),
        _ => false,
    }
}

fn type_fix(value_type: ValueType, shape: Shape<'_>) -> Option<Value> {
    match (value_type, shape) {
        (ValueType::Bool, Shape::Text("true")) => Some(Value::Bool(true)),
        (ValueType::Bool, Shape::Text("false")) => Some(Value::Bool(false)),
        (ValueType::Int, Shape::Text(text)) => text.parse::<i64>().ok().map(Value::from),
        (ValueType::Int, Shape::Real(number)) if number.fract() == 0.0 => number_json(number),
        (ValueType::Real, Shape::Text(text)) => text
            .parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number),
        (ValueType::String, Shape::Int(number)) => Some(Value::String(number.to_string())),
        (ValueType::String, Shape::Real(number)) => Some(Value::String(number.to_string())),
        (ValueType::String, Shape::Bool(flag)) => Some(Value::String(flag.to_string())),
        _ => None,
    }
}

fn number_json(number: f64) -> Option<Value> {
    if number.fract() == 0.0 && number.abs() < 9.0e15 {
        Some(Value::from(number as i64))
    } else {
        Number::from_f64(number).map(Value::Number)
    }
}

static RFC3339: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(\.\d+)?([Zz]|[+-]\d{2}:\d{2})$")
        .expect("the RFC 3339 pattern is valid")
});

fn is_rfc3339(text: &str) -> bool {
    RFC3339.is_match(text)
}

fn type_label(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Bool => "bool",
        ValueType::Int => "int",
        ValueType::Real => "real",
        ValueType::String => "string",
        ValueType::Data => "data",
        ValueType::Date => "date",
        ValueType::Array => "array",
        ValueType::Dict => "dict",
        ValueType::Any => "any",
    }
}
