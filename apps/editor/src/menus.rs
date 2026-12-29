//! The menus: one table of commands, shown as the macOS menu bar or as the app menu's popup on Windows and Linux.

use rune::{App, El, Keybind, KeyPlatform, MenuItem, Tx, el};
use rune_kit::{IconButton, IconButtonVariant, Kit, Menu, MenuItem as PopupItem, Placement};
use rune_theme_opencode::icons;

use crate::chrome;
use crate::state::{Popup, State, Template, View};
use crate::view::Ctx;

const DOCS: &str = "https://mattrax.app/docs";
const ISSUES: &str = "https://github.com/mattrax/Mattrax/issues";

#[derive(Clone, Copy)]
pub enum Cmd {
    OpenFile,
    OpenFolder,
    OpenDeclaration,
    NewApple,
    NewWindows,
    NewAndroid,
    Save,
    Form,
    Source,
    ToggleSidebar,
    ToggleDetails,
    ToggleProblems,
    Documentation,
    ReportIssue,
}

pub enum Row {
    Item(&'static str, Cmd, &'static str),
    Separator,
}

pub struct Group {
    pub title: &'static str,
    pub rows: &'static [Row],
}

const FILE: &[Row] = &[
    Row::Item("New Apple Profile", Cmd::NewApple, "mod+n"),
    Row::Item("New Windows Policy", Cmd::NewWindows, ""),
    Row::Item("New Android Policy", Cmd::NewAndroid, ""),
    Row::Separator,
    Row::Item("Open…", Cmd::OpenFile, "mod+o"),
    Row::Item("Open Folder…", Cmd::OpenFolder, "mod+shift+o"),
    Row::Item("Open as Declaration…", Cmd::OpenDeclaration, ""),
    Row::Separator,
    Row::Item("Save", Cmd::Save, "mod+s"),
];

const VIEW: &[Row] = &[
    Row::Item("Form", Cmd::Form, "mod+1"),
    Row::Item("Source", Cmd::Source, "mod+2"),
    Row::Separator,
    Row::Item("Toggle Sidebar", Cmd::ToggleSidebar, "mod+b"),
    Row::Item("Toggle Details", Cmd::ToggleDetails, "mod+i"),
    Row::Item("Toggle Problems", Cmd::ToggleProblems, "mod+j"),
];

const HELP: &[Row] = &[
    Row::Item("Mattrax Documentation", Cmd::Documentation, ""),
    Row::Item("Report an Issue", Cmd::ReportIssue, ""),
];

pub const MENUS: &[Group] = &[
    Group { title: "File", rows: FILE },
    Group { title: "View", rows: VIEW },
    Group { title: "Help", rows: HELP },
];

fn run(s: &mut State, cmd: Cmd, tx: &mut Tx) {
    match cmd {
        Cmd::OpenFile => s.ask_open(tx, false),
        Cmd::OpenFolder => s.ask_open_folder(tx),
        Cmd::OpenDeclaration => s.ask_open(tx, true),
        Cmd::NewApple => s.new_document(Template::AppleYaml),
        Cmd::NewWindows => s.new_document(Template::Windows),
        Cmd::NewAndroid => s.new_document(Template::Android),
        Cmd::Save => s.save(tx),
        Cmd::Form => s.view = View::Form,
        Cmd::Source => s.view = View::Source,
        Cmd::ToggleSidebar => s.sidebar.toggle(),
        Cmd::ToggleDetails => s.inspector.toggle(),
        Cmd::ToggleProblems => s.toggle_problems(),
        Cmd::Documentation => {
            let _ = tx.open_url(DOCS);
        }
        Cmd::ReportIssue => {
            let _ = tx.open_url(ISSUES);
        }
    }
}

fn shortcut_label(key: &str) -> String {
    key.parse::<Keybind>()
        .map(|bind| bind.label_on(KeyPlatform::current()))
        .unwrap_or_default()
}

pub fn install(app: App<State>) -> App<State> {
    let frame = chrome::plan(chrome::platform(), false);
    let app = app.titlebar(chrome::titlebar(frame));
    if !cfg!(target_os = "macos") {
        return app;
    }
    let items = MENUS.iter().flat_map(|group| {
        group.rows.iter().map(move |row| native_item(group.title, row))
    });
    items.fold(app.standard_menus(), App::menu_item)
}

fn native_item(title: &'static str, row: &Row) -> MenuItem<State> {
    match *row {
        Row::Separator => MenuItem::separator().menu(title),
        Row::Item(label, cmd, key) => {
            let item = MenuItem::with_action(label, move |s: &mut State, tx: &mut Tx| run(s, cmd, tx)).menu(title);
            match key.is_empty() {
                true => item,
                false => item.key_equivalent(key.parse().expect("valid shortcut")),
            }
        }
    }
}

pub fn app_menu(s: &State, ctx: &mut Ctx) -> El {
    let k: &Kit = ctx.k;
    let open = s.open_popup == Some(Popup::AppMenu);
    let button = IconButton::new(&icons::MENU)
        .variant(IconButtonVariant::GhostMuted)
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
                Row::Item(label, cmd, key) => menu.item(popup_item(label, cmd, key)),
            };
        }
    }
    let (x, y) = chrome::menu_origin();
    el().absolute(x, y).child(menu.build(k, &mut *ctx.layer))
}

fn popup_item(label: &str, cmd: Cmd, key: &str) -> PopupItem {
    let item = PopupItem::new(label).on_select_tx(move |s: &mut State, tx: &mut Tx| run(s, cmd, tx));
    match key.is_empty() {
        true => item,
        false => item.shortcut(shortcut_label(key)),
    }
}

