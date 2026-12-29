use std::sync::OnceLock;

use rune::{App, El, Keymap, MenuItem, Tx};
use rune_kit::{Kit, Menu, MenuItem as PopupItem, Placement};

use crate::chrome;
use crate::state::{Popup, Route, State, Template, View};
use crate::view::Ctx;

pub const MAC: bool = cfg!(target_os = "macos");

const DOCS: &str = "https://mattrax.app/docs";
const ISSUES: &str = "https://github.com/mattrax/Mattrax/issues";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    New,
    NewApple,
    NewWindows,
    NewAndroid,
    Open,
    OpenFolder,
    OpenDeclaration,
    Close,
    Save,
    SaveAs,
    Form,
    Source,
    ToggleSidebar,
    ToggleDetails,
    ToggleProblems,
    Target,
    FilterDefinitions,
    Home,
    NextFile,
    PreviousFile,
    Documentation,
    ReportIssue,
}

impl Cmd {
    pub fn id(self) -> &'static str {
        match self {
            Cmd::New => "file.new",
            Cmd::NewApple => "file.new.apple",
            Cmd::NewWindows => "file.new.windows",
            Cmd::NewAndroid => "file.new.android",
            Cmd::Open => "file.open",
            Cmd::OpenFolder => "file.open_folder",
            Cmd::OpenDeclaration => "file.open_declaration",
            Cmd::Close => "file.close",
            Cmd::Save => "file.save",
            Cmd::SaveAs => "file.save_as",
            Cmd::Form => "view.form",
            Cmd::Source => "view.source",
            Cmd::ToggleSidebar => "view.sidebar",
            Cmd::ToggleDetails => "view.details",
            Cmd::ToggleProblems => "view.problems",
            Cmd::Target => "view.target",
            Cmd::FilterDefinitions => "view.filter",
            Cmd::Home => "go.home",
            Cmd::NextFile => "go.next_file",
            Cmd::PreviousFile => "go.previous_file",
            Cmd::Documentation => "help.docs",
            Cmd::ReportIssue => "help.issue",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Row {
    Item(&'static str, Cmd, &'static str),
    Separator,
}

#[derive(Clone, Copy)]
pub struct Group {
    pub title: &'static str,
    pub rows: &'static [Row],
}

const FILE: &[Row] = &[
    Row::Item("New…", Cmd::New, "mod+n"),
    Row::Separator,
    Row::Item("New Apple Profile", Cmd::NewApple, "mod+alt+1"),
    Row::Item("New Windows Policy", Cmd::NewWindows, "mod+alt+2"),
    Row::Item("New Android Policy", Cmd::NewAndroid, "mod+alt+3"),
    Row::Separator,
    Row::Item("Open…", Cmd::Open, "mod+o"),
    Row::Item("Open Folder…", Cmd::OpenFolder, "mod+shift+o"),
    Row::Item("Open as Declaration…", Cmd::OpenDeclaration, "mod+alt+o"),
    Row::Separator,
    Row::Item("Close", Cmd::Close, "mod+w"),
    Row::Item("Save", Cmd::Save, "mod+s"),
    Row::Item("Save As…", Cmd::SaveAs, "mod+shift+s"),
];

const VIEW: &[Row] = &[
    Row::Item("Form", Cmd::Form, "mod+1"),
    Row::Item("Source", Cmd::Source, "mod+2"),
    Row::Separator,
    Row::Item("Toggle Sidebar", Cmd::ToggleSidebar, "mod+b"),
    Row::Item("Toggle Details", Cmd::ToggleDetails, "mod+i"),
    Row::Item("Toggle Problems", Cmd::ToggleProblems, "mod+j"),
    Row::Separator,
    Row::Item("Target…", Cmd::Target, "mod+t"),
    Row::Item("Filter Definitions", Cmd::FilterDefinitions, "mod+shift+f"),
];

const GO: &[Row] = &[
    Row::Item("Home", Cmd::Home, "mod+shift+h"),
    Row::Separator,
    Row::Item("Next File", Cmd::NextFile, "mod+alt+down"),
    Row::Item("Previous File", Cmd::PreviousFile, "mod+alt+up"),
];

const HELP: &[Row] = &[
    Row::Item("Mattrax Documentation", Cmd::Documentation, ""),
    Row::Item("Report an Issue", Cmd::ReportIssue, ""),
];

pub const MENUS: &[Group] = &[
    Group {
        title: "File",
        rows: FILE,
    },
    Group {
        title: "View",
        rows: VIEW,
    },
    Group {
        title: "Go",
        rows: GO,
    },
    Group {
        title: "Help",
        rows: HELP,
    },
];

fn rows() -> impl Iterator<Item = Row> {
    MENUS.iter().flat_map(|group| group.rows.iter().copied())
}

pub fn commands() -> impl Iterator<Item = Cmd> {
    rows().filter_map(|row| match row {
        Row::Item(_, cmd, _) => Some(cmd),
        Row::Separator => None,
    })
}

pub fn bindings() -> impl Iterator<Item = (Cmd, &'static str)> {
    rows().filter_map(|row| match row {
        Row::Item(_, cmd, key) if !key.is_empty() => Some((cmd, key)),
        _ => None,
    })
}

pub fn key_of(cmd: Cmd) -> &'static str {
    bindings()
        .find(|(bound, _)| *bound == cmd)
        .map_or("", |(_, key)| key)
}

pub fn keymap() -> Keymap {
    bindings().fold(Keymap::new(), |map, (cmd, key)| map.bind(key, cmd.id()))
}

pub fn keycaps(spec: &str, mac: bool) -> Vec<String> {
    let (mut ctrl, mut alt, mut shift, mut cmd) = (false, false, false, false);
    let mut key = String::new();
    for part in spec.split('+') {
        match part {
            "mod" if mac => cmd = true,
            "mod" => ctrl = true,
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            other => key = key_name(other, mac),
        }
    }
    let mut caps: Vec<String> = Vec::new();
    if mac {
        for (on, glyph) in [(ctrl, "⌃"), (alt, "⌥"), (shift, "⇧"), (cmd, "⌘")] {
            if on {
                caps.push(glyph.to_owned());
            }
        }
    } else {
        for (on, name) in [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")] {
            if on {
                caps.push(name.to_owned());
            }
        }
    }
    caps.push(key);
    caps
}

fn key_name(key: &str, mac: bool) -> String {
    match (key, mac) {
        ("down", true) => "↓".to_owned(),
        ("up", true) => "↑".to_owned(),
        ("down", false) => "Down".to_owned(),
        ("up", false) => "Up".to_owned(),
        _ => key.to_uppercase(),
    }
}

pub fn shortcut_label(spec: &str, mac: bool) -> String {
    let caps = keycaps(spec, mac);
    if mac { caps.concat() } else { caps.join("+") }
}

pub fn sidebar_shortcut() -> &'static str {
    static LABEL: OnceLock<&'static str> = OnceLock::new();
    LABEL.get_or_init(|| shortcut_label("mod+b", MAC).leak())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Availability {
    pub document: bool,
    pub dirty: bool,
    pub folder: bool,
    pub files: usize,
}

impl Availability {
    pub fn of(s: &State) -> Self {
        let document = s.route == Route::Document && s.doc.is_some();
        Self {
            document,
            dirty: document && s.doc.as_ref().is_some_and(|doc| doc.dirty),
            folder: s.workspace.is_some(),
            files: s
                .workspace
                .as_ref()
                .map_or(0, |workspace| 1 + workspace.policies.len()),
        }
    }
}

pub fn enabled(cmd: Cmd, a: Availability) -> bool {
    match cmd {
        Cmd::Save => a.document && a.dirty,
        Cmd::SaveAs
        | Cmd::Form
        | Cmd::Source
        | Cmd::ToggleDetails
        | Cmd::ToggleProblems
        | Cmd::Target
        | Cmd::FilterDefinitions => a.document,
        Cmd::Close => a.document || a.folder,
        Cmd::NextFile | Cmd::PreviousFile => a.files > 1,
        _ => true,
    }
}

pub fn run(s: &mut State, cmd: Cmd, tx: &mut Tx) {
    match cmd {
        Cmd::New => s.toggle_popup(Popup::New),
        Cmd::NewApple => s.new_document(Template::AppleYaml),
        Cmd::NewWindows => s.new_document(Template::Windows),
        Cmd::NewAndroid => s.new_document(Template::Android),
        Cmd::Open if MAC => s.ask_open_any(tx),
        Cmd::Open => s.toggle_popup(Popup::Open),
        Cmd::OpenFolder => s.ask_open_folder(tx),
        Cmd::OpenDeclaration => s.ask_open(tx, true),
        Cmd::Close => s.close_document(),
        Cmd::Save => s.save(tx),
        Cmd::SaveAs => s.save_as(tx),
        Cmd::Form => s.view = View::Form,
        Cmd::Source => s.view = View::Source,
        Cmd::ToggleSidebar => s.sidebar.toggle(),
        Cmd::ToggleDetails => s.inspector.toggle(),
        Cmd::ToggleProblems => s.toggle_problems(),
        Cmd::Target => s.toggle_popup(Popup::Target),
        Cmd::FilterDefinitions => s.focus_filter(tx),
        Cmd::Home => s.show_home(),
        Cmd::NextFile => s.step_file(true),
        Cmd::PreviousFile => s.step_file(false),
        Cmd::Documentation => {
            let _ = tx.open_url(DOCS);
        }
        Cmd::ReportIssue => {
            let _ = tx.open_url(ISSUES);
        }
    }
}

pub fn actions(root: El) -> El {
    commands().fold(root, |root, cmd| {
        root.on_action_id::<State>(cmd.id(), move |s: &mut State, tx: &mut Tx| {
            let on = enabled(cmd, Availability::of(s));
            if on {
                run(s, cmd, tx);
            }
            on
        })
    })
}

pub fn install(app: App<State>) -> App<State> {
    let frame = chrome::plan(chrome::platform(), false);
    let app = app.titlebar(chrome::titlebar(frame)).keymap(keymap());
    if !MAC {
        return app;
    }
    native_items(Availability::default())
        .into_iter()
        .fold(app.standard_menus(), App::menu_item)
}

pub fn native_items(a: Availability) -> Vec<MenuItem<State>> {
    MENUS
        .iter()
        .flat_map(|group| {
            group
                .rows
                .iter()
                .map(move |row| native_item(group.title, *row, a))
        })
        .collect()
}

fn native_item(title: &'static str, row: Row, a: Availability) -> MenuItem<State> {
    match row {
        Row::Separator => MenuItem::separator().menu(title),
        Row::Item(label, cmd, key) => {
            let item =
                MenuItem::with_action(label, move |s: &mut State, tx: &mut Tx| run(s, cmd, tx))
                    .menu(title)
                    .id(cmd.id())
                    .enabled(enabled(cmd, a));
            if key.is_empty() {
                item
            } else {
                item.key_equivalent(key.parse().expect("valid shortcut"))
            }
        }
    }
}

pub fn app_menu(s: &State, ctx: &mut Ctx) -> El {
    let k: &Kit = ctx.k;
    let a = Availability::of(s);
    let open = s.open_popup == Some(Popup::AppMenu);
    let button = rune_kit::IconButton::new(&rune_theme_opencode::icons::MENU)
        .variant(rune_kit::IconButtonVariant::GhostMuted)
        .label("Menu")
        .help("Menu")
        .on_press(|s: &mut State| s.toggle_popup(Popup::AppMenu))
        .build(k)
        .expanded(open);
    let mut menu = Menu::new("app-menu")
        .trigger(button)
        .placement(Placement::BottomStart)
        .min_width(220.0)
        .open(open)
        .on_close(|s: &mut State| s.close_popup());
    for (index, group) in MENUS.iter().enumerate() {
        if index > 0 {
            menu = menu.separator();
        }
        menu = menu.group_label(group.title);
        for row in group.rows {
            menu = match *row {
                Row::Separator => menu.separator(),
                Row::Item(label, cmd, key) => {
                    menu.item(popup_item(label, cmd, key, enabled(cmd, a)))
                }
            };
        }
    }
    menu.build(k, &mut *ctx.layer)
}

fn popup_item(label: &str, cmd: Cmd, key: &str, on: bool) -> PopupItem {
    let item = PopupItem::new(label)
        .disabled(!on)
        .on_select_tx(move |s: &mut State, tx: &mut Tx| run(s, cmd, tx));
    if key.is_empty() {
        item
    } else {
        item.shortcut(shortcut_label(key, MAC))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn a_label_ends_with_its_key_and_names_its_modifiers(
        cmd: bool,
        alt: bool,
        shift: bool,
        key: u8,
    ) {
        let letter = char::from(b'a' + key % 26).to_string();
        let mut spec = String::new();
        if cmd {
            spec.push_str("mod+");
        }
        if alt {
            spec.push_str("alt+");
        }
        if shift {
            spec.push_str("shift+");
        }
        spec.push_str(&letter);
        let mac = shortcut_label(&spec, true);
        assert!(mac.ends_with(&letter.to_uppercase()));
        assert_eq!(mac.contains('⌘'), cmd);
        assert_eq!(mac.contains('⌥'), alt);
        assert_eq!(mac.contains('⇧'), shift);
        let other = shortcut_label(&spec, false);
        assert!(other.ends_with(&letter.to_uppercase()));
        assert_eq!(
            other.split('+').count(),
            1 + usize::from(cmd) + usize::from(alt) + usize::from(shift)
        );
        assert_eq!(other.contains("Ctrl"), cmd);
    }

    #[tear_pbt::test]
    fn save_is_only_offered_for_a_dirty_open_document(
        document: bool,
        dirty: bool,
        folder: bool,
        files: usize,
    ) {
        let availability = Availability {
            document,
            dirty,
            folder,
            files,
        };
        if enabled(Cmd::Save, availability) {
            assert!(document && dirty);
        }
    }
}
