mod commands;
mod definitions;
mod document;
mod edits;
mod forms;
mod library;
mod recents;
mod state;
mod target;
mod ui;

use std::path::PathBuf;

use rune::{App, AppSpec, CloseResponse, QuitResponse};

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
        ui::view::view,
    );
    spec.fonts = rune_theme_opencode::FONTS;
    spec.families = rune_theme_opencode::FAMILIES;
    let app = App::new(spec)
        .on_close_request(|s: &mut State, _tx| {
            if s.has_unsaved() {
                s.require_save("quitting");
                CloseResponse::Defer
            } else {
                CloseResponse::Close
            }
        })
        .on_quit_request(|s: &mut State, _tx| {
            if s.has_unsaved() {
                s.require_save("quitting");
                QuitResponse::Defer
            } else {
                QuitResponse::Quit
            }
        });
    let app = ui::menus::install(app);
    let handle = app.handle();
    app.init(move || State::start(handle, initial, preload))
        .run();
}
