mod definitions;
mod document;
mod edits;
mod form;
mod inspector;
mod library;
mod problems;
mod sidebar;
mod signature;
mod source;
mod state;
mod target;
mod toolbar;
mod ui;
mod view;

use std::path::PathBuf;

use rune::{App, AppSpec, MenuItem, Tx};

use state::{State, Template, View};

fn main() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let initial = rune::tooling::extra_args().first().map(PathBuf::from);
    let mut spec = AppSpec::<State>::new(
        "Mattrax Policy Editor",
        (1280.0, 820.0),
        State::blank,
        view::view,
    );
    spec.fonts = rune_theme_opencode::FONTS;
    spec.families = rune_theme_opencode::FAMILIES;
    let app = menus(App::new(spec));
    let handle = app.handle();
    app.init(move || State::start(handle, initial)).run();
}

fn menus(app: App<State>) -> App<State> {
    [
        MenuItem::with_action("Open…", |s: &mut State, tx: &mut Tx| {
            s.ask_open(tx, false)
        })
        .menu("File")
        .key_equivalent("cmd+o".parse().expect("valid shortcut")),
        MenuItem::with_action("Open Folder…", |s: &mut State, tx: &mut Tx| {
            s.ask_open_folder(tx)
        })
        .menu("File")
        .key_equivalent("cmd+shift+o".parse().expect("valid shortcut")),
        MenuItem::with_action("Open as Declaration…", |s: &mut State, tx: &mut Tx| {
            s.ask_open(tx, true)
        })
        .menu("File"),
        MenuItem::separator().menu("File"),
        MenuItem::with_action("New Apple Profile (YAML)", |s: &mut State, _tx: &mut Tx| {
            s.new_document(Template::AppleYaml)
        })
        .menu("File"),
        MenuItem::with_action("New Windows Policy", |s: &mut State, _tx: &mut Tx| {
            s.new_document(Template::Windows)
        })
        .menu("File"),
        MenuItem::with_action("New Android Policy", |s: &mut State, _tx: &mut Tx| {
            s.new_document(Template::Android)
        })
        .menu("File"),
        MenuItem::separator().menu("File"),
        MenuItem::with_action("Save", |s: &mut State, tx: &mut Tx| s.save(tx))
            .menu("File")
            .key_equivalent("cmd+s".parse().expect("valid shortcut")),
        MenuItem::with_action("Toggle Sidebar", |s: &mut State, _tx: &mut Tx| {
            s.sidebar.toggle();
        })
        .menu("View")
        .key_equivalent("cmd+b".parse().expect("valid shortcut")),
        MenuItem::with_action("Toggle Inspector", |s: &mut State, _tx: &mut Tx| {
            s.inspector.toggle();
        })
        .menu("View")
        .key_equivalent("cmd+i".parse().expect("valid shortcut")),
        MenuItem::with_action("Toggle Problems", |s: &mut State, _tx: &mut Tx| {
            s.toggle_problems();
        })
        .menu("View")
        .key_equivalent("cmd+j".parse().expect("valid shortcut")),
        MenuItem::with_action("Form", |s: &mut State, _tx: &mut Tx| s.view = View::Form)
            .menu("View")
            .key_equivalent("cmd+1".parse().expect("valid shortcut")),
        MenuItem::with_action("Source", |s: &mut State, _tx: &mut Tx| {
            s.view = View::Source
        })
        .menu("View")
        .key_equivalent("cmd+2".parse().expect("valid shortcut")),
    ]
    .into_iter()
    .fold(app, App::menu_item)
}
