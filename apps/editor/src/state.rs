//! The editor's state and the actions that change it. Every change to a
//! document goes through `apply`, which re-parses, re-lints and refreshes the
//! form, the problems and the source view.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mttx_config::{DiskFiles, PolicyEntry, Resolved, discover, resolve};
use mttx_definitions::{Scope, Setting, Source};
use mttx_policy::{Catalog, DocumentKind, Edit, Target};
use mttx_source::Diagnostic;
use rune::{AppHandle, FileDialogOptions, FileDialogResult, TextEdit, Tx};
use rune_kit::shell::PaneState;
use serde_json::{Map, Value};

use crate::definitions::{self, Origin, Overlay, Preload};
use crate::document::{self, Doc, Kind, Problem};
use crate::edits;
use crate::form::{self, Section};
use crate::target::TargetForm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Form,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    Target,
    Signature,
    New,
    AppMenu,
}

#[derive(Clone, Copy)]
pub enum Template {
    AppleYaml,
    Windows,
    Android,
}

pub enum Defs {
    Idle,
    Loading,
    Ready(usize),
    Failed(String),
}

/// A folder opened with `mattrax.yaml`: its configuration, resolved from the
/// text in the editor, and the policies it lists.
pub struct Workspace {
    pub config: PathBuf,
    pub resolved: Option<Resolved>,
    pub diagnostics: Vec<Diagnostic>,
    /// Each policy the configuration lists, with the target its entry gives it.
    pub policies: Vec<(PathBuf, Target)>,
    specs: String,
}

impl Workspace {
    fn load(config: PathBuf, text: Option<Vec<u8>>) -> Self {
        let overlay = Overlay::new(&config, text);
        match resolve(&config, &overlay) {
            Ok(resolved) => {
                let policies = resolved
                    .policy_paths
                    .iter()
                    .cloned()
                    .zip(resolved.config.policies.iter().map(entry_target))
                    .collect();
                let specs = format!("{:?}", resolved.definition_specs);
                let diagnostics = resolved.warnings.clone();
                Self {
                    config,
                    resolved: Some(resolved),
                    diagnostics,
                    policies,
                    specs,
                }
            }
            Err(diagnostics) => Self {
                config,
                resolved: None,
                diagnostics: diagnostics.diagnostics().to_vec(),
                policies: Vec::new(),
                specs: String::new(),
            },
        }
    }
}

/// The devices a policy in `mattrax.yaml` is meant for, from its entry.
fn entry_target(entry: &PolicyEntry) -> Target {
    match entry {
        PolicyEntry::Apple(policy) => Target::for_apple(policy.conditions.as_ref(), Scope::Device),
        PolicyEntry::Windows(_) => Target::for_windows(Scope::Device),
        PolicyEntry::Android(_) => Target::for_android(),
    }
}

/// How long the window waits, when it opens, for definitions preloaded from the command line.
const PRELOAD_WAIT: Duration = Duration::from_millis(250);

struct PendingDefinitions {
    generation: u64,
    origin: Origin,
    receiver: Receiver<Result<Vec<Source>, String>>,
}

pub struct State {
    pub handle: Option<AppHandle<State>>,
    pub preload: Option<Preload>,
    pending: Option<PendingDefinitions>,
    pub sidebar: PaneState,
    pub inspector: PaneState,
    pub view: View,
    pub workspace: Option<Workspace>,
    pub doc: Option<Doc>,
    pub target: TargetForm,
    pub catalog: Catalog,
    pub defs: Defs,
    pub generation: u64,
    pub definitions_root: Option<PathBuf>,
    pub library_query: TextEdit,
    pub buffers: BTreeMap<String, TextEdit>,
    pub editing: Option<String>,
    pub source: TextEdit,
    pub focus: Option<String>,
    pub open_select: Option<String>,
    pub extra: Vec<String>,
    pub open_popup: Option<Popup>,
    pub collapsed: BTreeSet<String>,
    pub show_all: BTreeSet<String>,
    pub problems_open: bool,
    pub problems_height: f32,
    pub line: Option<usize>,
    pub status: String,
    pub form: Vec<Section>,
    pub problems: Vec<Problem>,
    counter: u64,
}

impl State {
    /// The state the app is built with; `start` replaces it before the window opens.
    pub fn blank() -> Self {
        Self {
            handle: None,
            preload: None,
            pending: None,
            sidebar: PaneState::new(248.0).range(200.0, 380.0),
            inspector: PaneState::new(320.0).range(260.0, 520.0).collapsed(),
            view: View::Form,
            workspace: None,
            doc: None,
            target: TargetForm::default(),
            catalog: Catalog::default(),
            defs: Defs::Idle,
            generation: 0,
            definitions_root: None,
            library_query: TextEdit::new(""),
            buffers: BTreeMap::new(),
            editing: None,
            source: TextEdit::new(""),
            focus: None,
            open_select: None,
            extra: Vec::new(),
            open_popup: None,
            collapsed: BTreeSet::from([crate::inspector::SECTION_KEY.to_owned()]),
            show_all: BTreeSet::new(),
            problems_open: false,
            problems_height: 200.0,
            line: None,
            status: String::new(),
            form: Vec::new(),
            problems: Vec::new(),
            counter: 0,
        }
    }

    pub fn start(
        handle: AppHandle<State>,
        initial: Option<PathBuf>,
        preload: Option<Preload>,
    ) -> Self {
        let mut state = Self::blank();
        state.handle = Some(handle);
        state.preload = preload;
        match initial {
            Some(path) if path.is_dir() => state.open_folder(path),
            Some(path) => state.open_standalone(path, false),
            None => state.set_standalone(),
        }
        state.settle_definitions();
        state
    }

    /// Waits briefly for preloaded definitions, so the first frame already has them. Past the
    /// deadline the wait moves to a background thread, which reports back like any other load.
    fn settle_definitions(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Some(handle) = self.handle.clone() else {
            return;
        };
        match pending.receiver.recv_timeout(PRELOAD_WAIT) {
            Ok(result) => self.finish_definitions(pending.generation, result),
            Err(RecvTimeoutError::Timeout) => definitions::spawn(
                handle,
                pending.generation,
                pending.origin,
                Some(pending.receiver),
            ),
            Err(RecvTimeoutError::Disconnected) => {
                definitions::spawn(handle, pending.generation, pending.origin, None);
            }
        }
    }

    pub fn document_kind(&self) -> Option<Kind> {
        self.doc.as_ref().map(|doc| doc.kind)
    }

    pub fn value(&self, pointer: &str) -> Option<&Value> {
        self.doc.as_ref().and_then(|doc| doc.json.pointer(pointer))
    }

    pub fn finish_definitions(&mut self, generation: u64, result: Result<Vec<Source>, String>) {
        if generation != self.generation {
            return;
        }
        match result {
            Ok(sources) => {
                self.catalog = Catalog::new(sources);
                self.defs = Defs::Ready(self.catalog.definitions().len());
            }
            Err(error) => {
                self.catalog = Catalog::default();
                self.defs = Defs::Failed(error);
            }
        }
        self.recheck();
    }

    fn set_standalone(&mut self) {
        if self.definitions_root.is_some() || matches!(self.defs, Defs::Idle) {
            self.load_definitions(None);
        }
    }

    fn load_definitions(&mut self, root: Option<PathBuf>) {
        self.generation += 1;
        self.definitions_root = root.clone();
        let standalone = root.is_none();
        let origin = match root {
            None => Origin::Standalone,
            Some(_) => match self
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.resolved.clone())
            {
                Some(resolved) => Origin::Folder(Box::new(resolved)),
                None => {
                    self.catalog = Catalog::default();
                    self.defs = Defs::Failed(
                        "mattrax.yaml has errors, so its definitions were not loaded".to_owned(),
                    );
                    return;
                }
            },
        };
        self.defs = Defs::Loading;
        match self.preload.take().filter(|preload| preload.standalone == standalone) {
            Some(preload) => {
                self.pending = Some(PendingDefinitions {
                    generation: self.generation,
                    origin,
                    receiver: preload.receiver,
                });
            }
            None => {
                if let Some(handle) = self.handle.clone() {
                    definitions::spawn(handle, self.generation, origin, None);
                }
            }
        }
    }

    fn may_replace(&mut self) -> bool {
        if self.doc.as_ref().is_some_and(|doc| doc.dirty) {
            self.status = "Save (⌘S) the open file before opening another".to_owned();
            return false;
        }
        true
    }

    pub fn ask_open(&mut self, tx: &mut Tx, declaration: bool) {
        tx.open_file(
            open_options(),
            move |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => s.open_standalone(path, declaration),
                Ok(None) => {}
                Err(error) => s.status = format!("Could not open a file: {error:?}"),
            },
        );
    }

    pub fn ask_open_folder(&mut self, tx: &mut Tx) {
        tx.open_folder(
            FileDialogOptions::new(),
            |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => s.open_folder(path),
                Ok(None) => {}
                Err(error) => s.status = format!("Could not open a folder: {error:?}"),
            },
        );
    }

    pub fn open_standalone(&mut self, path: PathBuf, declaration: bool) {
        if !self.may_replace() {
            return;
        }
        let kind = if declaration {
            Some(Kind::Policy(DocumentKind::AppleDeclaration))
        } else {
            Kind::from_path(&path)
        };
        match kind {
            Some(Kind::Config) => {
                if let Some(dir) = path.parent().map(Path::to_path_buf) {
                    self.open_folder(dir);
                }
            }
            Some(kind) => {
                self.workspace = None;
                self.set_standalone();
                self.load_file(path, kind);
            }
            None => self.status = format!("{} is not a policy file", path.display()),
        }
    }

    pub fn open_folder(&mut self, dir: PathBuf) {
        if !self.may_replace() {
            return;
        }
        let Some(config) = discover(&DiskFiles, &dir) else {
            self.status = format!("No mattrax.yaml in {}", dir.display());
            return;
        };
        self.workspace = Some(Workspace::load(config.clone(), None));
        let root = config.parent().map(Path::to_path_buf);
        self.load_definitions(root);
        self.load_file(config, Kind::Config);
    }

    pub fn open_from_sidebar(&mut self, path: PathBuf) {
        if !self.may_replace() {
            return;
        }
        match Kind::from_path(&path) {
            Some(kind) => self.load_file(path, kind),
            None => self.status = format!("{} is not a policy file", path.display()),
        }
    }

    fn load_file(&mut self, path: PathBuf, kind: Kind) {
        match std::fs::read(&path) {
            Ok(bytes) => {
                let doc = Doc::open(path.clone(), kind, bytes);
                self.source = TextEdit::new(doc.text.clone());
                self.status = format!("Opened {}", path.display());
                self.target = self.entry_target_form(&path);
                self.doc = Some(doc);
                self.reset_document();
                self.recheck();
            }
            Err(error) => self.status = format!("Could not read {}: {error}", path.display()),
        }
    }

    /// The target picker's fields for the policy's entry in `mattrax.yaml`, or the defaults.
    fn entry_target_form(&self, path: &Path) -> TargetForm {
        self.workspace
            .as_ref()
            .and_then(|workspace| workspace.policies.iter().find(|(policy, _)| policy == path))
            .map(|(_, target)| TargetForm::from_target(target))
            .unwrap_or_default()
    }

    pub fn new_document(&mut self, template: Template) {
        if !self.may_replace() {
            return;
        }
        let (kind, text) = match template {
            Template::AppleYaml => (DocumentKind::AppleYaml, "name: New profile\npayloads: []\n"),
            Template::Windows => (DocumentKind::WindowsPolicy, "scope: device\nsettings: {}\n"),
            Template::Android => (DocumentKind::AndroidPolicy, "{}\n"),
        };
        self.source = TextEdit::new(text);
        self.doc = Some(Doc::unsaved(Kind::Policy(kind), text.to_owned()));
        self.reset_document();
        self.status = "New document; saving asks where to put it".to_owned();
        if matches!(self.defs, Defs::Idle) {
            self.load_definitions(self.definitions_root.clone());
        }
        self.recheck();
    }

    fn reset_document(&mut self) {
        self.buffers.clear();
        self.editing = None;
        self.focus = None;
        self.open_select = None;
        self.extra.clear();
        self.line = None;
        self.open_popup = None;
        self.show_all.clear();
    }

    pub fn save(&mut self, tx: &mut Tx) {
        let Some(path) = self.doc.as_ref().map(|doc| doc.path.clone()) else {
            return;
        };
        match path {
            Some(path) => self.write(path),
            None => tx.save_file(
                FileDialogOptions::new()
                    .filter("Policy", &["yaml", "yml", "json", "mobileconfig", "plist"]),
                |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                    Ok(Some(path)) => s.write(path),
                    Ok(None) => {}
                    Err(error) => s.status = format!("Could not save: {error:?}"),
                },
            ),
        }
    }

    fn write(&mut self, path: PathBuf) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let bytes = doc.text.clone().into_bytes();
        match std::fs::write(&path, &bytes) {
            Ok(()) => {
                doc.path = Some(path.clone());
                doc.pristine = Some(bytes);
                doc.dirty = false;
                doc.signed = false;
                self.status = format!("Saved {}", path.display());
                self.recheck();
            }
            Err(error) => self.status = format!("Could not save {}: {error}", path.display()),
        }
    }

    pub fn set_source_text(&mut self) {
        let text = self.source.text.clone();
        if let Some(doc) = self.doc.as_mut()
            && doc.text != text
        {
            doc.edit(text);
        }
        self.recheck();
    }

    pub fn set_target(&mut self, field: &str, value: &str) {
        self.target.set(field, value);
        self.open_select = None;
        self.recheck();
    }

    pub fn toggle_select(&mut self, pointer: &str) {
        self.open_select = if self.open_select.as_deref() == Some(pointer) {
            None
        } else {
            Some(pointer.to_owned())
        };
    }

    pub fn focus_pointer(&mut self, pointer: &str) {
        self.focus = Some(pointer.to_owned());
    }

    pub fn inspect(&mut self, pointer: &str) {
        self.focus = Some(pointer.to_owned());
        self.inspector.set_open(true);
    }

    pub fn toggle_popup(&mut self, popup: Popup) {
        self.open_popup = if self.open_popup == Some(popup) {
            None
        } else {
            Some(popup)
        };
    }

    pub fn close_popup(&mut self) {
        self.open_popup = None;
    }

    pub fn toggle_collapsed(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_owned());
        }
    }

    pub fn toggle_show_all(&mut self, key: &str) {
        if !self.show_all.remove(key) {
            self.show_all.insert(key.to_owned());
        }
    }

    pub fn toggle_problems(&mut self) {
        self.problems_open = !self.problems_open;
    }

    pub fn resize_problems(&mut self, height: f32) {
        self.problems_height = height.clamp(96.0, 560.0);
    }

    /// Shows the problem's line and focuses its setting, opening its file first when
    /// it is another file in the folder.
    pub fn focus_problem(&mut self, index: usize) {
        let Some(problem) = self.problems.get(index).cloned() else {
            return;
        };
        self.goto(problem.file, problem.line, problem.pointer);
    }

    pub fn apply_fix(&mut self, index: usize) {
        let Some(problem) = self.problems.get(index).cloned() else {
            return;
        };
        let Some(fix) = problem.fix else {
            return;
        };
        if self.goto(problem.file, problem.line, None) {
            self.apply(fix.edit);
        }
    }

    /// Opens `file` unless it is open already, then shows `line` and focuses `pointer`.
    /// Returns false when the file could not be opened.
    fn goto(&mut self, file: Option<PathBuf>, line: usize, pointer: Option<String>) -> bool {
        if let Some(file) =
            file.filter(|file| self.doc.as_ref().and_then(|doc| doc.path.as_ref()) != Some(file))
        {
            if !self.may_replace() {
                return false;
            }
            match Kind::from_path(&file) {
                Some(kind) => self.load_file(file.clone(), kind),
                None => {
                    self.status = format!("{} is not a policy file", file.display());
                    return false;
                }
            }
            if self.doc.as_ref().and_then(|doc| doc.path.as_ref()) != Some(&file) {
                return false;
            }
        }
        self.line = Some(line);
        if let Some(pointer) = pointer {
            self.focus = Some(pointer);
        }
        true
    }

    fn apply(&mut self, edit: Edit) {
        let Some((kind, text)) = self
            .doc
            .as_ref()
            .map(|doc| (doc.kind.edit_kind(), doc.text.clone()))
        else {
            return;
        };
        match mttx_policy::apply_edit(kind, &text, &edit) {
            Ok(text) => {
                if let Some(doc) = self.doc.as_mut() {
                    doc.edit(text.clone());
                }
                self.source = TextEdit::new(text);
                self.recheck();
            }
            Err(error) => self.status = error,
        }
    }

    pub fn set_at(&mut self, pointer: &str, value: Option<Value>) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let exists = doc.json.pointer(pointer).is_some();
        let edit = match value {
            None if exists => Edit::Remove {
                pointer: pointer.to_owned(),
            },
            None => return,
            Some(value) if exists => Edit::Replace {
                pointer: pointer.to_owned(),
                value,
            },
            Some(value) => edits::insert_path(&doc.json, pointer, value),
        };
        self.apply(edit);
    }

    pub fn toggle_bool(&mut self, pointer: &str) {
        let current = self
            .value(pointer)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.set_at(pointer, Some(Value::Bool(!current)));
    }

    pub fn choose(&mut self, pointer: &str, labels: &[String], values: &[Value], picked: &str) {
        self.open_select = None;
        if let Some(index) = labels.iter().position(|label| label == picked) {
            self.set_at(pointer, Some(values[index].clone()));
        }
    }

    pub fn commit_text(&mut self, pointer: &str, setting: &Setting) {
        let text = self
            .buffers
            .get(pointer)
            .map(|edit| edit.text.clone())
            .unwrap_or_default();
        if let Ok(value) = form::parse_text(setting, &text) {
            self.set_at(pointer, value);
        }
    }

    pub fn clear_value(&mut self, pointer: &str) {
        self.editing = None;
        self.buffers.remove(pointer);
        self.set_at(pointer, None);
    }

    pub fn push_item(&mut self, pointer: &str, value: Value) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let edit = match doc.json.pointer(pointer) {
            Some(Value::Array(_)) => edits::push(&doc.json, pointer, value),
            Some(_) => Edit::Replace {
                pointer: pointer.to_owned(),
                value: Value::Array(vec![value]),
            },
            None => edits::insert_path(&doc.json, pointer, Value::Array(vec![value])),
        };
        self.apply(edit);
    }

    pub fn remove_at(&mut self, pointer: &str) {
        if self
            .focus
            .as_deref()
            .is_some_and(|focus| focus.starts_with(pointer))
        {
            self.focus = None;
        }
        self.set_at(pointer, None);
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

    /// Recomputes the problems, the form and the source-independent buffers for
    /// the open document and every policy in the folder. Called after every change.
    pub fn recheck(&mut self) {
        let kind = self.document_kind();
        let mut problems = match kind {
            None => Vec::new(),
            Some(Kind::Config) => {
                self.recheck_config();
                self.config_problems()
            }
            Some(Kind::Policy(document)) => {
                let target = self.target.target(document);
                match self.doc.as_mut() {
                    Some(doc) => doc.check(&self.catalog, &target),
                    None => Vec::new(),
                }
            }
        };
        problems.extend(self.folder_problems());
        self.form = match (kind, self.doc.as_ref()) {
            (Some(Kind::Policy(document)), Some(doc)) => {
                form::build(document, &doc.json, &self.catalog, &self.extra)
            }
            (Some(Kind::Config), Some(doc)) => form::config(&doc.json),
            _ => Vec::new(),
        };
        self.problems = problems;
        self.sync_buffers();
    }

    fn recheck_config(&mut self) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        doc.check_config();
        let text = doc.text.clone().into_bytes();
        let previous = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.specs.clone());
        let workspace = Workspace::load(path.clone(), Some(text));
        let changed = previous.as_deref() != Some(workspace.specs.as_str());
        self.workspace = Some(workspace);
        if changed {
            self.load_definitions(path.parent().map(Path::to_path_buf));
        }
    }

    fn config_problems(&self) -> Vec<Problem> {
        let (Some(workspace), Some(doc)) = (self.workspace.as_ref(), self.doc.as_ref()) else {
            return Vec::new();
        };
        workspace
            .diagnostics
            .iter()
            .map(|diagnostic| {
                let mut problem = Problem::from_diagnostic(diagnostic);
                if *diagnostic.primary.file == *workspace.config {
                    problem.pointer = doc
                        .node
                        .as_ref()
                        .and_then(|node| document::key_at_line(node, problem.line));
                }
                problem
            })
            .collect()
    }

    /// The problems of every policy the folder lists, except the open one, which is
    /// checked with the target picker.
    fn folder_problems(&self) -> Vec<Problem> {
        let Some(workspace) = self.workspace.as_ref() else {
            return Vec::new();
        };
        let open = self.doc.as_ref().and_then(|doc| doc.path.as_deref());
        let mut problems = Vec::new();
        for (path, target) in &workspace.policies {
            if open == Some(path.as_path()) {
                continue;
            }
            let Some(Kind::Policy(kind)) = Kind::from_path(path) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            problems.extend(
                document::check_bytes(kind, path, &bytes, target, &self.catalog)
                    .problems
                    .into_iter()
                    .map(|problem| problem.in_file(Some(path.clone()))),
            );
        }
        problems
    }

    /// Keeps each scalar's text field showing the document's value, except the
    /// field being typed in.
    fn sync_buffers(&mut self) {
        let mut scalars = Vec::new();
        if let Some(doc) = self.doc.as_ref() {
            collect_scalars(&doc.json, "", &mut scalars);
        }
        let present: BTreeSet<String> =
            scalars.iter().map(|(pointer, _)| pointer.clone()).collect();
        let editing = self.editing.clone();
        for (pointer, value) in &scalars {
            if editing.as_deref() == Some(pointer.as_str()) {
                continue;
            }
            let edit = self
                .buffers
                .entry(pointer.clone())
                .or_insert_with(|| TextEdit::new(""));
            if !same_text(&edit.text, value) {
                *edit = TextEdit::new(form::display_value(value));
            }
        }
        for (pointer, edit) in self.buffers.iter_mut() {
            if editing.as_deref() != Some(pointer.as_str())
                && !present.contains(pointer)
                && !edit.text.is_empty()
            {
                *edit = TextEdit::new("");
            }
        }
    }
}

fn open_options() -> FileDialogOptions {
    FileDialogOptions::new().filter(
        "Policies",
        &[
            "mobileconfig",
            "plist",
            "yaml",
            "yml",
            "json",
            "mattrax.yaml",
        ],
    )
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

fn collect_scalars(value: &Value, pointer: &str, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Null => {}
        Value::Object(map) => {
            for (key, child) in map {
                collect_scalars(child, &edits::child(pointer, key), out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                collect_scalars(child, &edits::child(pointer, &index.to_string()), out);
            }
        }
        scalar => out.push((pointer.to_owned(), scalar.clone())),
    }
}

fn same_text(text: &str, value: &Value) -> bool {
    match value {
        Value::Number(number) => text.trim().parse::<f64>().ok() == number.as_f64(),
        other => text == form::display_value(other),
    }
}
