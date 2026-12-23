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
                        // Development aid for screenshots: `REVIEW_DECK_START_ROUTE=settings`
                        // (or `settings:tracking`, `reviews`, `flagged`, `pr:<node ID>`).
                        #[cfg(debug_assertions)]
                        {
                            use review_deck_native::route::Route;
                            let start = match std::env::var("REVIEW_DECK_START_ROUTE").as_deref() {
                                Ok("settings" | "settings:tracking") => Some(Route::Settings),
                                Ok("reviews") => Some(Route::Reviews),
                                Ok("flagged") => Some(Route::Flagged),
                                Ok(other) => other.strip_prefix("pr:").map(|id| Route::Detail {
                                    node_id: id.to_owned(),
                                }),
                                _ => None,
                            };
                            if let Some(route) = start {
                                state.update(cx, |state, cx| state.navigate(route, cx));
                            }
                        }
                        let root = cx.new(|cx| Root::new(state, window, cx));
                        #[cfg(debug_assertions)]
                        if std::env::var("REVIEW_DECK_START_ROUTE").as_deref()
                            == Ok("settings:tracking")
                            && let Some(review_deck_native::app::Screen::Settings(view)) =
                                root.read(cx).screen()
                        {
                            let view = view.clone();
                            use review_deck_native::views::settings::SettingsTab;
                            view.update(cx, |view, cx| view.set_tab(SettingsTab::Tracking, cx));
                        }
                        // Development aid for screenshots: `REVIEW_DECK_OPEN_PALETTE=<query>`
                        // opens the command palette once the window has drawn.
                        #[cfg(debug_assertions)]
                        if let Ok(query) = std::env::var("REVIEW_DECK_OPEN_PALETTE") {
                            let handle = window.window_handle();
                            let root = root.clone();
                            cx.spawn(async move |cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_secs(3))
                                    .await;
                                handle
                                    .update(cx, |_, window, cx| {
                                        window.dispatch_action(
                                            Box::new(review_deck_native::palette::TogglePalette),
                                            cx,
                                        );
                                    })
                                    .ok();
                                cx.background_executor()
                                    .timer(std::time::Duration::from_millis(300))
                                    .await;
                                handle
                                    .update(cx, |_, window, cx| {
                                        if let Some(palette) = root.read(cx).palette().cloned() {
                                            palette.update(cx, |palette, cx| {
                                                palette.set_query(&query, window, cx)
                                            });
                                        }
                                    })
                                    .ok();
                            })
                            .detach();
                        }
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
