#![forbid(unsafe_code)]
// Release builds are a pure GUI application (no console window). Debug builds keep the console
// so `cargo run` and tests can still show diagnostics.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod auth;
mod chinese;
mod i18n;
mod library;
mod lrclib;
mod musicbrainz;
mod netease;
mod settings;
mod sources;
mod tags;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use app::TagTuneApp;
use settings::Settings;

/// The Tag Tune logo, embedded in the binary and shown in the title bar and empty state.
pub const LOGO: &[u8] = include_bytes!("../assets/TagTune.png");

fn main() {
    let settings = Settings::load();
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        app::apply_theme(&settings, cx);

        // `TitleBar::window_options` hides the native title bar and lets the custom `TitleBar`
        // in `TagTuneApp` handle dragging, double-click maximize and the window controls.
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1040.), px(780.)), cx)),
            window_min_size: Some(size(px(1000.), px(700.))),
            app_id: Some("tag-tune".into()),
            ..TitleBar::window_options()
        };

        // Optional startup argument: an audio file to open, or `--demo` for sample metadata.
        let initial = std::env::args().nth(1);
        let initial_settings = settings.clone();
        open_window(options, cx, move |window, cx| {
            window.set_window_title("Tag Tune");
            match initial.as_deref() {
                Some("--demo") => cx.new(|cx| {
                    TagTuneApp::new_demo_with_settings(window, cx, initial_settings.clone())
                }),
                Some(path) => {
                    let view = cx.new(|cx| {
                        TagTuneApp::new_with_settings(window, cx, initial_settings.clone())
                    });
                    view.update(cx, |app, cx| {
                        app.open_path(std::path::Path::new(path), window, cx)
                    });
                    view
                }
                None => cx.new(|cx| {
                    TagTuneApp::new_with_settings(window, cx, initial_settings.clone())
                }),
            }
        })
        .detach_and_log_err(cx);
    });
}
