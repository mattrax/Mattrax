use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Kind, State, StatusTone, neighbour, opened_in, shown_in};
use mttx_policy::DocumentKind;

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("mattrax-editor-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn switching_files_keeps_drafts_and_only_project_change_requires_saving() {
    let dir = temp_dir("draft-switch");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/folder");
    std::fs::create_dir_all(dir.join("policies")).expect("policies dir");
    std::fs::copy(fixture.join("mattrax.yaml"), dir.join("mattrax.yaml")).expect("write config");
    let apple = dir.join("policies/restrictions.apple.yaml");
    let windows = dir.join("policies/device-lock.windows.yaml");
    std::fs::copy(fixture.join("policies/restrictions.apple.yaml"), &apple)
        .expect("write apple policy");
    std::fs::copy(fixture.join("policies/device-lock.windows.yaml"), &windows)
        .expect("write windows policy");
    let mut state = State::blank();
    state.open_folder(dir.clone());
    state.open_from_sidebar(apple.clone());
    state.set_at("/name", Some(Value::from("Draft name")));
    assert!(state.doc.as_ref().expect("doc").dirty);
    state.open_from_sidebar(windows.clone());
    assert_eq!(
        state.doc.as_ref().and_then(|doc| doc.path.as_deref()),
        Some(windows.as_path())
    );
    assert!(state.drafts.contains_key(&apple));
    assert!(state.has_unsaved());
    state.open_from_sidebar(apple.clone());
    let doc = state.doc.as_ref().expect("doc");
    assert!(doc.dirty);
    assert!(doc.text.contains("Draft name"), "{}", doc.text);
    state.open_folder(dir.clone());
    assert!(matches!(state.status.tone, StatusTone::Error));
    assert_eq!(
        state
            .workspace
            .as_ref()
            .map(|workspace| workspace.config.clone()),
        Some(dir.join("mattrax.yaml"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn component_options_edit_and_remove_update_the_config_file() {
    let dir = temp_dir("component-options");
    let config = dir.join("mattrax.yaml");
    std::fs::create_dir_all(dir.join("policies")).expect("policies dir");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/folder");
    let fixture_config =
        std::fs::read_to_string(fixture.join("mattrax.yaml")).expect("fixture config");
    std::fs::write(&config, fixture_config).expect("write config");
    let policy = dir.join("policies/restrictions.apple.yaml");
    std::fs::copy(fixture.join("policies/restrictions.apple.yaml"), &policy).expect("write policy");
    std::fs::copy(
        fixture.join("policies/device-lock.windows.yaml"),
        dir.join("policies/device-lock.windows.yaml"),
    )
    .expect("write windows policy");
    let mut state = State::blank();
    state.open_folder(dir.clone());
    state.open_from_sidebar(policy.clone());
    assert_eq!(state.workspace.as_ref().map(|w| w.policies.len()), Some(2));
    state.set_component_bool(0, "raw", true, false);
    state.set_component_string(0, "kind", Some("profile"));
    state.set_component_string(0, "conditions/os", Some("macos"));
    state.set_component_string(0, "conditions/os_version", Some("15.0"));
    let text = std::fs::read_to_string(&config).expect("read config");
    assert!(text.contains("raw: true"), "{text}");
    assert!(text.contains("kind: profile"), "{text}");
    assert!(text.contains("os: macos"), "{text}");
    assert!(text.contains("os_version: \"15.0\""), "{text}");
    assert_eq!(
        state
            .workspace
            .as_ref()
            .and_then(|w| w.source_json.pointer("/policies/0/raw"))
            .and_then(Value::as_bool),
        Some(true)
    );
    state.remove_component(0, &policy);
    assert_eq!(state.workspace.as_ref().map(|w| w.policies.len()), Some(1));
    assert!(policy.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn library_entry_toggles_component_in_open_policy() {
    let dir = temp_dir("library-toggle");
    let path = dir.join("test.apple.yaml");
    std::fs::write(&path, "name: Test\npayloads: []\n").expect("write fixture");
    let mut state = State::blank();
    assert!(state.load_file(path.clone(), Kind::Policy(DocumentKind::AppleYaml)));
    let target = "com.apple.applicationaccess";
    assert!(!state.library_present(target));
    state.toggle_library_entry(target, "Restrictions");
    assert!(state.library_present(target));
    assert_eq!(
        state
            .doc
            .as_ref()
            .expect("doc")
            .json
            .get("payloads")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    state.toggle_library_entry(target, "Restrictions");
    assert!(!state.library_present(target));
    assert!(!state.doc.as_ref().expect("doc").dirty);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn adding_then_removing_a_form_value_clears_dirty() {
    let dir = temp_dir("dirty-reset");
    let path = dir.join("test.apple.yaml");
    std::fs::write(
        &path,
        "name: Test
payloads:
  - type: com.apple.applicationaccess
    settings: {}
",
    )
    .expect("write fixture");
    let mut state = State::blank();
    assert!(state.load_file(path.clone(), Kind::Policy(DocumentKind::AppleYaml)));
    assert!(!state.doc.as_ref().expect("doc").dirty);
    state.set_at("/payloads/0/settings/allowAirDrop", Some(Value::Bool(true)));
    assert!(state.doc.as_ref().expect("doc").dirty);
    state.set_at("/payloads/0/settings/allowAirDrop", None);
    assert!(!state.doc.as_ref().expect("doc").dirty);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disk_changes_reload_clean_documents_and_flag_dirty_ones() {
    let dir = temp_dir("disk-change");
    let path = dir.join("test.apple.yaml");
    std::fs::write(
        &path,
        "name: First
payloads: []
",
    )
    .expect("write fixture");
    let mut state = State::blank();
    assert!(state.load_file(path.clone(), Kind::Policy(DocumentKind::AppleYaml)));
    state.disk_changed(
        &path,
        Some(
            b"name: Second
payloads: []
"
            .to_vec(),
        ),
    );
    assert!(!state.outdated);
    assert!(state.doc.as_ref().expect("doc").text.contains("Second"));
    state.set_at("/name", Some(Value::from("Edited")));
    assert!(state.doc.as_ref().expect("doc").dirty);
    state.disk_changed(
        &path,
        Some(
            b"name: Third
payloads: []
"
            .to_vec(),
        ),
    );
    assert!(state.outdated);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_file_references_are_reported_until_the_file_exists() {
    let dir = temp_dir("file-ref");
    let config = dir.join("mattrax.yaml");
    std::fs::write(
        &config,
        "tenant:
  name: Test
  icon:
    $file: ./icon.png
",
    )
    .expect("write config");
    let mut state = State::blank();
    state.open_folder(dir.clone());
    assert!(
        state
            .problems
            .iter()
            .any(|problem| problem.code == "missing-file"),
    );
    std::fs::write(
        dir.join("icon.png"),
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
    )
    .expect("write icon");
    state.recheck();
    assert!(
        !state
            .problems
            .iter()
            .any(|problem| problem.code == "missing-file")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tear_pbt::test]
fn a_path_inside_the_folder_is_shown_relative_to_it(segments: Vec<String>) {
    let rest: PathBuf = segments
        .iter()
        .map(|segment| {
            segment
                .chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
        })
        .filter(|segment| !segment.is_empty())
        .collect();
    if rest.as_os_str().is_empty() {
        return;
    }
    let folder = Path::new("/work/project");
    assert_eq!(
        shown_in(&folder.join(&rest), Some(folder), None),
        rest.display().to_string()
    );
}

#[tear_pbt::test]
fn a_standalone_file_is_opened_under_its_name(name: String) {
    let name: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    if name.is_empty() {
        return;
    }
    assert_eq!(
        opened_in(
            &Path::new("/elsewhere").join(&name),
            Some(Path::new("/work/project"))
        ),
        name
    );
}

#[tear_pbt::test]
fn a_neighbour_is_always_a_file_in_the_folder(len: usize, current: Option<usize>, forward: bool) {
    match neighbour(len, current, forward) {
        None => assert_eq!(len, 0),
        Some(index) => assert!(index < len),
    }
}

#[tear_pbt::test]
fn stepping_forward_then_back_returns_to_the_same_file(len: usize, current: usize) {
    let there = neighbour(len, Some(current), true);
    let back = there.and_then(|index| neighbour(len, Some(index), false));
    assert_eq!(back, (len > 0).then(|| current % len));
}
