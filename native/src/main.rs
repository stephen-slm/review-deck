#![deny(clippy::disallowed_methods)]

use gpui::{
    App, AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point,
    px, size,
};

use review_deck_native::app::Root;
use review_deck_native::state::AppState;
use review_deck_native::{assets, initialize_ui};

fn main() {
    Application::new()
        .with_assets(assets::Assets)
        .run(|cx: &mut App| {
            initialize_ui(cx);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1024.), px(700.))),
                    // As main.go: transparent, untitled titlebar over full-size content.
                    titlebar: Some(TitlebarOptions {
                        title: Some("Review Deck".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(14.), px(14.))),
                    }),
                    app_id: Some("com.reviewdeck.native".into()),
                    ..Default::default()
                },
                |window, cx| {
                    let state = cx.new(|_| AppState::in_memory());
                    let root = cx.new(|cx| Root::new(state, window, cx));
                    cx.new(|cx| gpui_component::Root::new(root, window, cx))
                },
            );
            if let Err(error) = opened {
                eprintln!("review-deck: could not open window: {error}");
                cx.quit();
            }
            cx.activate(true);
        });
}
