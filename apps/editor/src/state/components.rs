use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use mttx_definitions::DefinitionKind;
use mttx_policy::{DocumentKind, Edit};
use rune::TextEdit;
use serde_json::{Map, Value};

use super::{State, Workspace, object, save_key};
use crate::document::Kind;
use crate::edits;
use crate::target::{VersionMode, VersionRangeForm};

impl State {
    pub fn toggle_library(&mut self) {
        self.library_open = !self.library_open;
    }

    pub fn toggle_component_options(&mut self, index: usize) {
        if self.expanded_component == Some(index) {
            self.expanded_component = None;
        } else {
            self.expanded_component = Some(index);
        }
    }

    fn ensure_component_object(&mut self, index: usize) {
        let pointer = format!("/policies/{index}");
        let config_open = self.doc.as_ref().and_then(|doc| doc.path.as_deref())
            == self
                .workspace
                .as_ref()
                .map(|workspace| workspace.config.as_path());
        let path = if config_open {
            self.doc
                .as_ref()
                .and_then(|doc| doc.json.pointer(&pointer))
                .and_then(|entry| entry.as_str().map(str::to_owned))
        } else {
            self.workspace
                .as_ref()
                .and_then(|workspace| workspace.source_json.pointer(&pointer))
                .and_then(|entry| entry.as_str().map(str::to_owned))
        };
        if let Some(path) = path {
            self.edit_config_value(&pointer, Some(serde_json::json!({ "path": path })));
        }
    }

    fn edit_config_value(&mut self, pointer: &str, value: Option<Value>) -> bool {
        let Some(config) = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.config.clone())
        else {
            return false;
        };
        let config_open =
            self.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(config.as_path());
        if config_open {
            let exists = self
                .doc
                .as_ref()
                .is_some_and(|doc| doc.json.pointer(pointer).is_some());
            match value {
                None if exists => self.set_at(pointer, None),
                None => {}
                Some(value) => self.set_at(pointer, Some(value)),
            }
            return true;
        }
        let Some(source) = self
            .workspace
            .as_ref()
            .map(|workspace| &workspace.source_json)
        else {
            return false;
        };
        let exists = source.pointer(pointer).is_some();
        let edit = match value {
            None if exists => Edit::Remove {
                pointer: pointer.to_owned(),
            },
            None => return true,
            Some(value) if exists => Edit::Replace {
                pointer: pointer.to_owned(),
                value,
            },
            Some(value) => edits::insert_path(source, pointer, value),
        };
        let Ok(text) = std::fs::read_to_string(&config) else {
            self.fail(format!("Could not read {}", self.shown(&config)));
            return false;
        };
        match mttx_policy::apply_edit(DocumentKind::AndroidPolicy, &text, &edit) {
            Ok(text) => match std::fs::write(&config, text) {
                Ok(()) => {
                    self.workspace = Some(Workspace::load(config, None));
                    self.recheck();
                    true
                }
                Err(error) => {
                    self.fail(format!("Could not update {}: {error}", self.shown(&config)));
                    false
                }
            },
            Err(error) => {
                self.fail(format!("Could not update {}: {error}", self.shown(&config)));
                false
            }
        }
    }

    pub fn set_component_bool(&mut self, index: usize, key: &str, value: bool, default: bool) {
        self.ensure_component_object(index);
        let pointer = format!("/policies/{index}/{key}");
        let stored = (value != default).then_some(Value::Bool(value));
        self.edit_config_value(&pointer, stored);
    }

    pub fn set_component_string(&mut self, index: usize, path: &str, value: Option<&str>) {
        self.ensure_component_object(index);
        let pointer = format!("/policies/{index}/{path}");
        let stored = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| Value::String(value.to_owned()));
        if self.edit_config_value(&pointer, stored) && path.starts_with("conditions/") {
            let conditions = format!("/policies/{index}/conditions");
            let empty = self
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.source_json.pointer(&conditions))
                .and_then(Value::as_object)
                .is_some_and(serde_json::Map::is_empty);
            if empty {
                self.edit_config_value(&conditions, None);
            }
        }
    }

    pub fn component_version(&self, index: usize) -> Option<&VersionRangeForm> {
        self.component_versions.get(&index)
    }

    fn ensure_component_version(&mut self, index: usize) -> &mut VersionRangeForm {
        self.component_versions.entry(index).or_default()
    }

    pub fn set_component_version_mode(&mut self, index: usize, mode: VersionMode) {
        self.ensure_component_version(index).set_mode(mode);
        self.apply_component_version(index);
    }

    pub fn component_version_min_mut(&mut self, index: usize) -> &mut TextEdit {
        &mut self.ensure_component_version(index).min
    }

    pub fn component_version_max_mut(&mut self, index: usize) -> &mut TextEdit {
        &mut self.ensure_component_version(index).max
    }

    pub fn component_version_raw_mut(&mut self, index: usize) -> &mut TextEdit {
        &mut self.ensure_component_version(index).raw
    }

    pub fn apply_component_version(&mut self, index: usize) {
        let Some(result) = self
            .component_versions
            .get(&index)
            .map(VersionRangeForm::constraint)
        else {
            return;
        };
        match result {
            Ok(None) => self.set_component_string(index, "conditions/os_version", None),
            Ok(Some(constraint)) => {
                self.set_component_string(index, "conditions/os_version", Some(&constraint))
            }
            Err(_) => {}
        }
    }

    pub(super) fn sync_component_versions(&mut self) {
        let entries: Vec<String> = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.source_json.get("policies"))
            .and_then(Value::as_array)
            .map(|policies| {
                policies
                    .iter()
                    .map(|entry| {
                        entry
                            .pointer("/conditions/os_version")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.component_versions
            .retain(|index, _| *index < entries.len());
        for (index, text) in entries.into_iter().enumerate() {
            match self.component_versions.get(&index) {
                None => {
                    self.component_versions
                        .insert(index, VersionRangeForm::from_constraint(&text));
                }
                Some(form) => {
                    if let Ok(Some(constraint)) = form.constraint()
                        && constraint != text
                    {
                        self.component_versions
                            .insert(index, VersionRangeForm::from_constraint(&text));
                    }
                }
            }
        }
    }

    pub fn remove_component(&mut self, index: usize, path: &Path) {
        let open = self.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(path);
        if open && self.doc.as_ref().is_some_and(|doc| doc.dirty) {
            self.fail(format!(
                "Save ({}) {} before removing it from the project",
                save_key(),
                self.shown(path)
            ));
            return;
        }
        if !self.edit_config_value(&format!("/policies/{index}"), None) {
            return;
        }
        self.expanded_component = None;
        if open {
            let Some(config) = self
                .workspace
                .as_ref()
                .map(|workspace| workspace.config.clone())
            else {
                return;
            };
            self.load_file(config, Kind::Config);
        } else {
            self.inform(format!("Removed {} from the project", self.shown(path)));
        }
    }

    pub fn library_present(&self, target: &str) -> bool {
        let Some(Kind::Policy(kind)) = self.document_kind() else {
            return false;
        };
        match kind {
            DocumentKind::AppleYaml => self
                .doc
                .as_ref()
                .and_then(|doc| doc.json.get("payloads"))
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item.get("type").and_then(Value::as_str) == Some(target))
                }),
            DocumentKind::AppleProfile => self
                .doc
                .as_ref()
                .and_then(|doc| doc.json.get("PayloadContent"))
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item.get("PayloadType").and_then(Value::as_str) == Some(target))
                }),
            DocumentKind::AppleDeclaration => {
                self.value("/Type").and_then(Value::as_str) == Some(target)
            }
            DocumentKind::WindowsPolicy => {
                if self.extra.iter().any(|added| added == target) {
                    return true;
                }
                self.doc
                    .as_ref()
                    .and_then(|doc| doc.json.pointer("/settings"))
                    .and_then(Value::as_object)
                    .is_some_and(|settings| {
                        settings.keys().any(|key| {
                            key == target
                                || key
                                    .strip_prefix(target)
                                    .is_some_and(|rest| rest.starts_with('/'))
                        })
                    })
            }
            DocumentKind::AndroidPolicy => {
                if self.extra.iter().any(|added| added == target) {
                    return true;
                }
                let definition = self
                    .catalog
                    .definition(DefinitionKind::AndroidSetting, target)
                    .or_else(|| {
                        self.catalog
                            .definition(DefinitionKind::AndroidAppConfig, target)
                    });
                definition.is_some_and(|definition| {
                    definition.settings.iter().any(|setting| {
                        self.doc.as_ref().is_some_and(|doc| {
                            doc.json.pointer(&edits::child("", &setting.key)).is_some()
                        })
                    })
                })
            }
        }
    }

    pub fn toggle_library_entry(&mut self, target: &str, title: &str) {
        if self.library_present(target) {
            self.remove_library_entry(target);
        } else {
            self.pick_library(target, title);
        }
    }

    fn remove_library_entry(&mut self, target: &str) {
        let Some(Kind::Policy(kind)) = self.document_kind() else {
            return;
        };
        match kind {
            DocumentKind::AppleYaml => {
                self.remove_array_items("payloads", "type", target);
            }
            DocumentKind::AppleProfile => {
                self.remove_array_items("PayloadContent", "PayloadType", target);
            }
            DocumentKind::AppleDeclaration => {
                if self.value("/Type").and_then(Value::as_str) == Some(target) {
                    self.remove_at("/Type");
                }
            }
            DocumentKind::WindowsPolicy => {
                let keys: Vec<String> = self
                    .doc
                    .as_ref()
                    .and_then(|doc| doc.json.pointer("/settings"))
                    .and_then(Value::as_object)
                    .map(|settings| {
                        settings
                            .keys()
                            .filter(|key| {
                                key.as_str() == target
                                    || key
                                        .strip_prefix(target)
                                        .is_some_and(|rest| rest.starts_with('/'))
                            })
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                for key in keys {
                    self.remove_at(&edits::child("/settings", &key));
                }
            }
            DocumentKind::AndroidPolicy => {
                let keys: Vec<String> = self
                    .catalog
                    .definition(DefinitionKind::AndroidSetting, target)
                    .or_else(|| {
                        self.catalog
                            .definition(DefinitionKind::AndroidAppConfig, target)
                    })
                    .map(|definition| {
                        definition
                            .settings
                            .iter()
                            .filter(|setting| {
                                self.doc.as_ref().is_some_and(|doc| {
                                    doc.json.pointer(&edits::child("", &setting.key)).is_some()
                                })
                            })
                            .map(|setting| setting.key.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                for key in keys {
                    self.remove_at(&edits::child("", &key));
                }
            }
        }
        let before = self.extra.len();
        self.extra.retain(|added| added != target);
        if self.extra.len() != before {
            self.recheck();
        }
    }

    fn remove_array_items(&mut self, array: &str, field: &str, target: &str) {
        let indices: Vec<usize> = self
            .doc
            .as_ref()
            .and_then(|doc| doc.json.get(array))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| {
                        (item.get(field).and_then(Value::as_str) == Some(target)).then_some(index)
                    })
                    .collect()
            })
            .unwrap_or_default();
        for index in indices.into_iter().rev() {
            self.remove_at(&format!("/{array}/{index}"));
        }
    }

    pub fn pick_library(&mut self, target: &str, title: &str) {
        match self.document_kind() {
            Some(Kind::Policy(DocumentKind::AppleYaml | DocumentKind::AppleProfile)) => {
                self.add_payload(target, title);
            }
            Some(Kind::Policy(DocumentKind::AppleDeclaration)) => {
                self.set_at("/Type", Some(Value::String(target.to_owned())));
            }
            Some(Kind::Policy(DocumentKind::WindowsPolicy | DocumentKind::AndroidPolicy)) => {
                if !self.extra.iter().any(|shown| shown == target) {
                    self.extra.push(target.to_owned());
                }
                self.recheck();
            }
            Some(Kind::Config) | None => {}
        }
    }

    fn add_payload(&mut self, target: &str, title: &str) {
        let uuid = self.next_uuid();
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let edit = match doc.kind {
            Kind::Policy(DocumentKind::AppleYaml) => edits::push(
                &doc.json,
                "/payloads",
                object(vec![
                    ("type", Value::from(target)),
                    ("name", Value::from(title)),
                    ("settings", Value::Object(Map::new())),
                ]),
            ),
            Kind::Policy(DocumentKind::AppleProfile) => {
                let identifier = doc
                    .json
                    .get("PayloadIdentifier")
                    .and_then(Value::as_str)
                    .unwrap_or("mattrax.editor");
                let count = doc
                    .json
                    .get("PayloadContent")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                edits::push(
                    &doc.json,
                    "/PayloadContent",
                    object(vec![
                        ("PayloadType", Value::from(target)),
                        ("PayloadVersion", Value::from(1)),
                        (
                            "PayloadIdentifier",
                            Value::from(format!("{identifier}.{count}")),
                        ),
                        ("PayloadUUID", Value::from(uuid)),
                        ("PayloadDisplayName", Value::from(title)),
                    ]),
                )
            }
            _ => return,
        };
        self.apply(edit);
    }

    fn next_uuid(&mut self) -> String {
        self.counter += 1;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos() as u64);
        let mut seed = nanos ^ self.counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut bytes = [0u8; 16];
        for chunk in bytes.chunks_mut(8) {
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut mixed = seed;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            mixed ^= mixed >> 31;
            chunk.copy_from_slice(&mixed.to_le_bytes());
        }
        let hex: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }
}
