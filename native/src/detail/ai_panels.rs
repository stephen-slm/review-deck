//! The AI features of the detail page (`PRDetailPage.tsx`'s AI state and
//! `AIReviewPanel.tsx`): the summary, title and description generation panels and the
//! AI review.
//!
//! Each `start_*` on the [`AiBackend`] (the core's `WorkspaceService`) takes a callback that
//! runs on a worker thread. Here every start binds its callback to this page's node ID and a
//! generation number per task kind and forwards events over a channel to the page, which
//! drops events for another PR or for a request since superseded. A cancelled run's own
//! error still lands, as on the web page. The web page listened to global Wails events, so
//! another PR's events could land on it. Review events go through the app state instead
//! ([`crate::ai_reviews`]), so a review outlives its page.
//!
//! Generation is offered as the web page offered it: title and description only with a
//! tracked local clone and both `gh` and `codex` installed; the review when `gh` and `codex`
//! are installed (a missing clone then fails with the core's error, as a toast).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Div, Entity, FontWeight, Hsla, SharedString,
    Stateful, Subscription, Task, Window, div, prelude::*, px, rgb,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{IconName, IconNamed};
use review_deck_core::ai::{
    AiEvent, AiReview, AiReviewResult, AiSummaryResult, CODEX_INSTALL_URL, WorkspaceService,
};
use review_deck_core::services::format::time_ago;

use super::diff_pane::BlockAnchor;
use super::header::{icon, kbd};
use super::view::{PrDetail, Section};
use crate::activity::ActivityIndicator;
use crate::assets::AppIcon;
use crate::palette;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::markdown::{self, Markdown};
use crate::ui::toast::ToastKind;
use crate::views::{TEXT_SM, TEXT_XS, card};

/// The web app's `purple-500`, its colour for everything AI.
pub fn purple() -> Hsla {
    rgb(0x8b5cf6).into()
}

const GH_INSTALL_URL: &str = "https://cli.github.com";

// ---- Backend ------------------------------------------------------------------------------

pub type AiCallback = Box<dyn Fn(AiEvent) + Send + 'static>;

/// Which AI task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AiKind {
    Review,
    Summary,
    Title,
    Description,
}

impl AiKind {
    pub const ALL: [Self; 4] = [Self::Review, Self::Summary, Self::Title, Self::Description];
}

/// The PR a task runs for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartRequest {
    pub owner: String,
    pub repo: String,
    pub number: i64,
    pub node_id: String,
    /// The head branch, for the title's ticket prefix.
    pub branch: String,
}

/// The workspace calls the AI features make; [`WorkspaceService`] in the app, a fake in tests.
pub trait AiBackend: Send + Sync {
    fn cached_review(&self, node_id: &str) -> Option<AiReviewResult>;
    fn cached_summary(&self, node_id: &str) -> Option<AiSummaryResult>;
    fn delete_review(&self, node_id: &str) -> Result<(), String>;
    fn start(
        &self,
        kind: AiKind,
        request: &StartRequest,
        on_event: AiCallback,
    ) -> Result<(), String>;
    /// Cancels `kind`; a review only for `node_id`, as reviews of several PRs can run.
    fn cancel(&self, kind: AiKind, node_id: &str);
    fn apply_title(&self, owner: &str, repo: &str, number: i64, title: &str) -> Result<(), String>;
    fn apply_description(
        &self,
        owner: &str,
        repo: &str,
        number: i64,
        body: &str,
    ) -> Result<(), String>;
}

impl AiBackend for WorkspaceService {
    fn cached_review(&self, node_id: &str) -> Option<AiReviewResult> {
        self.get_ai_review(node_id).ok().flatten()
    }

    fn cached_summary(&self, node_id: &str) -> Option<AiSummaryResult> {
        self.get_ai_summary(node_id).ok().flatten()
    }

    fn delete_review(&self, node_id: &str) -> Result<(), String> {
        self.delete_ai_review(node_id).map_err(|e| e.to_string())
    }

    fn start(&self, kind: AiKind, r: &StartRequest, on_event: AiCallback) -> Result<(), String> {
        let (o, n, num, id) = (&r.owner, &r.repo, r.number, &r.node_id);
        match kind {
            AiKind::Review => self.start_ai_review(o, n, num, id, on_event),
            AiKind::Summary => self.start_ai_summary(o, n, num, id, on_event),
            AiKind::Title => self.start_generate_title(o, n, num, &r.branch, on_event),
            AiKind::Description => self.start_generate_description(o, n, num, on_event),
        }
        .map_err(|e| e.to_string())
    }

    fn cancel(&self, kind: AiKind, node_id: &str) {
        match kind {
            AiKind::Review => self.cancel_ai_review(node_id),
            AiKind::Summary => self.cancel_ai_summary(),
            AiKind::Title => self.cancel_generate_title(),
            AiKind::Description => self.cancel_generate_description(),
        }
    }

    fn apply_title(&self, owner: &str, repo: &str, number: i64, title: &str) -> Result<(), String> {
        self.apply_pr_title(owner, repo, number, title)
            .map_err(|e| e.to_string())
    }

    fn apply_description(
        &self,
        owner: &str,
        repo: &str,
        number: i64,
        body: &str,
    ) -> Result<(), String> {
        self.apply_pr_description(owner, repo, number, body)
            .map_err(|e| e.to_string())
    }
}

/// An event from one start's callback, tagged with where it belongs.
#[derive(Clone, Debug, PartialEq)]
pub struct AiMessage {
    pub node_id: String,
    pub kind: AiKind,
    pub generation: u64,
    pub event: AiEvent,
}

// ---- State --------------------------------------------------------------------------------

/// One task's `generating` / result / error state.
#[derive(Clone, Debug)]
pub struct TaskState<T> {
    pub running: bool,
    pub result: Option<T>,
    pub error: Option<String>,
}

impl<T> Default for TaskState<T> {
    fn default() -> Self {
        Self {
            running: false,
            result: None,
            error: None,
        }
    }
}

impl<T> TaskState<T> {
    fn begin(&mut self) {
        self.running = true;
        self.result = None;
        self.error = None;
    }

    fn succeed(&mut self, value: T) {
        self.running = false;
        self.result = Some(value);
        self.error = None;
    }

    fn fail(&mut self, error: String) {
        self.running = false;
        self.error = Some(error);
    }
}

/// A review result with its markdown parsed once.
#[derive(Clone)]
pub struct ReviewData {
    pub review: AiReview,
    pub cost: f64,
    /// Seconds.
    pub duration: f64,
    pub created_at: String,
    /// The structured summary, or the whole legacy markdown review.
    pub summary: Markdown,
    /// Each structured finding's body.
    pub finding_bodies: Vec<Markdown>,
}

impl ReviewData {
    pub fn new(text: &str, cost: f64, duration: f64, created_at: String) -> Self {
        let review = AiReview::parse(text);
        let (summary, finding_bodies) = match &review {
            AiReview::Structured(r) => (
                Markdown::parse(&r.summary),
                r.findings
                    .iter()
                    .map(|f| Markdown::parse(&f.body))
                    .collect(),
            ),
            AiReview::Markdown(md) => (Markdown::parse(md), Vec::new()),
        };
        Self {
            review,
            cost,
            duration,
            created_at,
            summary,
            finding_bodies,
        }
    }

    pub fn structured(&self) -> Option<&review_deck_core::ai::StructuredReview> {
        match &self.review {
            AiReview::Structured(r) => Some(r),
            AiReview::Markdown(_) => None,
        }
    }
}

/// The panels' duration label: `42s`, `2m 5s`.
pub fn format_duration(seconds: f64) -> Option<String> {
    if seconds <= 0. {
        return None;
    }
    Some(if seconds < 60. {
        format!("{}s", seconds.round() as i64)
    } else {
        format!(
            "{}m {}s",
            (seconds / 60.).floor() as i64,
            (seconds % 60.).round() as i64
        )
    })
}

/// `$0.0123`, shown only for a non-zero cost.
pub fn format_cost(cost: f64) -> Option<String> {
    (cost > 0.).then(|| format!("${cost:.4}"))
}

/// A focusable title or description button (`aiActions`), in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiAction {
    RegenerateTitle,
    DiscardTitle,
    ApplyTitle,
    RegenerateDescription,
    DiscardDescription,
    ApplyDescription,
    ApplyDescriptionKeepCurrent,
}

/// A suggestion's replaced lines, with the length of the patch they were read from.
pub(super) type OldLines = (usize, Option<Vec<String>>);

/// What the walkthrough shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WalkthroughView {
    /// The summary, generation panels, review digest, description and reviews.
    #[default]
    Overview,
    /// The AI review panels.
    Ai,
}

pub use crate::ai_reviews::AiSlot;

pub struct AiUi {
    pub(super) backend: Option<Arc<dyn AiBackend>>,
    tx: UnboundedSender<AiMessage>,
    slots: HashMap<AiKind, Arc<AiSlot>>,
    pub review: TaskState<ReviewData>,
    pub summary: TaskState<String>,
    pub title: TaskState<String>,
    pub description: TaskState<String>,
    /// The generated description, parsed for the preview.
    pub(super) description_md: Option<Markdown>,
    pub applying_title: bool,
    pub applying_description: bool,
    /// The description's Edit mode, and whether it was ever edited (`editableDesc`).
    pub editing_description: bool,
    pub(super) description_edited: bool,
    pub description_input: Entity<InputState>,
    /// `focusedAction`: the j/k-focused title or description button.
    pub focused_action: Option<usize>,
    pub(super) view: WalkthroughView,
    last_section: Option<Section>,
    pub(super) spinners: HashMap<AiKind, Entity<ActivityIndicator>>,
    /// Findings state, kept with the rest of the AI UI.
    pub(super) findings: super::findings::FindingsUi,
    /// The new-file lines a suggestion replaces, per finding, with the patch they came from.
    pub(super) old_lines: RefCell<HashMap<usize, OldLines>>,
    /// When the running review started; it may have started on an earlier visit.
    pub(super) review_started: Option<DateTime<chrono::Local>>,
    _review_events: Option<Subscription>,
    _pump: Task<()>,
}

impl AiUi {
    pub fn new(
        backend: Option<Arc<dyn AiBackend>>,
        window: &mut Window,
        cx: &mut Context<PrDetail>,
    ) -> Self {
        let (tx, mut rx) = unbounded::<AiMessage>();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(message) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.apply_ai_event(message, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let description_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(10)
                .placeholder("PR description")
        });
        let spinners = AiKind::ALL
            .iter()
            .map(|kind| (*kind, cx.new(|_| ActivityIndicator::new())))
            .collect();
        Self {
            backend,
            tx,
            slots: AiKind::ALL
                .iter()
                .map(|kind| (*kind, Arc::default()))
                .collect(),
            review: TaskState::default(),
            summary: TaskState::default(),
            title: TaskState::default(),
            description: TaskState::default(),
            description_md: None,
            applying_title: false,
            applying_description: false,
            editing_description: false,
            description_edited: false,
            description_input,
            focused_action: None,
            view: WalkthroughView::Overview,
            last_section: None,
            spinners,
            findings: Default::default(),
            old_lines: RefCell::new(HashMap::new()),
            review_started: None,
            _review_events: None,
            _pump: pump,
        }
    }

    pub fn generation(&self, kind: AiKind) -> u64 {
        self.slots[&kind].generation()
    }

    fn bump(&mut self, kind: AiKind) -> u64 {
        self.slots[&kind].generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn running(&self, kind: AiKind) -> bool {
        match kind {
            AiKind::Review => self.review.running,
            AiKind::Summary => self.summary.running,
            AiKind::Title => self.title.running,
            AiKind::Description => self.description.running,
        }
    }

    fn set_running(&mut self, kind: AiKind, running: bool) {
        match kind {
            AiKind::Review => self.review.running = running,
            AiKind::Summary => self.summary.running = running,
            AiKind::Title => self.title.running = running,
            AiKind::Description => self.description.running = running,
        }
    }

    fn begin(&mut self, kind: AiKind) {
        match kind {
            AiKind::Review => self.review.begin(),
            AiKind::Summary => self.summary.begin(),
            AiKind::Title => self.title.begin(),
            AiKind::Description => {
                self.description.begin();
                self.clear_description_edit();
            }
        }
    }

    fn clear_description_edit(&mut self) {
        self.description_md = None;
        self.editing_description = false;
        self.description_edited = false;
    }
}

impl PrDetail {
    // ---- Accessors ------------------------------------------------------------------------

    pub fn ai(&self) -> &AiUi {
        &self.ai
    }

    /// `toolAvailability.gh && toolAvailability.codex`.
    pub fn ai_tools_ready(&self) -> bool {
        self.tools.is_some_and(|t| t.gh && t.codex)
    }

    /// `hasLocalPath && gh && codex`: title and description generation are offered.
    pub fn can_generate(&self) -> bool {
        self.local_path.is_some() && self.ai_tools_ready()
    }

    pub fn walkthrough_view(&self) -> WalkthroughView {
        self.ai.view
    }

    /// Replaces the workspace (tests use a fake) and reloads the cached results.
    pub fn set_ai_backend(&mut self, backend: Arc<dyn AiBackend>, cx: &mut Context<Self>) {
        self.ai.backend = Some(backend);
        self.load_ai_cache(cx);
    }

    /// Sets the tool availability and local clone the gating reads (tests).
    pub fn set_ai_environment(
        &mut self,
        tools: review_deck_core::ai::ToolAvailability,
        local_path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.tools = Some(tools);
        self.local_path = local_path;
        cx.notify();
    }

    fn start_request(&self) -> Option<StartRequest> {
        let pr = self.pr.as_ref()?;
        Some(StartRequest {
            owner: pr.repo_owner.clone(),
            repo: pr.repo_name.clone(),
            number: pr.number,
            node_id: pr.node_id.clone(),
            branch: pr.head_ref.clone(),
        })
    }

    // ---- Cache and events -----------------------------------------------------------------

    /// The cached review and summary (`GetAIReview`, `GetAISummary`).
    /// A task started meanwhile wins over the cache.
    pub(super) fn load_ai_cache(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.ai.backend.clone() else {
            return;
        };
        let node = self.node_id.clone();
        let since: Vec<(AiKind, u64)> = [AiKind::Review, AiKind::Summary]
            .iter()
            .map(|k| (*k, self.ai.generation(*k)))
            .collect();
        self.spawn_action(
            move |core| {
                let review = backend.cached_review(&node).map(|r| {
                    let digest = super::findings::review_digest(&r.review);
                    let dismissed = super::findings::read_dismissed(core, &node, &digest);
                    (r, digest, dismissed)
                });
                (review, backend.cached_summary(&node))
            },
            move |this, (review, summary), cx| {
                let fresh = |this: &Self, kind: AiKind| {
                    since
                        .iter()
                        .any(|(k, g)| *k == kind && this.ai.generation(kind) == *g)
                };
                if fresh(this, AiKind::Review)
                    && let Some((cached, digest, dismissed)) =
                        review.filter(|(r, _, _)| !r.review.is_empty())
                {
                    this.set_review(
                        ReviewData::new(
                            &cached.review,
                            cached.cost,
                            cached.duration,
                            cached.created_at,
                        ),
                        digest,
                        dismissed,
                    );
                    this.sync_blocks(cx);
                }
                if fresh(this, AiKind::Summary)
                    && let Some(cached) = summary.filter(|s| !s.summary.is_empty())
                {
                    this.ai.summary.result = Some(cached.summary);
                }
            },
            cx,
        );
    }

    fn set_review(
        &mut self,
        data: ReviewData,
        digest: String,
        dismissed: std::collections::HashSet<String>,
    ) {
        self.ai.old_lines.borrow_mut().clear();
        self.ai.findings.set_review(digest, dismissed);
        self.ai.review.succeed(data);
    }

    /// Reads a new review's stored dismissals in the background (a re-run can return the
    /// same review), applying them while that review is still the one shown.
    fn load_dismissed_for(&mut self, digest: String, generation: u64, cx: &mut Context<Self>) {
        let node = self.node_id.clone();
        let wanted = digest.clone();
        let started = self.ai.findings.save_seq;
        self.spawn_action(
            move |core| super::findings::read_dismissed(core, &node, &wanted),
            move |this, dismissed, cx| {
                if this.ai.generation(AiKind::Review) == generation
                    && this.ai.findings.review == digest
                {
                    // Merged: a dismissal made while the read ran is kept.
                    this.merge_stored_dismissed(started, dismissed, cx);
                }
            },
            cx,
        );
    }

    /// One task event. Events for another PR, or from a start since superseded, are dropped.
    pub fn apply_ai_event(&mut self, message: AiMessage, cx: &mut Context<Self>) {
        if message.node_id != self.node_id || self.ai.generation(message.kind) != message.generation
        {
            return;
        }
        let ai = &mut self.ai;
        let mut review_changed = false;
        match message.event {
            AiEvent::ReviewStarted { .. } => {
                ai.review.begin();
                review_changed = true;
            }
            AiEvent::ReviewResult {
                review,
                cost,
                duration_ms,
                created_at,
            } => {
                let data = ReviewData::new(&review, cost, duration_ms as f64 / 1000., created_at);
                let digest = super::findings::review_digest(&review);
                self.set_review(data, digest.clone(), Default::default());
                self.load_dismissed_for(digest, message.generation, cx);
                review_changed = true;
            }
            AiEvent::ReviewError { error } => ai.review.fail(error),
            AiEvent::SummaryStarted { .. } => ai.summary.begin(),
            AiEvent::SummaryResult { summary, .. } => ai.summary.succeed(summary),
            AiEvent::SummaryError { error } => ai.summary.fail(error),
            AiEvent::TitleStarted { .. } => {
                ai.title.begin();
                ai.focused_action = None;
            }
            AiEvent::TitleResult { title } => {
                ai.title.succeed(title);
                ai.focused_action = None;
            }
            AiEvent::TitleError { error } => ai.title.fail(error),
            AiEvent::DescriptionStarted { .. } => {
                ai.description.begin();
                ai.clear_description_edit();
                ai.focused_action = None;
            }
            AiEvent::DescriptionResult { description, .. } => {
                ai.description_md = Some(Markdown::parse(&description));
                ai.description.succeed(description);
                ai.focused_action = None;
            }
            AiEvent::DescriptionError { error } => ai.description.fail(error),
        }
        self.sync_spinners(cx);
        if review_changed {
            self.sync_blocks(cx);
        }
        cx.notify();
    }

    /// Shares this PR's review counter with the app state, picks up a review still running
    /// from an earlier visit, and takes the review events the app state forwards.
    pub(super) fn attach_background_review(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let slot = state.review_slot(&self.node_id);
        let started = state.review_run(&self.node_id).map(|run| run.started);
        self.ai.slots.insert(AiKind::Review, slot);
        if let Some(started) = started {
            self.ai.review.begin();
            self.ai.review_started = Some(started);
            self.sync_spinners(cx);
        }
        self.ai._review_events = Some(cx.subscribe(
            &self.state,
            |this, _, message: &AiMessage, cx| {
                if message.kind == AiKind::Review {
                    this.apply_ai_event(message.clone(), cx);
                }
            },
        ));
    }

    fn sync_spinners(&self, cx: &mut Context<Self>) {
        let color = purple();
        for kind in AiKind::ALL {
            let running = self.ai.running(kind);
            if let Some(spinner) = self.ai.spinners.get(&kind) {
                spinner.update(cx, |s, cx| s.set_active(running, color, cx));
            }
        }
    }

    // ---- Starting and cancelling ----------------------------------------------------------

    /// Starts `kind` unless it is running. The review first deletes the cached one, as
    /// `handleStartAIReview` did.
    pub fn start_ai(&mut self, kind: AiKind, cx: &mut Context<Self>) {
        let (Some(backend), Some(request)) = (self.ai.backend.clone(), self.start_request()) else {
            return;
        };
        if self.ai.running(kind) {
            return;
        }
        let generation = self.ai.bump(kind);
        self.ai.begin(kind);
        if matches!(kind, AiKind::Title | AiKind::Description) {
            self.ai.focused_action = None;
        }
        if kind == AiKind::Review {
            self.sync_blocks(cx);
        }
        self.sync_spinners(cx);
        let node = self.node_id.clone();
        let tx = if kind == AiKind::Review {
            let label = format!("{}/{}#{}", request.owner, request.repo, request.number);
            self.ai.review_started = Some(chrono::Local::now());
            self.state.update(cx, |state, cx| {
                state.review_started(&node, generation, label, cx)
            })
        } else {
            self.ai.tx.clone()
        };
        let callback: AiCallback = Box::new(move |event| {
            let _ = tx.unbounded_send(AiMessage {
                node_id: node.clone(),
                kind,
                generation,
                event,
            });
        });
        let slot = self.ai.slots[&kind].clone();
        self.spawn_action(
            move |_| {
                let _started = slot.start.lock().unwrap_or_else(|e| e.into_inner());
                if slot.generation.load(Ordering::SeqCst) != generation
                    || slot.cancelled.load(Ordering::SeqCst) == generation
                {
                    return Ok(());
                }
                if kind == AiKind::Review {
                    let _ = backend.delete_review(&request.node_id);
                }
                backend.start(kind, &request, callback)
            },
            move |this, result, cx| {
                // A review's start deleted the cached one (`DeleteAIReview`).
                if kind == AiKind::Review {
                    this.state
                        .update(cx, |state, cx| state.ai_reviews_changed(cx));
                }
                if let Err(error) = result {
                    if kind == AiKind::Review {
                        let node = this.node_id.clone();
                        this.state
                            .update(cx, |state, cx| state.review_stopped(&node, generation, cx));
                    }
                    if this.ai.generation(kind) == generation {
                        this.ai.set_running(kind, false);
                        this.sync_spinners(cx);
                    }
                    this.toast(error, ToastKind::Error, cx);
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Cancel (`handleCancel*`): the spinner stops at once, then the run's own error
    /// arrives as the workspace emits it (`"cancelled"`, or `failed to get PR diff: signal:
    /// killed` while the diff was read) and shows as the panel's failure with Retry, as on
    /// the web page. The generation is kept so that error is not dropped; a newer start
    /// still drops it.
    pub fn cancel_ai(&mut self, kind: AiKind, cx: &mut Context<Self>) {
        if let Some(backend) = &self.ai.backend {
            let slot = self.ai.slots[&kind].clone();
            slot.cancelled
                .store(slot.generation.load(Ordering::SeqCst), Ordering::SeqCst);
            // After a start in flight reached the workspace, or before it checks the flag.
            let _started = slot.start.lock().unwrap_or_else(|e| e.into_inner());
            backend.cancel(kind, &self.node_id);
            if kind == AiKind::Review {
                let (node, generation) = (self.node_id.clone(), slot.generation());
                self.state
                    .update(cx, |state, cx| state.review_stopped(&node, generation, cx));
            }
        }
        self.ai.set_running(kind, false);
        self.sync_spinners(cx);
        cx.notify();
    }

    pub fn generate_title(&mut self, cx: &mut Context<Self>) {
        self.start_ai(AiKind::Title, cx);
    }

    pub fn generate_description(&mut self, cx: &mut Context<Self>) {
        self.start_ai(AiKind::Description, cx);
    }

    /// Shift+E, "Start Review", "Re-run".
    pub fn generate_review(&mut self, cx: &mut Context<Self>) {
        self.start_ai(AiKind::Review, cx);
    }

    /// Deletes the cached review (`DeleteAIReview`) and its findings.
    pub fn delete_review(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.ai.backend.clone() else {
            return;
        };
        if self.ai.review.running {
            return;
        }
        let node = self.node_id.clone();
        self.ai.bump(AiKind::Review);
        self.ai.review = TaskState::default();
        self.sync_blocks(cx);
        self.spawn_action(
            move |_| backend.delete_review(&node),
            |this, result, cx| match result {
                Ok(()) => this
                    .state
                    .update(cx, |state, cx| state.ai_reviews_changed(cx)),
                Err(error) => this.toast(error, ToastKind::Error, cx),
            },
            cx,
        );
        cx.notify();
    }

    // ---- Title and description ------------------------------------------------------------

    pub fn discard_title(&mut self, cx: &mut Context<Self>) {
        self.ai.title.result = None;
        self.ai.focused_action = None;
        cx.notify();
    }

    pub fn discard_description(&mut self, cx: &mut Context<Self>) {
        self.ai.description.result = None;
        self.ai.clear_description_edit();
        self.ai.focused_action = None;
        cx.notify();
    }

    /// `handleApplyTitle`: `ApplyPRTitle`, a toast, then a refresh.
    pub fn apply_generated_title(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(request)) = (self.ai.backend.clone(), self.start_request()) else {
            return;
        };
        let Some(title) = self.ai.title.result.clone() else {
            return;
        };
        if self.ai.applying_title {
            return;
        }
        self.ai.applying_title = true;
        self.spawn_action(
            move |_| backend.apply_title(&request.owner, &request.repo, request.number, &title),
            |this, result, cx| {
                this.ai.applying_title = false;
                match result {
                    Ok(()) => {
                        this.toast("PR title updated on GitHub", ToastKind::Success, cx);
                        this.ai.title.result = None;
                        this.ai.focused_action = None;
                        this.refresh(cx);
                    }
                    Err(error) => this.toast(error, ToastKind::Error, cx),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// The description to apply: the edited text once Edit was used (`editableDesc`).
    pub fn description_to_apply(&self, cx: &gpui::App) -> Option<String> {
        let generated = self.ai.description.result.as_ref()?;
        Some(if self.ai.description_edited {
            self.ai.description_input.read(cx).value().to_string()
        } else {
            generated.clone()
        })
    }

    /// `handleApplyDescription` / `handleApplyDescriptionKeepCurrent` (the generated text,
    /// a `---` rule, then the current body).
    pub fn apply_generated_description(&mut self, keep_current: bool, cx: &mut Context<Self>) {
        let (Some(backend), Some(request)) = (self.ai.backend.clone(), self.start_request()) else {
            return;
        };
        let Some(text) = self.description_to_apply(cx) else {
            return;
        };
        if self.ai.applying_description {
            return;
        }
        let body = self
            .pr
            .as_ref()
            .map(|pr| pr.body.clone())
            .unwrap_or_default();
        let combined = if keep_current && !body.is_empty() {
            format!("{text}\n\n---\n\n{body}")
        } else {
            text
        };
        self.ai.applying_description = true;
        self.spawn_action(
            move |_| {
                backend.apply_description(&request.owner, &request.repo, request.number, &combined)
            },
            move |this, result, cx| {
                this.ai.applying_description = false;
                match result {
                    Ok(()) => {
                        this.toast(
                            if keep_current {
                                "PR description updated on GitHub (kept existing)"
                            } else {
                                "PR description updated on GitHub"
                            },
                            ToastKind::Success,
                            cx,
                        );
                        this.ai.description.result = None;
                        this.ai.clear_description_edit();
                        this.ai.focused_action = None;
                        this.refresh(cx);
                    }
                    Err(error) => this.toast(error, ToastKind::Error, cx),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Edit / Preview on the generated description.
    pub fn toggle_description_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai.description.result.is_none() {
            return;
        }
        if self.ai.editing_description {
            self.ai.editing_description = false;
            let text = self.ai.description_input.read(cx).value().to_string();
            self.ai.description_md = Some(Markdown::parse(&text));
        } else {
            if !self.ai.description_edited {
                let text = self.ai.description.result.clone().unwrap_or_default();
                self.ai
                    .description_input
                    .update(cx, |input, cx| input.set_value(text, window, cx));
                self.ai.description_edited = true;
            }
            self.ai.editing_description = true;
            self.ai
                .description_input
                .update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    /// The focusable buttons, as `aiActions`.
    pub fn ai_actions(&self) -> Vec<AiAction> {
        let mut actions = Vec::new();
        if self.ai.title.result.is_some() && !self.ai.title.running {
            actions.extend([
                AiAction::RegenerateTitle,
                AiAction::DiscardTitle,
                AiAction::ApplyTitle,
            ]);
        }
        if self.ai.description.result.is_some() && !self.ai.description.running {
            actions.extend([
                AiAction::RegenerateDescription,
                AiAction::DiscardDescription,
                AiAction::ApplyDescription,
                AiAction::ApplyDescriptionKeepCurrent,
            ]);
        }
        actions
    }

    fn focused(&self, action: AiAction) -> bool {
        self.ai
            .focused_action
            .and_then(|i| self.ai_actions().get(i).copied())
            == Some(action)
    }

    pub fn run_ai_action(&mut self, action: AiAction, cx: &mut Context<Self>) {
        match action {
            AiAction::RegenerateTitle => self.generate_title(cx),
            AiAction::DiscardTitle => self.discard_title(cx),
            AiAction::ApplyTitle => self.apply_generated_title(cx),
            AiAction::RegenerateDescription => self.generate_description(cx),
            AiAction::DiscardDescription => self.discard_description(cx),
            AiAction::ApplyDescription => self.apply_generated_description(false, cx),
            AiAction::ApplyDescriptionKeepCurrent => self.apply_generated_description(true, cx),
        }
    }

    /// `j`/`k` in the walkthrough with generated content: move among its buttons. False
    /// when there is nothing to focus, so the keys scroll.
    pub(super) fn ai_move_focus(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        // Folded, the buttons are hidden: the keys must not act on them.
        if self.section != Section::Description || !self.walkthrough_open() {
            return false;
        }
        let count = self.ai_actions().len();
        if count == 0 {
            return false;
        }
        self.ai.focused_action = match (self.ai.focused_action, delta > 0) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(i), true) => Some((i + 1).min(count - 1)),
            (Some(0), false) => None,
            (Some(i), false) => Some(i - 1),
        };
        cx.notify();
        true
    }

    /// Enter: the focused button in the walkthrough; with nothing generated, generate a
    /// description (the description tab's `onOpen`). In the AI section, start or re-run the
    /// review (the AI Review tab's `onOpen`). False when Enter does nothing here.
    pub(super) fn ai_open_selected(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.walkthrough_open() {
            return false;
        }
        match self.section {
            Section::Description => {
                let actions = self.ai_actions();
                if !actions.is_empty() {
                    if let Some(action) = self.ai.focused_action.and_then(|i| actions.get(i)) {
                        let action = *action;
                        self.ai.focused_action = None;
                        self.run_ai_action(action, cx);
                    }
                    return true;
                }
                if self.can_generate() && !self.ai.description.running {
                    self.generate_description(cx);
                    return true;
                }
                false
            }
            Section::Ai => {
                if let Some(kind) = self.ai_enter_target() {
                    self.start_ai(kind, cx);
                }
                true
            }
            _ => false,
        }
    }

    /// What Enter starts on the AI tab: the review when there is none (the AI Review tab's
    /// `onOpen`), else a re-run of it. The button it presses shows a `↵` hint.
    pub fn ai_enter_target(&self) -> Option<AiKind> {
        if !self.ai_tools_ready() {
            return None;
        }
        (!self.ai.review.running).then_some(AiKind::Review)
    }

    fn enter_hint(&self, kind: AiKind, el: Stateful<Div>, p: Palette) -> Stateful<Div> {
        el.when(
            self.section == Section::Ai && self.ai_enter_target() == Some(kind),
            |el| {
                el.child(
                    div()
                        .debug_selector(move || format!("ai-enter-{kind:?}").to_lowercase())
                        .child(kbd("\u{21b5}", p.muted, p)),
                )
            },
        )
    }

    /// Keeps the walkthrough's view with the focused section, and drops the focused button
    /// when the section changes (`useEffect(..., [activeTab])`).
    pub(super) fn sync_ai_section(&mut self) {
        if !self.walkthrough_open() {
            self.ai.focused_action = None;
        }
        if self.ai.last_section != Some(self.section) {
            self.ai.last_section = Some(self.section);
            self.ai.focused_action = None;
            // The tabs set the view (`focus_section`).
        }
    }

    /// The palette's AI commands (Shift+H/D/E), registered only while they apply.
    pub(super) fn render_ai_actions(&self, el: Div, cx: &mut Context<Self>) -> Div {
        el.when(self.can_generate(), |el| {
            el.on_action(
                cx.listener(|this, _: &palette::GenerateTitle, _, cx| this.generate_title(cx)),
            )
            .on_action(
                cx.listener(|this, _: &palette::GenerateDescription, _, cx| {
                    this.generate_description(cx)
                }),
            )
        })
        .when(self.ai_tools_ready(), |el| {
            el.on_action(
                cx.listener(|this, _: &palette::GenerateReview, _, cx| this.generate_review(cx)),
            )
        })
    }

    /// Jumps the diff to a line range (a finding's).
    pub fn reveal_in_diff(
        &mut self,
        path: &str,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = match line {
            Some(line) => BlockAnchor::Line {
                path: path.to_owned(),
                side: super::diff_model::Side::New,
                line,
            },
            None => BlockAnchor::File {
                path: path.to_owned(),
            },
        };
        self.focus_section(Section::Files, window, cx);
        self.pane
            .update(cx, |pane, cx| pane.scroll_to_anchor(&anchor, cx));
        self.tree.update(cx, |tree, cx| tree.reveal(path, cx));
    }
}

// ---- Rendering helpers ----------------------------------------------------------------------

fn base_button(
    id: impl Into<SharedString>,
    glyph: SharedString,
    label: impl Into<SharedString>,
    p: Palette,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .whitespace_nowrap()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .px_2()
        .py(px(3.))
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.muted)
        .cursor_pointer()
        .child(icon(glyph, 12.))
        .child(label.into())
}

/// A small bordered button (`rounded-md border px-2 py-1 text-xs`).
pub(super) fn ai_button(
    id: impl Into<SharedString>,
    glyph: SharedString,
    label: impl Into<SharedString>,
    p: Palette,
) -> Stateful<Div> {
    base_button(id, glyph, label, p).hover(move |s| s.bg(p.raised).text_color(p.text))
}

/// A purple outlined generate button (`border-purple-500/50 text-purple-700`).
pub(super) fn purple_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    p: Palette,
) -> Stateful<Div> {
    let purple = purple();
    base_button(id, AppIcon::Sparkles.path(), label, p)
        .border_color(purple.opacity(0.5))
        .text_color(purple)
        .hover(move |s| s.bg(purple.opacity(0.1)))
        .when_some(shortcut, |el, key| {
            el.child(
                div()
                    .ml(px(2.))
                    .rounded_sm()
                    .px(px(4.))
                    .bg(purple.opacity(0.1))
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(10.))
                    .text_color(purple.opacity(0.6))
                    .child(key),
            )
        })
}

/// A solid button (Apply: green, Keep current: blue).
fn solid_button(
    id: &'static str,
    glyph: SharedString,
    label: &'static str,
    bg: Hsla,
    focused: bool,
    busy: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(bg)
        .bg(bg)
        .px_2()
        .py(px(3.))
        .text_size(px(TEXT_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(gpui::white())
        .when(focused, |el| el.border_2().border_color(p.accent))
        .map(|el| {
            if busy {
                el.opacity(0.5)
            } else {
                el.cursor_pointer().hover(|s| s.opacity(0.9))
            }
        })
        .child(icon(glyph, 12.))
        .child(if busy { "Applying..." } else { label })
}

fn focusable_button(
    id: &'static str,
    glyph: SharedString,
    label: &'static str,
    focused: bool,
    p: Palette,
) -> Stateful<Div> {
    ai_button(id, glyph, label, p).when(focused, |el| {
        el.border_2().border_color(p.accent).text_color(p.text)
    })
}

/// A tinted status line (`border-purple-500/30 bg-purple-500/5`) with a spinner.
fn progress_line(
    selector: &'static str,
    spinner: Option<Entity<ActivityIndicator>>,
    label: &'static str,
) -> Div {
    let purple = purple();
    div()
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
        .gap_2()
        .rounded_lg()
        .border_1()
        .border_color(purple.opacity(0.3))
        .bg(purple.opacity(0.05))
        .px_4()
        .py(px(10.))
        .text_size(px(TEXT_SM))
        .text_color(purple)
        .children(spinner)
        .child(label)
}

/// A destructive-tinted error with a Retry button.
fn error_line(selector: &'static str, error: String, retry: Stateful<Div>, p: Palette) -> Div {
    div()
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded_lg()
        .border_1()
        .border_color(p.deleted.opacity(0.3))
        .bg(p.deleted.opacity(0.05))
        .px_4()
        .py(px(10.))
        .text_size(px(TEXT_SM))
        .text_color(p.deleted)
        .child(div().flex_1().min_w_0().child(error))
        .child(retry)
}

/// The red failure box of the AI panels.
pub(super) fn failure_box(text: String, p: Palette) -> Div {
    div()
        .rounded_lg()
        .border_1()
        .border_color(p.deleted.opacity(0.4))
        .bg(p.deleted.opacity(0.06))
        .px_4()
        .py(px(10.))
        .text_size(px(TEXT_SM))
        .text_color(p.deleted)
        .child(text)
}

/// Cost, duration and age, as the result headers show them.
pub(super) fn meta_row(cost: f64, duration: f64, created_at: Option<&str>, p: Palette) -> Div {
    let age = created_at
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| time_ago(at.with_timezone(&Utc), Utc::now()));
    div()
        .flex()
        .items_center()
        .gap_3()
        .text_size(px(TEXT_XS))
        .text_color(p.muted)
        .children(format_cost(cost))
        .children(format_duration(duration))
        .children(age)
}

/// A link that opens `url`.
fn link(id: &'static str, label: &'static str, url: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .text_color(p.accent)
        .cursor_pointer()
        .hover(|s| s.underline())
        .on_click(move |_: &ClickEvent, _, cx| cx.open_url(url))
        .child(label)
}

fn code(text: &'static str, p: Palette) -> Div {
    div()
        .rounded_sm()
        .bg(p.raised)
        .px(px(4.))
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(11.))
        .child(text)
}

/// The panels' gate (`!hasLocalPath`, `!hasTools`), with install links; `None` when ready.
pub(super) fn tool_gate(
    view: &PrDetail,
    glyph: SharedString,
    feature: &'static str,
    p: Palette,
) -> Option<Div> {
    let empty = || {
        div()
            .debug_selector(|| "ai-tool-gate".into())
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_dashed()
            .border_color(p.border)
            .py_6()
            .child(icon(glyph.clone(), 28.).text_color(p.muted))
    };
    if view.local_path.is_none() {
        return Some(
            empty()
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(p.muted)
                        .child("This repository does not have a local path configured."),
                )
                .child(
                    div()
                        .text_size(px(TEXT_XS))
                        .text_color(p.muted)
                        .child(format!(
                            "Add the local clone path in Settings to enable {feature}."
                        )),
                ),
        );
    }
    let tools = view.tools.unwrap_or_default();
    if view.tools.is_some() && !(tools.gh && tools.codex) {
        return Some(
            empty()
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .text_color(p.muted)
                        .child("Required CLI tools are not installed."),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px(TEXT_XS))
                        .text_color(p.muted)
                        .child(code("gh", p))
                        .child("and")
                        .child(code("codex", p))
                        .child("CLI must be installed and on PATH."),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .text_size(px(TEXT_XS))
                        .when(!tools.gh, |el| {
                            el.child(link("install-gh", "Install gh", GH_INSTALL_URL, p))
                        })
                        .when(!tools.codex, |el| {
                            el.child(link("install-codex", "Install Codex", CODEX_INSTALL_URL, p))
                        }),
                ),
        );
    }
    None
}

impl PrDetail {
    fn spinner(&self, kind: AiKind) -> Option<Entity<ActivityIndicator>> {
        self.ai.spinners.get(&kind).cloned()
    }

    /// The Walkthrough tab's generate / cancel buttons (summary, title, description), when
    /// generation is possible. The review starts from the AI review tab or Shift+E.
    pub(super) fn render_ai_toolbar(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.can_generate() {
            return None;
        }
        let button = |kind: AiKind, label: &'static str, cancel: &'static str, key| {
            let id = format!("ai-generate-{kind:?}").to_lowercase();
            if self.ai.running(kind) {
                ai_button(format!("{id}-cancel"), IconName::CircleX.path(), cancel, p).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.cancel_ai(kind, cx)),
                )
            } else {
                purple_button(id, label, key, p).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.start_ai(kind, cx)),
                )
            }
        };
        Some(
            // Wraps onto more rows rather than crowding the tab's content.
            div()
                .debug_selector(|| "ai-toolbar".into())
                .flex()
                .flex_wrap()
                .justify_end()
                .items_center()
                .gap(px(6.))
                .child(button(AiKind::Summary, "Summary", "Cancel Summary", None))
                .child(button(AiKind::Title, "Title", "Cancel Title", Some("H")))
                .child(button(
                    AiKind::Description,
                    "Description",
                    "Cancel Desc",
                    Some("D"),
                )),
        )
    }

    /// The AI Summary card, its progress, or its error.
    pub(super) fn render_summary_panel(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let summary = &self.ai.summary;
        if summary.running {
            return Some(progress_line(
                "ai-summary-progress",
                self.spinner(AiKind::Summary),
                "Generating summary...",
            ));
        }
        if let Some(error) = &summary.error {
            let retry = ai_button("ai-summary-retry", AppIcon::RefreshCw.path(), "Retry", p)
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.start_ai(AiKind::Summary, cx)),
                );
            return Some(error_line("ai-summary-error", error.clone(), retry, p));
        }
        let text = summary.result.clone()?;
        let purple = purple();
        Some(
            div()
                .debug_selector(|| "ai-summary".into())
                .rounded_lg()
                .border_1()
                .border_color(purple.opacity(0.3))
                .bg(purple.opacity(0.05))
                .px_4()
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .mb_1()
                        .child(icon(AppIcon::Sparkles.path(), 12.).text_color(purple))
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(purple)
                                .child("AI SUMMARY · TL;DR"),
                        ),
                )
                .child(div().text_size(px(TEXT_SM)).child(text)),
        )
    }

    /// The title's progress, error, or preview with Regenerate / Discard / Apply.
    pub(super) fn render_title_panel(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let title = &self.ai.title;
        if title.running {
            return Some(progress_line(
                "ai-title-progress",
                self.spinner(AiKind::Title),
                "Generating title...",
            ));
        }
        if let Some(error) = &title.error
            && title.result.is_none()
        {
            let retry = ai_button("ai-title-retry", AppIcon::RefreshCw.path(), "Retry", p)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_title(cx)));
            return Some(error_line("ai-title-error", error.clone(), retry, p));
        }
        let generated = title.result.clone()?;
        let buttons = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                focusable_button(
                    "ai-title-regenerate",
                    AppIcon::RefreshCw.path(),
                    "Regenerate",
                    self.focused(AiAction::RegenerateTitle),
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_title(cx))),
            )
            .child(
                focusable_button(
                    "ai-title-discard",
                    IconName::CircleX.path(),
                    "Discard",
                    self.focused(AiAction::DiscardTitle),
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.discard_title(cx))),
            )
            .child(
                solid_button(
                    "ai-title-apply",
                    AppIcon::CircleCheck.path(),
                    "Apply to PR",
                    p.added_mark,
                    self.focused(AiAction::ApplyTitle),
                    self.ai.applying_title,
                    p,
                )
                .on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| this.apply_generated_title(cx)),
                ),
            );
        Some(
            generated_box("ai-title", "AI-GENERATED TITLE", buttons).child(
                card(p)
                    .py_2()
                    .text_size(px(TEXT_SM))
                    .font_weight(FontWeight::MEDIUM)
                    .child(generated),
            ),
        )
    }

    /// The description's progress, error, or preview (or editor) with its four buttons.
    pub(super) fn render_description_panel(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let description = &self.ai.description;
        if description.running {
            return Some(progress_line(
                "ai-description-progress",
                self.spinner(AiKind::Description),
                "Generating description...",
            ));
        }
        if let Some(error) = &description.error
            && description.result.is_none()
        {
            let retry = ai_button(
                "ai-description-retry",
                AppIcon::RefreshCw.path(),
                "Retry",
                p,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_description(cx)));
            return Some(error_line("ai-description-error", error.clone(), retry, p));
        }
        description.result.as_ref()?;
        let editing = self.ai.editing_description;
        let busy = self.ai.applying_description;
        let purple = purple();
        let edit =
            ai_button(
                "ai-description-edit",
                if editing {
                    IconName::Eye.path()
                } else {
                    AppIcon::PenLine.path()
                },
                if editing { "Preview" } else { "Edit" },
                p,
            )
            .when(editing, |el| {
                el.border_color(purple.opacity(0.4))
                    .bg(purple.opacity(0.1))
                    .text_color(purple)
            })
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.toggle_description_edit(window, cx)
            }));
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .child(
                focusable_button(
                    "ai-description-regenerate",
                    AppIcon::RefreshCw.path(),
                    "Regenerate",
                    self.focused(AiAction::RegenerateDescription),
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_description(cx))),
            )
            .child(
                focusable_button(
                    "ai-description-discard",
                    IconName::CircleX.path(),
                    "Discard",
                    self.focused(AiAction::DiscardDescription),
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.discard_description(cx))),
            )
            .child(
                solid_button(
                    "ai-description-apply",
                    AppIcon::CircleCheck.path(),
                    "Apply to PR",
                    p.added_mark,
                    self.focused(AiAction::ApplyDescription),
                    busy,
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.apply_generated_description(false, cx)
                })),
            )
            .child(
                solid_button(
                    "ai-description-apply-keep",
                    IconName::Plus.path(),
                    "Apply to PR (Keep Current)",
                    p.info,
                    self.focused(AiAction::ApplyDescriptionKeepCurrent),
                    busy,
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.apply_generated_description(true, cx)
                })),
            );
        let body = if editing {
            div()
                .debug_selector(|| "ai-description-editor".into())
                .child(Input::new(&self.ai.description_input))
                .into_any_element()
        } else {
            card(p)
                .child(markdown::render_markdown(
                    self.ai
                        .description_md
                        .as_ref()
                        .unwrap_or(&Markdown::default()),
                    "ai-description-md",
                    window,
                    cx,
                ))
                .into_any_element()
        };
        Some(
            generated_box(
                "ai-description",
                "AI-GENERATED PREVIEW",
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(edit)
                    .child(buttons),
            )
            .child(body),
        )
    }

    /// The AI tab's review panel (`AIReviewPanel`): gate, idle, reviewing, error, result.
    pub(super) fn render_review_panel(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(gate) = tool_gate(self, AppIcon::Sparkles.path(), "AI reviews", p) {
            return gate.into_any_element();
        }
        let review = &self.ai.review;
        let purple = purple();
        if review.running {
            let started = self.ai.review_started.map(|at| {
                format!(
                    "Started {} ({}). It keeps running if you leave this page.",
                    at.format("%H:%M"),
                    running_for(at, chrono::Local::now())
                )
            });
            return centred_panel("ai-review-running", p)
                .children(self.spinner(AiKind::Review))
                .child(panel_text(
                    "Reviewing...",
                    "AI is analyzing the PR diff. This may take a few minutes.",
                    p,
                ))
                .when_some(started, |el, started| {
                    el.child(
                        div()
                            .debug_selector(|| "ai-review-started".into())
                            .text_size(px(TEXT_XS))
                            .text_color(p.muted)
                            .child(started),
                    )
                })
                .child(
                    ai_button("ai-review-cancel", IconName::CircleX.path(), "Cancel", p).on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.cancel_ai(AiKind::Review, cx)
                        }),
                    ),
                )
                .into_any_element();
        }
        if let Some(error) = &review.error {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(failure_box(format!("Review failed: {error}"), p))
                .child(
                    self.enter_hint(
                        AiKind::Review,
                        start_button("ai-review-retry", AppIcon::Sparkles.path(), "Retry"),
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_review(cx))),
                )
                .into_any_element();
        }
        let Some(data) = review.result.clone() else {
            return centred_panel("ai-review-idle", p)
                .border_dashed()
                .child(icon(AppIcon::Sparkles.path(), 32.).text_color(purple.opacity(0.6)))
                .child(panel_text(
                    "AI Code Review",
                    "Run an AI-powered review of this pull request's diff.",
                    p,
                ))
                .child(
                    self.enter_hint(
                        AiKind::Review,
                        start_button("ai-review-start", AppIcon::Sparkles.path(), "Start Review"),
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_review(cx))),
                )
                .into_any_element();
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(AppIcon::Sparkles.path(), 14.).text_color(purple))
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("AI Review"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(meta_row(
                        data.cost,
                        data.duration,
                        Some(&data.created_at),
                        p,
                    ))
                    .child(
                        self.enter_hint(
                            AiKind::Review,
                            ai_button("ai-review-rerun", AppIcon::RefreshCw.path(), "Re-run", p),
                            p,
                        )
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.generate_review(cx)),
                        ),
                    )
                    .child(
                        ai_button("ai-review-delete", AppIcon::Trash2.path(), "Delete", p)
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.delete_review(cx)),
                            ),
                    ),
            );
        let body = match data.structured() {
            Some(structured) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(card(p).child(markdown::render_markdown(
                    &data.summary,
                    "ai-review-summary",
                    window,
                    cx,
                )))
                // Counts with the diff filter, then the findings, above the file cohorts.
                .children(self.render_findings_summary(p, cx))
                .child(self.render_findings_list(structured, p, cx))
                .children(self.render_cohorts(structured, p, cx))
                .into_any_element(),
            None => card(p)
                .debug_selector(|| "ai-review-markdown".into())
                .child(markdown::render_markdown(
                    &data.summary,
                    "ai-review-md",
                    window,
                    cx,
                ))
                .into_any_element(),
        };
        div()
            .debug_selector(|| "ai-review-result".into())
            .flex()
            .flex_col()
            .gap_3()
            .child(header)
            .child(body)
            .into_any_element()
    }
}

fn generated_box(selector: &'static str, label: &'static str, buttons: impl IntoElement) -> Div {
    let purple = purple();
    div()
        .debug_selector(move || selector.to_string())
        .flex()
        .flex_col()
        .gap_2()
        .rounded_lg()
        .border_2()
        .border_color(purple.opacity(0.4))
        .bg(purple.opacity(0.05))
        .p_3()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(purple)
                        .child(label),
                )
                .child(buttons),
        )
}

fn centred_panel(selector: &'static str, p: Palette) -> Div {
    div()
        .debug_selector(move || selector.to_string())
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .py_8()
}

/// "just now" or "running for 12 min".
pub(super) fn running_for(
    started: DateTime<chrono::Local>,
    now: DateTime<chrono::Local>,
) -> String {
    match (now - started).num_minutes() {
        ..=0 => "just now".into(),
        minutes => format!("running for {minutes} min"),
    }
}

fn panel_text(title: &'static str, detail: &'static str, p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .text_size(px(TEXT_SM))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .mt_1()
                .text_size(px(TEXT_XS))
                .text_color(p.muted)
                .child(detail),
        )
}

/// The purple primary button (`bg-purple-600 text-white`).
fn start_button(id: &'static str, glyph: SharedString, label: &'static str) -> Stateful<Div> {
    let purple = purple();
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_md()
        .bg(purple)
        .px_4()
        .py_2()
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(gpui::white())
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .child(icon(glyph, 14.))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_costs() {
        assert_eq!(format_duration(0.), None);
        assert_eq!(format_duration(42.4).as_deref(), Some("42s"));
        assert_eq!(format_duration(125.).as_deref(), Some("2m 5s"));
        assert_eq!(format_cost(0.), None);
        assert_eq!(format_cost(0.01234).as_deref(), Some("$0.0123"));
    }
}
