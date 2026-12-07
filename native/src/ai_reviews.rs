//! AI reviews that outlive the PR page that started them.
//!
//! A review runs for minutes, so leaving its page does not cancel it. The app state keeps
//! each PR's request counter ([`AiSlot`]) and the reviews still running, and receives every
//! review event. It forwards each event to the PR page open at the time (a page opened after
//! the start picks the run up), refreshes the lists' AI marks, and shows a toast when a review
//! finishes while its page is not shown.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Local};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{Context, EventEmitter, Task};
use review_deck_core::ai::AiEvent;

use crate::detail::ai_panels::{AiKind, AiMessage};
use crate::route::Route;
use crate::state::AppState;
use crate::ui::toast::{DEFAULT_DURATION, ToastAction, ToastKind};

/// One task kind's request counter, shared with the worker that starts it, and the lock that
/// orders a start against a cancel: a start whose request was cancelled (or superseded)
/// before it reached the workspace is skipped, so no Codex run is orphaned.
#[derive(Default)]
pub struct AiSlot {
    pub(crate) generation: AtomicU64,
    /// The generation last cancelled; a start of it not yet sent is skipped.
    pub(crate) cancelled: AtomicU64,
    pub(crate) start: Mutex<()>,
}

impl AiSlot {
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }
}

/// A review still running.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewRun {
    /// `owner/repo#number`, for the toast.
    pub label: String,
    pub started: DateTime<Local>,
    generation: u64,
}

pub struct AiReviews {
    /// Per PR node ID. Behind a `RefCell` so a page can take its slot while it is built,
    /// when the state can only be read.
    slots: RefCell<HashMap<String, Arc<AiSlot>>>,
    running: HashMap<String, ReviewRun>,
    tx: UnboundedSender<AiMessage>,
    rx: Option<UnboundedReceiver<AiMessage>>,
    _pump: Option<Task<()>>,
}

impl Default for AiReviews {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self {
            slots: RefCell::default(),
            running: HashMap::new(),
            tx,
            rx: Some(rx),
            _pump: None,
        }
    }
}

impl EventEmitter<AiMessage> for AppState {}

impl AppState {
    /// The PR's review request counter, shared by every page opened for it.
    pub fn review_slot(&self, node_id: &str) -> Arc<AiSlot> {
        self.ai_reviews
            .slots
            .borrow_mut()
            .entry(node_id.to_string())
            .or_default()
            .clone()
    }

    /// The PR's running review, if any.
    pub fn review_run(&self, node_id: &str) -> Option<&ReviewRun> {
        self.ai_reviews.running.get(node_id)
    }

    pub fn reviews_running(&self) -> usize {
        self.ai_reviews.running.len()
    }

    /// Records a review start and returns where its events go.
    pub fn review_started(
        &mut self,
        node_id: &str,
        generation: u64,
        label: String,
        cx: &mut Context<Self>,
    ) -> UnboundedSender<AiMessage> {
        if let Some(mut rx) = self.ai_reviews.rx.take() {
            self.ai_reviews._pump = Some(cx.spawn(async move |this, cx| {
                while let Some(message) = rx.next().await {
                    if this
                        .update(cx, |this, cx| this.apply_review_message(message, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        self.ai_reviews.running.insert(
            node_id.to_string(),
            ReviewRun {
                label,
                started: Local::now(),
                generation,
            },
        );
        cx.notify();
        self.ai_reviews.tx.clone()
    }

    /// The run of `generation` is over (cancelled, or its start failed). A newer run stays.
    pub fn review_stopped(&mut self, node_id: &str, generation: u64, cx: &mut Context<Self>) {
        if self
            .ai_reviews
            .running
            .get(node_id)
            .is_some_and(|run| run.generation == generation)
        {
            self.ai_reviews.running.remove(node_id);
            cx.notify();
        }
    }

    fn apply_review_message(&mut self, message: AiMessage, cx: &mut Context<Self>) {
        if message.kind != AiKind::Review
            || self.review_slot(&message.node_id).generation() != message.generation
        {
            return;
        }
        let finished = match &message.event {
            AiEvent::ReviewResult { .. } => Some(true),
            AiEvent::ReviewError { .. } => Some(false),
            _ => None,
        };
        if let Some(ok) = finished {
            let run = self.ai_reviews.running.remove(&message.node_id);
            if ok {
                // Saved before the event: the lists' marks can show it.
                self.ai_reviews_changed(cx);
            }
            let away =
                !matches!(self.route(), Route::Detail { node_id } if *node_id == message.node_id);
            let cancelled =
                matches!(&message.event, AiEvent::ReviewError { error } if error == "cancelled");
            if let (true, false, Some(run)) = (away, cancelled, run) {
                self.toast_review_finished(&message, run.label, ok, cx);
            }
            cx.notify();
        }
        cx.emit(message);
    }

    fn toast_review_finished(
        &mut self,
        message: &AiMessage,
        label: String,
        ok: bool,
        cx: &mut Context<Self>,
    ) {
        let (text, kind) = match &message.event {
            AiEvent::ReviewError { error } => (
                format!("AI review of {label} failed: {error}"),
                ToastKind::Error,
            ),
            _ if ok => (
                format!("AI review of {label} is ready. Click to open."),
                ToastKind::Success,
            ),
            _ => return,
        };
        let state = cx.weak_entity();
        let node_id = message.node_id.clone();
        let open: ToastAction = Rc::new(move |_, cx| {
            let route = Route::Detail {
                node_id: node_id.clone(),
            };
            state.update(cx, |state, cx| state.navigate(route, cx)).ok();
        });
        self.toast_with(text, kind, Some(DEFAULT_DURATION), Some(open), cx);
    }
}
