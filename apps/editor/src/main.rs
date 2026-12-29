mod chrome;
mod definitions;
mod document;
mod edits;
mod form;
mod glyphs;
mod home;
mod inspector;
mod library;
mod logos;
mod menus;
mod problems;
mod recents;
mod sidebar;
mod signature;
mod source;
mod state;
mod target;
mod toolbar;
mod ui;
mod view;

use std::path::PathBuf;

use rune::{App, AppSpec};

use state::State;

fn main() {
    let initial = rune::tooling::extra_args().first().map(PathBuf::from);
    let preload = definitions::preload(initial.as_deref());
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut spec = AppSpec::<State>::new(
        "Mattrax Policy Editor",
        (1280.0, 820.0),
        State::blank,
        view::view,
    );
    spec.fonts = rune_theme_opencode::FONTS;
    spec.families = rune_theme_opencode::FAMILIES;
    let app = menus::install(App::new(spec));
    let handle = app.handle();
    app.init(move || State::start(handle, initial, preload))
        .run();
}
