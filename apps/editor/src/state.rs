//! The editor's state and the actions that change it. Every change to a
//! document goes through `apply`, which re-parses, re-lints and refreshes the
//! form, the problems and the source view.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mttx_config::{DiskFiles, PolicyEntry, Resolved, discover, resolve};
use mttx_definitions::{DefinitionKind, Scope, Setting, Source};
use mttx_policy::{Catalog, DocumentKind, Edit, Target};
use mttx_source::{Diagnostic, Node, NodeKind, Span};
use rune::{
    AppHandle, FileDialogOptions, FileDialogResult, Image, ImageCache, MenuItem, TextEdit, Tx,
};
use rune_kit::shell::PaneState;
use serde_json::{Map, Value};

use crate::commands::{self, Availability, Cmd, MAC};
use crate::definitions::{self, Origin, Overlay, Preload};
use crate::document::{self, Doc, Kind, Problem};
use crate::edits;
use crate::forms::{self, Section};
use crate::recents::{self, RecentKind, Recents};
use crate::target::{TargetForm, VersionMode, VersionRangeForm};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Form,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Home,
    Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    Target,
    Signature,
    New,
    Open,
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
    /// The configuration file's source document as JSON, for per-component options.
    pub source_json: Value,
    specs: String,
}

impl Workspace {
    fn load(config: PathBuf, text: Option<Vec<u8>>) -> Self {
        let source_bytes = text.clone().or_else(|| std::fs::read(&config).ok());
        let source_json = source_bytes
            .as_deref()
            .map(|bytes| {
                let text = String::from_utf8_lossy(bytes);
                let mut diagnostics = Vec::new();
                Node::parse(&config, &text, &mut diagnostics)
                    .and_then(|node| node.to_json(&mut Vec::new()))
                    .unwrap_or(Value::Null)
            })
            .unwrap_or(Value::Null);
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
                    source_json,
                    specs,
                }
            }
            Err(diagnostics) => Self {
                config,
                resolved: None,
                diagnostics: diagnostics.diagnostics().to_vec(),
                policies: Vec::new(),
                source_json,
                specs: String::new(),
            },
        }
    }

    pub fn folder_name(&self) -> Option<String> {
        self.config
            .parent()?
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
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

const WORDMARK: &[u8] = include_bytes!("../assets/mattrax-wordmark.png");

/// How long the window waits, when it opens, for definitions preloaded from the command line.
const PRELOAD_WAIT: Duration = Duration::from_millis(250);

pub(crate) struct PendingDefinitions {
    generation: u64,
    origin: Origin,
    receiver: Receiver<Result<Vec<Source>, String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusTone {
    #[default]
    Info,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub tone: StatusTone,
}

#[derive(Clone)]
pub(crate) struct Draft {
    doc: Doc,
    target: TargetForm,
    extra: Vec<String>,
    outdated: bool,
    source: TextEdit,
    buffers: BTreeMap<String, TextEdit>,
    focus: Option<String>,
}

pub struct State {
    pub(crate) handle: Option<AppHandle<State>>,
    pub(crate) preload: Option<Preload>,
    pub(crate) pending: Option<PendingDefinitions>,
    pub(crate) sidebar: PaneState,
    pub(crate) inspector: PaneState,
    pub(crate) view: View,
    pub(crate) workspace: Option<Workspace>,
    pub(crate) doc: Option<Doc>,
    pub(crate) target: TargetForm,
    pub(crate) catalog: Catalog,
    pub(crate) defs: Defs,
    pub(crate) generation: u64,
    pub(crate) definitions_root: Option<PathBuf>,
    pub(crate) library_query: TextEdit,
    pub(crate) library_open: bool,
    pub(crate) expanded_component: Option<usize>,
    pub(crate) component_versions: BTreeMap<usize, VersionRangeForm>,
    pub(crate) buffers: BTreeMap<String, TextEdit>,
    pub(crate) drafts: BTreeMap<PathBuf, Draft>,
    pub(crate) editing: Option<String>,
    pub(crate) source: TextEdit,
    pub(crate) focus: Option<String>,
    pub(crate) open_select: Option<String>,
    pub(crate) extra: Vec<String>,
    pub(crate) open_popup: Option<Popup>,
    pub(crate) collapsed: BTreeSet<String>,
    pub(crate) show_all: BTreeSet<String>,
    pub(crate) problems_open: bool,
    pub(crate) problems_height: f32,
    pub(crate) line: Option<usize>,
    pub(crate) status: Status,
    pub(crate) form: Vec<Section>,
    pub(crate) problems: Vec<Problem>,
    pub(crate) images: Option<ImageCache>,
    pub(crate) wordmark: Option<Image>,
    pub(crate) route: Route,
    pub(crate) recents: Recents,
    pub(crate) recents_file: Option<PathBuf>,
    pub(crate) menu: Cell<Option<Availability>>,
    pub(crate) counter: u64,
    pub(crate) outdated: bool,
    pub(crate) watch_token: u64,
    pub(crate) watch: Arc<AtomicU64>,
}

impl State {
    /// The state the app is built with; `start` replaces it before the window opens.
    pub fn blank() -> Self {
        Self {
            handle: None,
            preload: None,
            pending: None,
            sidebar: PaneState::new(248.0).range(200.0, 380.0),
            inspector: PaneState::new(336.0).range(276.0, 536.0).collapsed(),
            view: View::Form,
            workspace: None,
            doc: None,
            target: TargetForm::default(),
            catalog: Catalog::default(),
            defs: Defs::Idle,
            generation: 0,
            definitions_root: None,
            library_query: TextEdit::new(""),
            library_open: false,
            expanded_component: None,
            component_versions: BTreeMap::new(),
            buffers: BTreeMap::new(),
            drafts: BTreeMap::new(),
            editing: None,
            source: TextEdit::new(""),
            focus: None,
            open_select: None,
            extra: Vec::new(),
            open_popup: None,
            collapsed: BTreeSet::new(),
            show_all: BTreeSet::new(),
            problems_open: false,
            problems_height: 200.0,
            line: None,
            status: Status::default(),
            form: Vec::new(),
            problems: Vec::new(),
            images: None,
            wordmark: None,
            route: Route::Home,
            recents: Recents::default(),
            recents_file: None,
            menu: Cell::new(None),
            counter: 0,
            outdated: false,
            watch_token: 0,
            watch: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn start(
        handle: AppHandle<State>,
        initial: Option<PathBuf>,
        preload: Option<Preload>,
    ) -> Self {
        let mut state = Self::blank();
        let wake = handle.clone();
        let images = ImageCache::new(Arc::new(move || wake.wake()));
        state.wordmark = Some(images.load(WORDMARK));
        state.images = Some(images);
        state.handle = Some(handle);
        state.preload = preload;
        state.recents_file = recents::state_file().ok();
        state.recents = state
            .recents_file
            .as_deref()
            .map(recents::load)
            .unwrap_or_default()
            .prune(|path| path.exists());
        match initial {
            Some(path) => {
                let path = path.canonicalize().unwrap_or(path);
                if path.is_dir() {
                    state.open_folder(path);
                } else {
                    state.open_standalone(path, false);
                }
            }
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
            Err(RecvTimeoutError::Timeout) => Self::spawn_definitions(
                handle,
                pending.generation,
                pending.origin,
                Some(pending.receiver),
            ),
            Err(RecvTimeoutError::Disconnected) => {
                Self::spawn_definitions(handle, pending.generation, pending.origin, None);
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
                self.defs = Defs::Ready(self.catalog.len());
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
        match self
            .preload
            .take()
            .filter(|preload| preload.standalone == standalone)
        {
            Some(preload) => {
                self.pending = Some(PendingDefinitions {
                    generation: self.generation,
                    origin,
                    receiver: preload.receiver,
                });
            }
            None => {
                if let Some(handle) = self.handle.clone() {
                    Self::spawn_definitions(handle, self.generation, origin, None);
                }
            }
        }
    }

    pub fn show_home(&mut self) {
        self.route = Route::Home;
        self.close_popup();
    }

    pub fn availability(&self) -> Availability {
        let document = self.route == Route::Document && self.doc.is_some();
        Availability {
            document,
            dirty: document && self.doc.as_ref().is_some_and(|doc| doc.dirty),
            folder: self.workspace.is_some(),
            files: self
                .workspace
                .as_ref()
                .map_or(0, |workspace| 1 + workspace.policies.len()),
        }
    }

    pub fn sync_menus(
        &self,
        availability: Availability,
        items: impl FnOnce() -> Vec<MenuItem<State>>,
    ) {
        if self.menu.get() == Some(availability) {
            return;
        }
        let synced = self
            .handle
            .as_ref()
            .is_some_and(|handle| handle.set_menu(items()).is_ok());
        if synced {
            self.menu.set(Some(availability));
        }
    }

    pub fn set_view(&mut self, view: View) {
        self.view = view;
    }

    pub fn toggle_sidebar(&mut self) {
        self.sidebar.toggle();
    }

    pub fn toggle_inspector(&mut self) {
        self.inspector.toggle();
    }

    pub fn sidebar_mut(&mut self) -> &mut PaneState {
        &mut self.sidebar
    }

    pub fn inspector_mut(&mut self) -> &mut PaneState {
        &mut self.inspector
    }

    pub fn source_edit(&mut self) -> &mut TextEdit {
        &mut self.source
    }

    pub fn library_filter_mut(&mut self) -> &mut TextEdit {
        &mut self.library_query
    }

    pub fn clear_library_filter(&mut self) {
        self.library_query = TextEdit::new("");
    }

    pub fn editing_buffer(&mut self, pointer: &str) -> &mut TextEdit {
        self.editing = Some(pointer.to_owned());
        self.buffers
            .entry(pointer.to_owned())
            .or_insert_with(|| TextEdit::new(""))
    }

    pub fn close_select(&mut self) {
        self.open_select = None;
    }

    pub fn focus_filter(&mut self, tx: &mut Tx) {
        self.sidebar.set_open(true);
        self.collapsed.remove("sidebar:library");
        tx.focus("library-filter", true);
    }

    pub fn step_file(&mut self, forward: bool) {
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let files: Vec<PathBuf> = std::iter::once(workspace.config.clone())
            .chain(workspace.policies.iter().map(|(path, _)| path.clone()))
            .collect();
        let current = self
            .doc
            .as_ref()
            .and_then(|doc| doc.path.as_ref())
            .and_then(|path| files.iter().position(|file| file == path));
        let Some(index) = neighbour(files.len(), current, forward) else {
            return;
        };
        self.open_from_sidebar(files[index].clone());
    }

    pub fn ask_open_any(&mut self, tx: &mut Tx) {
        tx.open_file(
            open_options().allow_directories(true),
            |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => s.open_chosen(path),
                Ok(None) => {}
                Err(error) => s.fail(format!("Could not open: {error:?}")),
            },
        );
    }

    fn open_chosen(&mut self, path: PathBuf) {
        match RecentKind::of_dir(path.is_dir()) {
            RecentKind::Folder => self.open_folder(path),
            RecentKind::File => self.open_standalone(path, false),
        }
    }

    pub fn open_recent(&mut self, path: PathBuf, kind: RecentKind) {
        if !path.exists() {
            let name = recents::name_of(&path);
            self.forget_recent(path);
            self.fail(format!("{name} was moved or deleted"));
            return;
        }
        match kind {
            RecentKind::Folder => self.open_folder(path),
            RecentKind::File => self.open_standalone(path, false),
        }
    }

    pub fn forget_recent(&mut self, path: PathBuf) {
        self.recents = std::mem::take(&mut self.recents).remove(&path);
        self.persist_recents();
    }

    fn remember(&mut self, path: PathBuf, kind: RecentKind) {
        let path = path.canonicalize().unwrap_or(path);
        self.recents = std::mem::take(&mut self.recents).touch(path, kind, recents::now());
        self.persist_recents();
    }

    fn persist_recents(&mut self) {
        let Some(file) = self.recents_file.as_deref() else {
            return;
        };
        if let Err(error) = recents::save(file, &self.recents) {
            self.fail(format!("Could not save recent files: {error}"));
        }
    }

    fn inform(&mut self, text: impl Into<String>) {
        self.status = Status {
            text: text.into(),
            tone: StatusTone::Info,
        };
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.status = Status {
            text: text.into(),
            tone: StatusTone::Error,
        };
    }

    fn folder(&self) -> Option<&Path> {
        self.workspace
            .as_ref()
            .and_then(|workspace| workspace.config.parent())
    }

    fn shown(&self, path: &Path) -> String {
        let home = recents::home_dir();
        shown_in(path, self.folder(), home.as_deref())
    }

    pub fn has_unsaved(&self) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.dirty)
            || self.drafts.values().any(|draft| draft.doc.dirty)
    }

    pub fn require_save(&mut self, action: &str) {
        self.fail(format!("Save ({}) or cancel before {action}", save_key()));
    }

    fn may_change_project(&mut self) -> bool {
        if self.has_unsaved() {
            self.require_save("changing project");
            return false;
        }
        true
    }

    fn stash_draft(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        if !doc.dirty {
            return;
        }
        let Some(path) = doc.path.clone() else {
            return;
        };
        let doc = doc.clone();
        self.stop_watching();
        self.drafts.insert(
            path,
            Draft {
                doc,
                target: self.target.clone(),
                extra: self.extra.clone(),
                outdated: self.outdated,
                source: self.source.clone(),
                buffers: self.buffers.clone(),
                focus: self.focus.clone(),
            },
        );
    }

    fn restore_draft(&mut self, draft: Draft) {
        self.stop_watching();
        self.doc = Some(draft.doc);
        self.target = draft.target;
        self.extra = draft.extra;
        self.outdated = draft.outdated;
        self.source = draft.source;
        self.buffers = draft.buffers;
        self.focus = draft.focus;
        self.editing = None;
        self.open_select = None;
        self.line = None;
        self.open_popup = None;
        self.route = Route::Document;
        if let Some(path) = self.doc.as_ref().and_then(|doc| doc.path.clone()) {
            match std::fs::read(&path) {
                Ok(disk) => {
                    if self
                        .doc
                        .as_ref()
                        .is_some_and(|doc| doc.pristine.as_deref() != Some(disk.as_slice()))
                    {
                        self.outdated = true;
                    }
                    self.watch_document(path, &disk);
                }
                Err(_) => self.outdated = true,
            }
        }
        self.recheck();
    }

    pub fn ask_open(&mut self, tx: &mut Tx, declaration: bool) {
        tx.open_file(
            open_options(),
            move |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => s.open_standalone(path, declaration),
                Ok(None) => {}
                Err(error) => s.fail(format!("Could not open a file: {error:?}")),
            },
        );
    }

    pub fn ask_open_folder(&mut self, tx: &mut Tx) {
        tx.open_folder(
            FileDialogOptions::new(),
            |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => s.open_folder(path),
                Ok(None) => {}
                Err(error) => s.fail(format!("Could not open a folder: {error:?}")),
            },
        );
    }

    pub fn open_standalone(&mut self, path: PathBuf, declaration: bool) {
        if !self.may_change_project() {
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
                self.drafts.clear();
                self.set_standalone();
                if self.load_file(path.clone(), kind) {
                    self.remember(path, RecentKind::File);
                }
            }
            None => self.fail(format!("{} is not a policy file", self.shown(&path))),
        }
    }

    pub fn open_folder(&mut self, dir: PathBuf) {
        if !self.may_change_project() {
            return;
        }
        let Some(config) = discover(&DiskFiles, &dir) else {
            self.fail(format!(
                "No mattrax.yaml in {}",
                recents::tilde(&dir, recents::home_dir().as_deref())
            ));
            return;
        };
        self.workspace = Some(Workspace::load(config.clone(), None));
        self.drafts.clear();
        self.expanded_component = None;
        let root = config.parent().map(Path::to_path_buf);
        self.load_definitions(root.clone());
        if self.load_file(config, Kind::Config)
            && let Some(folder) = root
        {
            self.remember(folder, RecentKind::Folder);
        }
    }

    pub fn open_from_sidebar(&mut self, path: PathBuf) {
        if self.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(path.as_path()) {
            self.route = Route::Document;
            return;
        }
        match Kind::from_path(&path) {
            Some(kind) => {
                self.load_file(path, kind);
            }
            None => self.fail(format!("{} is not a policy file", self.shown(&path))),
        }
    }

    fn load_file(&mut self, path: PathBuf, kind: Kind) -> bool {
        let same = self.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(path.as_path());
        if !same {
            self.stash_draft();
            if let Some(draft) = self.drafts.remove(&path) {
                self.restore_draft(draft);
                return true;
            }
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                let doc = Doc::open(path.clone(), kind, bytes);
                self.source = TextEdit::new(doc.text.clone());
                self.target = self.entry_target_form(&path);
                let saved_bytes = doc.pristine.clone();
                self.doc = Some(doc);
                self.reset_document();
                self.route = Route::Document;
                self.outdated = false;
                self.recheck();
                if let Some(doc) = self.doc.as_mut() {
                    doc.capture_baseline_json();
                }
                if let Some(bytes) = saved_bytes {
                    self.watch_document(path.clone(), &bytes);
                }
                true
            }
            Err(error) => {
                self.fail(format!("Could not read {}: {error}", self.shown(&path)));
                false
            }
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
        if self.workspace.is_some() {
            self.new_folder_policy(template);
            return;
        }
        if !self.may_change_project() {
            return;
        }
        let (kind, text) = match template {
            Template::AppleYaml => (DocumentKind::AppleYaml, "name: New profile\npayloads: []\n"),
            Template::Windows => (DocumentKind::WindowsPolicy, "scope: device\nsettings: {}\n"),
            Template::Android => (DocumentKind::AndroidPolicy, "{}\n"),
        };
        self.stop_watching();
        self.outdated = false;
        self.expanded_component = None;
        self.source = TextEdit::new(text);
        self.doc = Some(Doc::unsaved(Kind::Policy(kind), text.to_owned()));
        self.reset_document();
        self.route = Route::Document;
        self.inform("New document; saving asks where to put it".to_owned());
        if matches!(self.defs, Defs::Idle) {
            self.load_definitions(self.definitions_root.clone());
        }
        self.recheck();
    }

    fn new_folder_policy(&mut self, template: Template) -> bool {
        let Some(config) = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.config.clone())
        else {
            return false;
        };
        let Some(root) = config.parent().map(Path::to_path_buf) else {
            return false;
        };
        let (kind, base_name, text) = match template {
            Template::AppleYaml => (
                DocumentKind::AppleYaml,
                "new-apple-policy.yaml",
                "name: New profile\npayloads: []\n",
            ),
            Template::Windows => (
                DocumentKind::WindowsPolicy,
                "new-windows-policy.yaml",
                "scope: device\nsettings: {}\n",
            ),
            Template::Android => (
                DocumentKind::AndroidPolicy,
                "new-android-policy.yaml",
                "{}
",
            ),
        };
        let dir = root.join("policies");
        if let Err(error) = std::fs::create_dir_all(&dir) {
            self.fail(format!("Could not create policies folder: {error}"));
            return false;
        }
        let mut path = dir.join(base_name);
        let stem = Path::new(base_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("policy");
        let extension = Path::new(base_name)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("yaml");
        let mut suffix = 2;
        while path.exists() {
            path = dir.join(format!("{stem}-{suffix}.{extension}"));
            suffix += 1;
        }
        if let Err(error) = std::fs::write(&path, text) {
            self.fail(format!("Could not create {}: {error}", self.shown(&path)));
            return false;
        }
        let relative = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let entry = serde_json::json!({ "path": relative });
        let config_open =
            self.doc.as_ref().and_then(|doc| doc.path.as_deref()) == Some(config.as_path());
        let updated = if config_open {
            let Some(doc) = self.doc.as_ref() else {
                return false;
            };
            let edit = match doc.json.pointer("/policies") {
                Some(Value::Array(_)) => edits::push(&doc.json, "/policies", entry),
                Some(_) => {
                    self.fail("`policies` in mattrax.yaml is not a list".to_owned());
                    return false;
                }
                None => edits::insert_path(&doc.json, "/policies", Value::Array(vec![entry])),
            };
            self.apply(edit);
            self.write(config.clone());
            true
        } else {
            let Ok(old) = std::fs::read_to_string(&config) else {
                self.fail(format!("Could not read {}", self.shown(&config)));
                return false;
            };
            let pushed = mttx_policy::apply_edit(
                DocumentKind::AndroidPolicy,
                &old,
                &Edit::Push {
                    pointer: "/policies".to_owned(),
                    value: entry.clone(),
                },
            );
            let edited = pushed.or_else(|_| {
                mttx_policy::apply_edit(
                    DocumentKind::AndroidPolicy,
                    &old,
                    &Edit::Insert {
                        pointer: String::new(),
                        key: "policies".to_owned(),
                        value: Value::Array(vec![entry]),
                    },
                )
            });
            match edited {
                Ok(text) => match std::fs::write(&config, text) {
                    Ok(()) => {
                        self.workspace = Some(Workspace::load(config.clone(), None));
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
        };
        if !updated {
            return true;
        }
        self.load_file(path, Kind::Policy(kind));
        true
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

    pub fn close_document(&mut self) {
        if self.has_unsaved() {
            self.require_save("closing the project");
            return;
        }
        self.stop_watching();
        self.drafts.clear();
        self.outdated = false;
        self.expanded_component = None;
        self.workspace = None;
        self.doc = None;
        self.route = Route::Home;
        self.source = TextEdit::new("");
        self.target = TargetForm::default();
        self.reset_document();
        self.status = Status::default();
        self.recheck();
    }

    pub fn save(&mut self, tx: &mut Tx) {
        if self.outdated {
            self.fail(
                "The file changed on disk since it was opened. Reload it before saving to avoid overwriting changes."
                    .to_owned(),
            );
            return;
        }
        match self.doc.as_ref().map(|doc| doc.path.clone()) {
            Some(Some(path)) => self.write(path),
            Some(None) => self.save_as(tx),
            None => {}
        }
    }

    pub fn save_as(&mut self, tx: &mut Tx) {
        if self.doc.is_none() {
            return;
        }
        tx.save_file(
            FileDialogOptions::new()
                .filter("Policy", &["yaml", "yml", "json", "mobileconfig", "plist"]),
            |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => s.write(path),
                Ok(None) => {}
                Err(error) => s.fail(format!("Could not save: {error:?}")),
            },
        );
    }

    fn write(&mut self, path: PathBuf) {
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        let bytes = doc.text.clone().into_bytes();
        match std::fs::write(&path, &bytes) {
            Ok(()) => {
                doc.mark_saved(path.clone(), bytes.clone());
                self.outdated = false;
                self.watch_document(path.clone(), &bytes);
                self.inform(format!("Saved {}", self.shown(&path)));
                self.recheck();
            }
            Err(error) => self.fail(format!("Could not save {}: {error}", self.shown(&path))),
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

    pub fn set_target_version_mode(&mut self, mode: VersionMode) {
        self.target.set_version_mode(mode);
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

    pub fn problems_height(&self) -> f32 {
        self.problems_height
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
            match Kind::from_path(&file) {
                Some(kind) => {
                    self.load_file(file.clone(), kind);
                }
                None => {
                    self.fail(format!("{} is not a policy file", self.shown(&file)));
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
                if let Some(doc) = self.doc.as_mut() {
                    doc.sync_dirty_from_json();
                }
            }
            Err(error) => self.fail(error),
        }
    }

    fn stop_watching(&mut self) {
        self.watch_token = self.watch.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
    }

    fn watch_document(&mut self, path: PathBuf, bytes: &[u8]) {
        self.stop_watching();
        let Some(handle) = self.handle.clone() else {
            return;
        };
        let token = self.watch_token;
        let watch = self.watch.clone();
        let mut last = Some(file_hash(bytes));
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(400));
                if watch.load(Ordering::SeqCst) != token {
                    break;
                }
                let current = std::fs::read(&path).ok();
                let hash = current.as_deref().map(file_hash);
                if hash == last {
                    continue;
                }
                last = hash;
                let changed_path = path.clone();
                let changed = current;
                handle.update(move |state: &mut State, _tx: &mut Tx| {
                    if state.watch_token == token {
                        state.disk_changed(&changed_path, changed);
                    }
                });
            }
        });
    }

    fn disk_changed(&mut self, path: &Path, bytes: Option<Vec<u8>>) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        if doc.path.as_deref() != Some(path) {
            return;
        }
        let kind = doc.kind;
        let dirty = doc.dirty;
        match bytes {
            Some(bytes) if !dirty => {
                let doc = Doc::open(path.to_path_buf(), kind, bytes.clone());
                self.source = TextEdit::new(doc.text.clone());
                self.doc = Some(doc);
                self.outdated = false;
                self.recheck();
                if let Some(doc) = self.doc.as_mut() {
                    doc.capture_baseline_json();
                }
                self.watch_document(path.to_path_buf(), &bytes);
                self.inform(format!("Reloaded {} from disk", self.shown(path)));
            }
            Some(_) => {
                self.outdated = true;
                self.inform(format!("{} changed on disk", self.shown(path)));
            }
            None => {
                self.outdated = true;
                self.fail(format!("{} was deleted on disk", self.shown(path)));
            }
        }
    }

    pub fn reload_from_disk(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        let kind = doc.kind;
        match std::fs::read(&path) {
            Ok(bytes) => {
                let doc = Doc::open(path.clone(), kind, bytes.clone());
                self.source = TextEdit::new(doc.text.clone());
                self.doc = Some(doc);
                self.outdated = false;
                self.recheck();
                if let Some(doc) = self.doc.as_mut() {
                    doc.capture_baseline_json();
                }
                self.watch_document(path.clone(), &bytes);
                self.inform(format!("Reloaded {} from disk", self.shown(&path)));
            }
            Err(error) => self.fail(format!("Could not read {}: {error}", self.shown(&path))),
        }
    }

    fn document_dir(&self) -> Option<PathBuf> {
        self.doc
            .as_ref()?
            .path
            .as_ref()?
            .parent()
            .map(Path::to_path_buf)
    }

    pub fn set_file_reference(&mut self, pointer: &str, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            self.set_at(pointer, None);
        } else {
            self.set_at(pointer, Some(serde_json::json!({ "$file": path })));
        }
    }

    pub fn ask_file_reference(&mut self, pointer: &str, tx: &mut Tx) {
        let pointer = pointer.to_owned();
        tx.open_file(
            FileDialogOptions::new(),
            move |s: &mut State, result: FileDialogResult, _tx: &mut Tx| match result {
                Ok(Some(path)) => {
                    let rel = s.relative_to_document(&path);
                    s.set_file_reference(&pointer, &rel);
                }
                Ok(None) => {}
                Err(error) => s.fail(format!("Could not choose a file: {error:?}")),
            },
        );
    }

    fn relative_to_document(&self, path: &Path) -> String {
        let Some(dir) = self.document_dir() else {
            return path.display().to_string();
        };
        let dir = dir.canonicalize().unwrap_or(dir);
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        match path.strip_prefix(&dir) {
            Ok(relative) => relative.display().to_string(),
            Err(_) => path.display().to_string(),
        }
    }

    pub fn toggle_os_management(&mut self, pointer: &str) {
        if self.value(pointer).is_some() {
            self.set_at(pointer, None);
            return;
        }
        let value = match pointer {
            "/tenant/apple" => serde_json::json!({ "enrollment": {} }),
            "/tenant/android" => serde_json::json!({ "enrollment": { "mode": "device_owner" } }),
            _ => serde_json::json!({}),
        };
        self.set_at(pointer, Some(value));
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
        if let Ok(value) = forms::parse_text(setting, &text) {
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

    fn sync_component_versions(&mut self) {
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
        if matches!(kind, Some(Kind::Policy(_)))
            && let Some(doc) = self.doc.as_ref()
        {
            problems.extend(self.file_reference_problems(doc));
        }
        problems.extend(self.folder_problems());
        self.form = match (kind, self.doc.as_ref()) {
            (Some(Kind::Policy(document)), Some(doc)) => {
                forms::build(document, &doc.json, &self.catalog, &self.extra)
            }
            (Some(Kind::Config), Some(doc)) => forms::config(&doc.json),
            _ => Vec::new(),
        };
        self.problems = problems;
        self.sync_component_versions();
        self.sync_buffers();
    }

    fn file_reference_problems(&self, doc: &Doc) -> Vec<Problem> {
        let Some(node) = doc.node.as_ref() else {
            return Vec::new();
        };
        let Some(dir) = doc
            .path
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
        else {
            return Vec::new();
        };
        let mut refs = Vec::new();
        collect_file_refs(node, &mut refs);
        refs.into_iter()
            .filter_map(|(raw, span)| {
                let path = if Path::new(&raw).is_absolute() {
                    PathBuf::from(&raw)
                } else {
                    dir.join(&raw)
                };
                let (code, message) = match std::fs::metadata(&path) {
                    Ok(metadata) if metadata.is_file() => return None,
                    Ok(_) => ("not-a-file", format!("`{raw}` is not a regular file")),
                    Err(error) => (
                        "missing-file",
                        if error.kind() == std::io::ErrorKind::NotFound {
                            format!("file `{raw}` does not exist")
                        } else {
                            format!("could not read `{raw}`: {error}")
                        },
                    ),
                };
                Some(Problem {
                    error: true,
                    code: code.to_owned(),
                    message,
                    file: doc.path.clone(),
                    pointer: None,
                    line: span.start.line,
                    column: span.start.column,
                    fix: None,
                })
            })
            .collect()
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
            let bytes = match self.drafts.get(path) {
                Some(draft) => draft.doc.text.clone().into_bytes(),
                None => match std::fs::read(path) {
                    Ok(bytes) => bytes,
                    Err(_) => continue,
                },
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
        let mut refs = Vec::new();
        if let Some(doc) = self.doc.as_ref() {
            collect_scalars(&doc.json, "", &mut scalars);
            collect_json_file_refs(&doc.json, "", &mut refs);
        }
        let mut present: BTreeSet<String> =
            scalars.iter().map(|(pointer, _)| pointer.clone()).collect();
        present.extend(refs.iter().map(|(pointer, _)| pointer.clone()));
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
                *edit = TextEdit::new(forms::display_value(value));
            }
        }
        for (pointer, path) in &refs {
            if editing.as_deref() == Some(pointer.as_str()) {
                continue;
            }
            let edit = self
                .buffers
                .entry(pointer.clone())
                .or_insert_with(|| TextEdit::new(""));
            if edit.text != *path {
                *edit = TextEdit::new(path.clone());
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

fn neighbour(len: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    Some(match (current.map(|index| index % len), forward) {
        (Some(index), true) if index == last => 0,
        (Some(index), true) => index + 1,
        (Some(0), false) => last,
        (Some(index), false) => index - 1,
        (None, true) => 0,
        (None, false) => last,
    })
}

fn shown_in(path: &Path, folder: Option<&Path>, home: Option<&Path>) -> String {
    match folder.and_then(|folder| path.strip_prefix(folder).ok()) {
        Some(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => recents::tilde(path, home),
    }
}

#[cfg(test)]
fn opened_in(path: &Path, folder: Option<&Path>) -> String {
    match folder.and_then(|folder| path.strip_prefix(folder).ok()) {
        Some(rest) if !rest.as_os_str().is_empty() => rest.display().to_string(),
        _ => recents::name_of(path),
    }
}

fn save_key() -> String {
    commands::shortcut_label(commands::key_of(Cmd::Save), MAC)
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

fn collect_json_file_refs(value: &Value, pointer: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            if map.len() == 1
                && let Some(path) = map.get("$file").and_then(Value::as_str)
            {
                out.push((pointer.to_owned(), path.to_owned()));
                return;
            }
            for (key, child) in map {
                collect_json_file_refs(child, &edits::child(pointer, key), out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                collect_json_file_refs(child, &edits::child(pointer, &index.to_string()), out);
            }
        }
        _ => {}
    }
}

fn collect_file_refs(node: &Node, out: &mut Vec<(String, Span)>) {
    match &node.kind {
        NodeKind::Tagged { tag, value } => {
            if tag == "!File"
                && let Some(raw) = value.as_string()
            {
                out.push((raw.to_owned(), node.span.clone()));
            } else {
                collect_file_refs(value, out);
            }
        }
        NodeKind::Map(entries) => {
            if entries.len() == 1
                && entries[0].key == "$file"
                && let Some(raw) = entries[0].value.as_string()
            {
                out.push((raw.to_owned(), entries[0].value.span.clone()));
                return;
            }
            for entry in entries {
                collect_file_refs(&entry.value, out);
            }
        }
        NodeKind::Seq(items) => {
            for item in items {
                collect_file_refs(item, out);
            }
        }
        _ => {}
    }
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
        other => text == forms::display_value(other),
    }
}

impl State {
    fn spawn_definitions(
        handle: AppHandle<State>,
        generation: u64,
        origin: Origin,
        preloaded: Option<Receiver<Result<Vec<Source>, String>>>,
    ) {
        std::thread::spawn(move || {
            let result = match preloaded.map(|receiver| receiver.recv()) {
                Some(Ok(result)) => result,
                Some(Err(_)) | None => definitions::run(origin),
            };
            handle.update(move |state: &mut State, _tx: &mut Tx| {
                state.finish_definitions(generation, result);
            });
        });
    }
}

fn file_hash(bytes: &[u8]) -> u64 {
    use std::hash::Hasher as _;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

#[cfg(test)]
mod tests {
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
        std::fs::copy(fixture.join("mattrax.yaml"), dir.join("mattrax.yaml"))
            .expect("write config");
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
        std::fs::copy(fixture.join("policies/restrictions.apple.yaml"), &policy)
            .expect("write policy");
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
    fn a_neighbour_is_always_a_file_in_the_folder(
        len: usize,
        current: Option<usize>,
        forward: bool,
    ) {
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
}
