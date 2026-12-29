//! The menu bar and app menu, and the commands they run.

use rune::{App, El, MenuItem, Tx};
use rune_kit::{Kit, Menu, MenuItem as PopupItem, Placement};

use crate::commands::{self, Availability, Cmd, MAC, MENUS, Row};
use crate::state::{Popup, State, Template, View};
use crate::ui::chrome;
use crate::ui::ctx::Ctx;

const DOCS: &str = "https://mattrax.app/docs";
const ISSUES: &str = "https://github.com/mattrax/Mattrax/issues";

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

/// Keeps the macOS menu bar's enabled items up to date with the window. Called each
/// frame, and retried until the event loop accepts the menu.
pub fn sync_menu(s: &State) {
    if !MAC {
        return;
    }
    let availability = s.availability();
    s.sync_menus(availability, || native_items(availability));
}

pub fn actions(root: El) -> El {
    commands::commands().fold(root, |root, cmd| {
        root.on_action_id::<State>(cmd.id(), move |s: &mut State, tx: &mut Tx| {
            let on = enabled(cmd, s.availability());
            if on {
                s.menus_run(cmd, tx);
            }
            on
        })
    })
}

pub fn install(app: App<State>) -> App<State> {
    let frame = chrome::plan(chrome::platform(), false);
    let app = app
        .titlebar(chrome::titlebar(frame))
        .keymap(commands::keymap());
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
            let item = MenuItem::with_action(label, move |s: &mut State, tx: &mut Tx| {
                s.menus_run(cmd, tx)
            })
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

impl State {
    pub fn menus_app_menu(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k: &Kit = ctx.k;
        let a = s.availability();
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
                        menu.item(s.menus_popup_item(label, cmd, key, enabled(cmd, a)))
                    }
                };
            }
        }
        menu.build(k, &mut *ctx.layer)
    }
}
impl State {
    pub fn menus_run(&mut self, cmd: Cmd, tx: &mut Tx) {
        let s = self;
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
            Cmd::Form => s.set_view(View::Form),
            Cmd::Source => s.set_view(View::Source),
            Cmd::ToggleSidebar => s.toggle_sidebar(),
            Cmd::ToggleDetails => s.toggle_inspector(),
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
}

impl State {
    fn menus_popup_item(&self, label: &str, cmd: Cmd, key: &str, on: bool) -> PopupItem {
        let item = PopupItem::new(label)
            .disabled(!on)
            .on_select_tx(move |s: &mut State, tx: &mut Tx| s.menus_run(cmd, tx));
        if key.is_empty() {
            item
        } else {
            item.shortcut(commands::shortcut_label(key, MAC))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
