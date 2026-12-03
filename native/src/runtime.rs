//! Connects the core's background work to the UI, as Go's `App.startup`, `domReady`
//! and `shutdown` did: query logs feed the debug panel, the poller starts and reports
//! into [`AppState`], images load through the core client, and quitting stops the poller.

use std::sync::Arc;

use futures::StreamExt as _;
use gpui::{App, Entity};
use review_deck_core::services::PollEvent;

use crate::debug_log::LogLevel;
use crate::image_client::ImageClient;
use crate::state::AppState;

/// Wires `state`'s core into the app. Does nothing for a state without a core.
pub fn start(state: &Entity<AppState>, cx: &mut App) {
    let Some(core) = state.read(cx).core.clone() else {
        return;
    };

    cx.set_http_client(Arc::new(ImageClient::new(Some(core.clone()))));

    // Go's `emitDebugLog`: every client's query trace goes to the debug panel. The log
    // callback runs on whichever thread made the request, so it only queues.
    let (log_tx, mut log_rx) = futures::channel::mpsc::unbounded::<(String, String)>();
    core.set_log_func(Arc::new(move |tag: &str, detail: &str| {
        let _ = log_tx.unbounded_send((tag.to_owned(), detail.to_owned()));
    }));
    let weak = state.downgrade();
    let mut reports = crate::debug_log::install_sink();
    cx.spawn(async move |cx| {
        while let Some(report) = reports.next().await {
            let delivered = weak.update(cx, |state, cx| {
                state.log(report.tag, report.detail, report.level, cx);
            });
            if delivered.is_err() {
                break;
            }
        }
    })
    .detach();
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Some((tag, detail)) = log_rx.next().await {
            let delivered = weak.update(cx, |state, cx| {
                // Core failures read "ERROR (...)", as in Go's debug log.
                let level = if detail.starts_with("ERROR") {
                    LogLevel::Error
                } else {
                    LogLevel::Debug
                };
                state.log(tag, detail, level, cx);
            });
            if delivered.is_err() {
                break;
            }
        }
    })
    .detach();

    // `domReady`: start the poller. Its events arrive on a std channel; a forwarding
    // thread blocks on it and hands them to the foreground task, so nothing polls.
    let (poll_tx, poll_rx) = std::sync::mpsc::channel::<PollEvent>();
    let (forward_tx, mut forward_rx) = futures::channel::mpsc::unbounded::<PollEvent>();
    let forwarder = std::thread::Builder::new()
        .name("review-deck-poll-events".into())
        .spawn(move || {
            while let Ok(event) = poll_rx.recv() {
                if forward_tx.unbounded_send(event).is_err() {
                    return;
                }
            }
        });
    match forwarder {
        Ok(_) => core.poller().start(poll_tx),
        Err(error) => crate::debug_log::report(
            "poller",
            format!("poll event thread: {error}"),
            LogLevel::Error,
        ),
    }
    let weak = state.downgrade();
    cx.spawn(async move |cx| {
        while let Some(event) = forward_rx.next().await {
            if weak
                .update(cx, |state, cx| state.apply_poll_event(event, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();

    crate::notify::init();

    // `shutdown`: stop the poller; the database closes when the core drops.
    let quitting = core.clone();
    cx.on_app_quit(move |_| {
        quitting.shutdown();
        async {}
    })
    .detach();
}
