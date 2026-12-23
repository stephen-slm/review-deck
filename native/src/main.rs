#![deny(clippy::disallowed_methods)]

use std::sync::Arc;

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, px,
    size,
};

use review_deck_core::services::Core;
use review_deck_native::app::Root;
use review_deck_native::state::AppState;
use review_deck_native::views::fatal::FatalError;
use review_deck_native::{assets, initialize_ui, runtime};

#[cfg(target_os = "macos")]
fn set_application_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    // Finder uses the bundled resource; embedding it also gives standalone runs a Dock icon.
    let data = NSData::with_bytes(include_bytes!("../bundle/AppIcon.icns"));
    let icon = NSImage::initWithData(NSImage::alloc(), &data).expect("invalid embedded app icon");
    let mtm = MainThreadMarker::new().expect("GPUI must start on the main thread");
    // SAFETY: AppKit receives a non-null NSImage on the main thread.
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&icon)) };
}

fn main() {
    // As main.go: fix PATH for Finder launches. It sets an environment variable, so it
    // runs before anything starts a thread.
    review_deck_core::env::ensure_path();
    // Go's `NewApp`: open and migrate the database, and restore the stored token.
    let core = Core::open_default().map(Arc::new);

    Application::new()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            #[cfg(target_os = "macos")]
            set_application_icon();
            initialize_ui(cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let state = match core {
                Ok(core) => Ok(cx.new(|_| AppState::with_core(core))),
                Err(error) => Err(format!("Could not open the database: {error}")),
            };
            if let Ok(state) = &state {
                runtime::start(state, cx);
            }

            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1024.), px(700.))),
                    // As main.go: transparent, untitled titlebar over full-size content.
                    titlebar: Some(TitlebarOptions {
                        title: Some("Review Deck".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(16.), px(15.))),
                    }),
                    app_id: Some("com.reviewdeck.native".into()),
                    ..Default::default()
                },
                move |window, cx| match state {
                    Ok(state) => {
                        let root = cx.new(|cx| Root::new(state, window, cx));
                        cx.new(|cx| gpui_component::Root::new(root, window, cx))
                    }
                    Err(message) => {
                        eprintln!("review-deck: {message}");
                        let view = cx.new(|_| FatalError::new(message));
                        cx.new(|cx| gpui_component::Root::new(view, window, cx))
                    }
                },
            );
            if let Err(error) = opened {
                eprintln!("review-deck: could not open window: {error}");
                cx.quit();
            }
            cx.activate(true);
        });
}
