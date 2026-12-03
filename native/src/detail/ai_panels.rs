//! The AI features of the detail page (`PRDetailPage.tsx`'s AI state, `AIReviewPanel.tsx`,
//! `CodeTourPanel.tsx` and `CodeTourSidebar.tsx`): the summary, title and description
//! generation panels, the AI review, and the code tour.
//!
//! Each `start_*` on the [`AiBackend`] (the core's `WorkspaceService`) takes a callback that
//! runs on a worker thread. Here every start binds its callback to this page's node ID and a
//! generation number per task kind and forwards events over a channel to the page, which
//! drops events for another PR or for a request since superseded. A cancelled run's own error
//! still lands, as on the web page. The web page listened to global Wails events, so another
//! PR's events could land on it.
//!
//! Generation is offered as the web page offered it: title and description only with a
//! tracked local clone and both `gh` and `codex` installed; the review when `gh` and `codex`
//! are installed (a missing clone then fails with the core's error, as a toast).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    AnyElement, AppContext, ClickEvent, Context, Div, Entity, FontWeight, Hsla, SharedString,
    Stateful, Task, Window, div, prelude::*, px, rgb,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{IconName, IconNamed};
use review_deck_core::ai::{
    AiEvent, AiReview, AiReviewResult, AiSummaryResult, CODEX_INSTALL_URL, CodeTourResult,
    WorkspaceService,
};
use review_deck_core::services::format::time_ago;
use serde_json::Value;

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
    Tour,
}

impl AiKind {
    pub const ALL: [Self; 5] = [
        Self::Review,
        Self::Summary,
        Self::Title,
        Self::Description,
        Self::Tour,
    ];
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
    fn cached_tour(&self, node_id: &str) -> Option<CodeTourResult>;
    fn delete_review(&self, node_id: &str) -> Result<(), String>;
    fn start(
        &self,
        kind: AiKind,
        request: &StartRequest,
        on_event: AiCallback,
    ) -> Result<(), String>;
    fn cancel(&self, kind: AiKind);
    fn apply_title(&self, owner: &str, repo: &str, number: i64, title: &str) -> Result<(), String>;
    fn apply_description(
        &self,
        owner: &str,
        repo: &str,
        number: i64,
        body: &str,
    ) -> Result<(), String>;
    fn append_tour(
        &self,
        owner: &str,
        repo: &str,
        number: i64,
        markdown: &str,
    ) -> Result<(), String>;
    fn set_tour_comment_id(&self, node_id: &str, comment_id: &str) -> Result<(), String>;
}

impl AiBackend for WorkspaceService {
    fn cached_review(&self, node_id: &str) -> Option<AiReviewResult> {
        self.get_ai_review(node_id).ok().flatten()
    }

    fn cached_summary(&self, node_id: &str) -> Option<AiSummaryResult> {
        self.get_ai_summary(node_id).ok().flatten()
    }

    fn cached_tour(&self, node_id: &str) -> Option<CodeTourResult> {
        self.get_code_tour(node_id).ok().flatten()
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
            AiKind::Tour => self.start_code_tour(o, n, num, id, on_event),
        }
        .map_err(|e| e.to_string())
    }

    fn cancel(&self, kind: AiKind) {
        match kind {
            AiKind::Review => self.cancel_ai_review(),
            AiKind::Summary => self.cancel_ai_summary(),
            AiKind::Title => self.cancel_generate_title(),
            AiKind::Description => self.cancel_generate_description(),
            AiKind::Tour => self.cancel_code_tour(),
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

    fn append_tour(
        &self,
        owner: &str,
        repo: &str,
        number: i64,
        markdown: &str,
    ) -> Result<(), String> {
        self.append_code_tour_to_description(owner, repo, number, markdown)
            .map_err(|e| e.to_string())
    }

    fn set_tour_comment_id(&self, node_id: &str, comment_id: &str) -> Result<(), String> {
        self.set_code_tour_comment_id(node_id, comment_id)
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

/// `CodeTourStep` in `types/codeTour.ts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TourStep {
    pub title: String,
    pub description: String,
    pub file: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub change_type: Option<String>,
}

/// `CodeTourData`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeTour {
    pub title: String,
    pub summary: Option<String>,
    pub steps: Vec<TourStep>,
}

impl CodeTour {
    /// `JSON.parse(tour) as CodeTourData`: an object with a `steps` array.
    pub fn parse(json: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(json).ok()?;
        let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
        let line = |v: &Value, key: &str| {
            v[key]
                .as_u64()
                .filter(|n| *n > 0)
                .and_then(|n| u32::try_from(n).ok())
        };
        let steps = v["steps"]
            .as_array()?
            .iter()
            .map(|s| TourStep {
                title: text(s, "title"),
                description: text(s, "description"),
                file: text(s, "file"),
                start_line: line(s, "startLine"),
                end_line: line(s, "endLine"),
                change_type: s["changeType"]
                    .as_str()
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned),
            })
            .collect();
        Some(Self {
            title: text(&v, "title"),
            summary: v["summary"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            steps,
        })
    }
}

/// A tour with its metadata and parsed markdown.
#[derive(Clone)]
pub struct TourData {
    pub tour: CodeTour,
    pub cost: f64,
    /// Seconds.
    pub duration: f64,
    pub summary: Option<Markdown>,
    pub steps: Vec<Markdown>,
}

impl TourData {
    fn new(tour: CodeTour, cost: f64, duration: f64) -> Self {
        Self {
            summary: tour.summary.as_deref().map(Markdown::parse),
            steps: tour
                .steps
                .iter()
                .map(|s| Markdown::parse(&s.description))
                .collect(),
            tour,
            cost,
            duration,
        }
    }
}

/// `githubBlobUrl`.
pub fn github_blob_url(
    owner: &str,
    repo: &str,
    sha: &str,
    path: &str,
    start: Option<u32>,
    end: Option<u32>,
) -> String {
    let mut url = format!("https://github.com/{owner}/{repo}/blob/{sha}/{path}");
    if let Some(start) = start {
        url.push_str(&format!("#L{start}"));
        if let Some(end) = end.filter(|e| *e != start) {
            url.push_str(&format!("-L{end}"));
        }
    }
    url
}

/// `tourToMarkdown`: the tour as a PR comment or description block.
pub fn tour_to_markdown(tour: &CodeTour, owner: &str, repo: &str, sha: &str) -> String {
    let mut lines: Vec<String> = vec![format!("## 🗺️ Code Tour: {}", tour.title), String::new()];
    if let Some(summary) = &tour.summary {
        lines.push(summary.clone());
        lines.push(String::new());
    }
    let can_link = !owner.is_empty() && !repo.is_empty() && !sha.is_empty();
    let count = tour.steps.len();
    for (i, step) in tour.steps.iter().enumerate() {
        lines.push(format!("### Step {}: {}", i + 1, step.title));
        lines.push(String::new());
        lines.push(step.description.clone());
        if !step.file.is_empty() {
            lines.push(String::new());
            if can_link {
                lines.push(github_blob_url(
                    owner,
                    repo,
                    sha,
                    &step.file,
                    step.start_line,
                    step.end_line,
                ));
            } else {
                lines.push(format!("📄 `{}`", step.file));
            }
        }
        lines.push(String::new());
        if i + 1 < count {
            lines.push("---".into());
            lines.push(String::new());
        }
    }
    lines.join("\n")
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
    /// The AI review and code tour panels.
    Ai,
}

/// One task kind's request counter, shared with the worker that starts it, and the lock that
/// orders a start against a cancel: a start whose request was cancelled (or superseded)
/// before it reached the workspace is skipped, so no Codex run is orphaned.
#[derive(Default)]
pub struct AiSlot {
    generation: AtomicU64,
    /// The generation last cancelled; a start of it not yet sent is skipped.
    cancelled: AtomicU64,
    start: Mutex<()>,
}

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
    pub tour: TaskState<TourData>,
    /// The PR comment hosting the tour (`tourCommentNodeId`).
    pub tour_comment_id: String,
    pub applying_title: bool,
    pub applying_description: bool,
    /// The description's Edit mode, and whether it was ever edited (`editableDesc`).
    pub editing_description: bool,
    pub(super) description_edited: bool,
    pub description_input: Entity<InputState>,
    /// `focusedAction`: the j/k-focused title or description button.
    pub focused_action: Option<usize>,
    pub posting_tour: bool,
    pub tour_posted: bool,
    pub tour_post_error: Option<String>,
    pub updating_description: bool,
    pub description_updated: bool,
    pub description_update_error: Option<String>,
    pub(super) step_expansion: HashMap<usize, super::tour_snippet::StepExpansion>,
    /// The comment form opened from a tour step: the step, path and line.
    pub(super) tour_composer: Option<(usize, String, u32)>,
    /// Head file contents for step snippets, by path; `None` while loading.
    pub(super) step_content: HashMap<String, Option<Vec<String>>>,
    pub(super) view: WalkthroughView,
    last_section: Option<Section>,
    /// Key 7 (the web page's Code Tour tab): the tour is scrolled to and Enter starts it.
    pub(super) tour_focus: bool,
    pub(super) spinners: HashMap<AiKind, Entity<ActivityIndicator>>,
    /// Findings state, kept with the rest of the AI UI.
    pub(super) findings: super::findings::FindingsUi,
    /// The new-file lines a suggestion replaces, per finding, with the patch they came from.
    pub(super) old_lines: RefCell<HashMap<usize, OldLines>>,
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
            tour: TaskState::default(),
            tour_comment_id: String::new(),
            applying_title: false,
            applying_description: false,
            editing_description: false,
            description_edited: false,
            description_input,
            focused_action: None,
            posting_tour: false,
            tour_posted: false,
            tour_post_error: None,
            updating_description: false,
            description_updated: false,
            description_update_error: None,
            step_expansion: HashMap::new(),
            tour_composer: None,
            step_content: HashMap::new(),
            view: WalkthroughView::Overview,
            last_section: None,
            tour_focus: false,
            spinners,
            findings: Default::default(),
            old_lines: RefCell::new(HashMap::new()),
            _pump: pump,
        }
    }

    pub fn generation(&self, kind: AiKind) -> u64 {
        self.slots[&kind].generation.load(Ordering::SeqCst)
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
            AiKind::Tour => self.tour.running,
        }
    }

    fn set_running(&mut self, kind: AiKind, running: bool) {
        match kind {
            AiKind::Review => self.review.running = running,
            AiKind::Summary => self.summary.running = running,
            AiKind::Title => self.title.running = running,
            AiKind::Description => self.description.running = running,
            AiKind::Tour => self.tour.running = running,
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
            AiKind::Tour => {
                self.tour.begin();
                self.step_expansion.clear();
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

    /// The cached review, summary and tour (`GetAIReview`, `GetAISummary`, `GetCodeTour`).
    /// A task started meanwhile wins over the cache.
    pub(super) fn load_ai_cache(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.ai.backend.clone() else {
            return;
        };
        let node = self.node_id.clone();
        let since: Vec<(AiKind, u64)> = [AiKind::Review, AiKind::Summary, AiKind::Tour]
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
                (
                    review,
                    backend.cached_summary(&node),
                    backend.cached_tour(&node),
                )
            },
            move |this, (review, summary, tour), cx| {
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
                if fresh(this, AiKind::Tour) {
                    match tour {
                        Some(cached) if !cached.tour.is_empty() => {
                            if let Some(parsed) = CodeTour::parse(&cached.tour) {
                                this.ai.tour.result =
                                    Some(TourData::new(parsed, cached.cost, cached.duration));
                                this.ai.tour_comment_id = cached.comment_node_id;
                            }
                        }
                        _ => this.ai.tour_comment_id.clear(),
                    }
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
                // Saved before the event: the lists' indicators can show it.
                self.state
                    .update(cx, |state, cx| state.ai_reviews_changed(cx));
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
            AiEvent::TourStarted { .. } => ai.begin(AiKind::Tour),
            AiEvent::TourResult {
                tour,
                cost,
                duration_ms,
                comment_node_id,
                ..
            } => match CodeTour::parse(&tour) {
                Some(parsed) => {
                    ai.tour
                        .succeed(TourData::new(parsed, cost, duration_ms as f64 / 1000.));
                    ai.tour_comment_id = comment_node_id;
                }
                None => ai.tour.fail("Failed to parse tour response".into()),
            },
            AiEvent::TourError { error } => ai.tour.fail(error),
        }
        self.sync_spinners(cx);
        if review_changed {
            self.sync_blocks(cx);
        }
        cx.notify();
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
    /// `handleStartAIReview` did; the tour keeps its row so a re-post updates the comment.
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
        let tx = self.ai.tx.clone();
        let node = self.node_id.clone();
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
    /// the web page. A cancelled tour stops silently, so its panel is idle. The generation
    /// is kept so that error is not dropped; a newer start still drops it.
    pub fn cancel_ai(&mut self, kind: AiKind, cx: &mut Context<Self>) {
        if let Some(backend) = &self.ai.backend {
            let slot = self.ai.slots[&kind].clone();
            slot.cancelled
                .store(slot.generation.load(Ordering::SeqCst), Ordering::SeqCst);
            // After a start in flight reached the workspace, or before it checks the flag.
            let _started = slot.start.lock().unwrap_or_else(|e| e.into_inner());
            backend.cancel(kind);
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
    /// `onOpen`), else the code tour when there is none (the Code Tour tab's), else a re-run
    /// of the review. The button it presses shows a `↵` hint.
    pub fn ai_enter_target(&self) -> Option<AiKind> {
        if !self.ai_tools_ready() {
            return None;
        }
        let (review, tour) = (&self.ai.review, &self.ai.tour);
        if self.ai.tour_focus {
            // The Code Tour tab's `onOpen`: start (or regenerate) unless one is running.
            return (!tour.running && self.can_generate()).then_some(AiKind::Tour);
        }
        if review.result.is_none() && !review.running {
            Some(AiKind::Review)
        } else if tour.result.is_none() && !tour.running && self.can_generate() {
            Some(AiKind::Tour)
        } else if review.result.is_some() && !review.running {
            Some(AiKind::Review)
        } else {
            None
        }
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

    /// Key 7: the AI section with the code tour at the top (its first row follows the
    /// review panel's).
    pub fn focus_tour(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_section(Section::Ai, window, cx);
        self.ai.tour_focus = true;
        self.walkthrough_scroll.scroll_to_top_of_item(1);
        cx.notify();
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

    // ---- Code tour ------------------------------------------------------------------------

    pub fn generate_tour(&mut self, cx: &mut Context<Self>) {
        self.start_ai(AiKind::Tour, cx);
    }

    fn tour_markdown(&self) -> Option<String> {
        let tour = &self.ai.tour.result.as_ref()?.tour;
        let pr = self.pr.as_ref()?;
        Some(tour_to_markdown(
            tour,
            &pr.repo_owner,
            &pr.repo_name,
            &pr.head_ref_oid,
        ))
    }

    /// `handlePostToPR`: updates the tracked comment, or posts one and records its ID.
    pub fn post_tour(&mut self, cx: &mut Context<Self>) {
        let Some(markdown) = self.tour_markdown() else {
            return;
        };
        if self.ai.posting_tour || self.ai.tour_posted {
            return;
        }
        let backend = self.ai.backend.clone();
        let node = self.node_id.clone();
        let existing = self.ai.tour_comment_id.clone();
        self.ai.posting_tour = true;
        self.ai.tour_post_error = None;
        self.spawn_action(
            move |core| {
                let prs = core.pull_requests();
                if !existing.is_empty() {
                    return prs
                        .update_pr_comment(&existing, &markdown)
                        .map(|_| existing)
                        .map_err(|e| e.to_string());
                }
                let id = prs
                    .add_pr_comment(&node, &markdown)
                    .map_err(|e| e.to_string())?;
                if !id.is_empty()
                    && let Some(backend) = backend
                {
                    let _ = backend.set_tour_comment_id(&node, &id);
                }
                Ok(id)
            },
            |this, result, cx| {
                this.ai.posting_tour = false;
                match result {
                    Ok(id) => {
                        if !id.is_empty() {
                            this.ai.tour_comment_id = id;
                        }
                        this.ai.tour_posted = true;
                        this.flash(|ai| &mut ai.tour_posted, cx);
                    }
                    Err(error) => this.ai.tour_post_error = Some(error),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `handleUpdateDescription`: `AppendCodeTourToDescription`, then a refresh.
    pub fn append_tour_to_description(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(request)) = (self.ai.backend.clone(), self.start_request()) else {
            return;
        };
        let Some(markdown) = self.tour_markdown() else {
            return;
        };
        if self.ai.updating_description || self.ai.description_updated || request.number == 0 {
            return;
        }
        self.ai.updating_description = true;
        self.ai.description_update_error = None;
        self.spawn_action(
            move |_| backend.append_tour(&request.owner, &request.repo, request.number, &markdown),
            |this, result, cx| {
                this.ai.updating_description = false;
                match result {
                    Ok(()) => {
                        this.ai.description_updated = true;
                        this.flash(|ai| &mut ai.description_updated, cx);
                        this.refresh(cx);
                    }
                    Err(error) => this.ai.description_update_error = Some(error),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Clears a "Posted"/"Updated" flag after three seconds.
    fn flash(&self, flag: fn(&mut AiUi) -> &mut bool, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            this.update(cx, |this, cx| {
                *flag(&mut this.ai) = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Jumps the diff to a line range (a tour step's or a finding's).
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

/// The red failure box of the review and tour panels.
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
            return centred_panel("ai-review-running", p)
                .children(self.spinner(AiKind::Review))
                .child(panel_text(
                    "Reviewing...",
                    "AI is analyzing the PR diff. This may take a few minutes.",
                    p,
                ))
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
                // Counts with the diff filter, and the file cohorts, above the findings.
                .children(self.render_findings_summary(p, cx))
                .children(self.render_cohorts(structured, p, cx))
                .child(self.render_findings_list(structured, p, cx))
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

    /// The code tour's panel parts as separate rows, so the step list can scroll to a step:
    /// the header (or the gate / idle / progress / error), then the summary, then each step.
    pub(super) fn render_tour_rows(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if let Some(gate) = tool_gate(self, IconName::Map.path(), "code tours", p) {
            return vec![gate.into_any_element()];
        }
        let tour = &self.ai.tour;
        let purple = purple();
        if tour.running {
            return vec![
                centred_panel("ai-tour-running", p)
                    .children(self.spinner(AiKind::Tour))
                    .child(panel_text(
                        "Generating tour...",
                        "AI is creating a guided walkthrough. This may take a few minutes.",
                        p,
                    ))
                    .child(
                        ai_button("ai-tour-cancel", IconName::CircleX.path(), "Cancel", p)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.cancel_ai(AiKind::Tour, cx)
                            })),
                    )
                    .into_any_element(),
            ];
        }
        if let Some(error) = &tour.error {
            return vec![
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(failure_box(format!("Tour generation failed: {error}"), p))
                    .child(
                        self.enter_hint(
                            AiKind::Tour,
                            start_button("ai-tour-retry", IconName::Map.path(), "Retry"),
                            p,
                        )
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.generate_tour(cx)),
                        ),
                    )
                    .into_any_element(),
            ];
        }
        let Some(data) = tour.result.clone() else {
            return vec![
                centred_panel("ai-tour-idle", p)
                    .border_dashed()
                    .child(icon(IconName::Map.path(), 32.).text_color(purple.opacity(0.6)))
                    .child(panel_text(
                        "Code Tour",
                        "Generate an AI-guided walkthrough of this pull request.",
                        p,
                    ))
                    .child(
                        self.enter_hint(
                            AiKind::Tour,
                            start_button(
                                "ai-tour-start",
                                IconName::Map.path(),
                                "Generate Code Tour",
                            ),
                            p,
                        )
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.generate_tour(cx)),
                        ),
                    )
                    .into_any_element(),
            ];
        };
        let existing = !self.ai.tour_comment_id.is_empty();
        let posting = self.ai.posting_tour;
        let posted = self.ai.tour_posted;
        let post = ai_button(
            "ai-tour-post",
            if posting {
                IconName::LoaderCircle.path()
            } else if posted {
                IconName::Check.path()
            } else {
                AppIcon::Send.path()
            },
            match (posted, existing) {
                (true, true) => "Updated",
                (true, false) => "Posted",
                (false, true) => "Update comment",
                (false, false) => "Post to PR",
            },
            p,
        )
        .when(posting || posted, |el| el.opacity(0.5))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.post_tour(cx)));
        let updating = self.ai.updating_description;
        let updated = self.ai.description_updated;
        let describe = ai_button(
            "ai-tour-describe",
            if updating {
                IconName::LoaderCircle.path()
            } else if updated {
                IconName::Check.path()
            } else {
                AppIcon::FileText.path()
            },
            if updated {
                "Updated"
            } else {
                "Update description"
            },
            p,
        )
        .when(updating || updated, |el| el.opacity(0.5))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.append_tour_to_description(cx)));
        let mut header = div()
            .debug_selector(|| "ai-tour-header".into())
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Map.path(), 14.).text_color(purple))
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(data.tour.title.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(meta_row(data.cost, data.duration, None, p))
                            .child(post)
                            .child(describe),
                    ),
            );
        if let Some(error) = &self.ai.tour_post_error {
            header = header.child(failure_box(format!("Failed to post to PR: {error}"), p));
        }
        if let Some(error) = &self.ai.description_update_error {
            header = header.child(failure_box(
                format!("Failed to update description: {error}"),
                p,
            ));
        }
        let mut rows = vec![header.into_any_element()];
        if let Some(summary) = &data.summary {
            rows.push(
                card(p)
                    .child(markdown::render_markdown(
                        summary,
                        "ai-tour-summary",
                        window,
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        let count = data.tour.steps.len();
        for (index, step) in data.tour.steps.iter().enumerate() {
            rows.push(
                self.render_tour_step(
                    index,
                    step,
                    &data.steps[index],
                    index + 1 < count,
                    p,
                    window,
                    cx,
                )
                .into_any_element(),
            );
        }
        rows
    }

    /// How many rows [`Self::render_tour_rows`] puts before the first step.
    pub(super) fn tour_rows_before_steps(&self) -> usize {
        match &self.ai.tour.result {
            Some(data) if !self.ai.tour.running && self.ai.tour.error.is_none() => {
                1 + usize::from(data.summary.is_some())
            }
            _ => 1,
        }
    }

    /// The walkthrough list row of tour step `step`: the review panel row (which carries
    /// the separator), then the tour rows before the steps.
    pub(super) fn tour_step_row(&self, step: usize) -> usize {
        1 + self.tour_rows_before_steps() + step
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tour_step(
        &self,
        index: usize,
        step: &TourStep,
        description: &Markdown,
        separator: bool,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let purple = purple();
        let mut section = div()
            .debug_selector(move || format!("tour-step-{index}"))
            .flex()
            .flex_col()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(22.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(purple)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(TEXT_XS))
                            .text_color(gpui::white())
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(step.title.clone()),
                    ),
            );
        if !step.file.is_empty() {
            let file = step.file.clone();
            let line = step.start_line;
            let mut badges = div().flex().items_center().gap_2().child(
                div()
                    .id(SharedString::from(format!("tour-step-file-{index}")))
                    .rounded_sm()
                    .bg(p.raised)
                    .px_2()
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(TEXT_XS))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(p.accent))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let path = this.step_file(index).unwrap_or_else(|| file.clone());
                        this.reveal_in_diff(&path, line, window, cx)
                    }))
                    .child(step.file.clone()),
            );
            if let (Some(start), Some(end)) = (step.start_line, step.end_line) {
                badges = badges.child(
                    div()
                        .text_size(px(TEXT_XS))
                        .text_color(p.muted)
                        .child(format!("L{start}\u{2013}{end}")),
                );
            }
            if let Some(change) = &step.change_type {
                let (bg, fg) = match change.as_str() {
                    "added" => (p.added_mark.opacity(0.15), p.added),
                    "removed" => (p.deleted_mark.opacity(0.15), p.deleted),
                    "modified" => (p.warning_mark.opacity(0.15), p.warning_mark),
                    _ => (p.raised, p.muted),
                };
                badges = badges.child(
                    div()
                        .rounded_full()
                        .px_2()
                        .bg(bg)
                        .text_color(fg)
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .child(change.clone()),
                );
            }
            section = section.child(badges);
        }
        section = section.child(card(p).child(markdown::render_markdown(
            description,
            SharedString::from(format!("tour-step-md-{index}")),
            window,
            cx,
        )));
        if let (Some(start), Some(end)) = (step.start_line, step.end_line)
            && let Some(snippet) = self.render_step_snippet(index, start, end, p, window, cx)
        {
            section = section.child(snippet);
        }
        if separator {
            section = section.child(div().mt_2().border_b_1().border_color(p.border));
        }
        section
    }

    /// `CodeTourSidebar`: the tour's title, metadata, step list and Re-generate.
    pub(super) fn render_tour_sidebar(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let data = self.ai.tour.result.as_ref()?;
        if self.ai.tour.running {
            return None;
        }
        let purple = purple();
        let offset = self.tour_step_row(0);
        let steps = data.tour.steps.iter().enumerate().map(|(index, step)| {
            div()
                .id(SharedString::from(format!("tour-sidebar-step-{index}")))
                .debug_selector(move || format!("tour-sidebar-step-{index}"))
                .flex()
                .items_start()
                .gap_2()
                .rounded_md()
                .px_2()
                .py(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(p.raised))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    // `scrollIntoView({ block: "start" })`.
                    this.walkthrough_scroll
                        .scroll_to_top_of_item(offset + index);
                    cx.notify();
                }))
                .child(
                    div()
                        .mt(px(1.))
                        .size(px(16.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(p.raised)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.))
                        .text_color(p.muted)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TEXT_XS))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(step.title.clone()),
                        )
                        .when(!step.file.is_empty(), |el| {
                            el.child(
                                div()
                                    .truncate()
                                    .font_family(CODE_FONT_FAMILY)
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child(step.file.clone()),
                            )
                        }),
                )
        });
        Some(
            card(p)
                .debug_selector(|| "tour-sidebar".into())
                .p(px(10.))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon(IconName::Map.path(), 14.).text_color(purple))
                        .child(
                            div()
                                .text_size(px(TEXT_XS))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.muted)
                                .child("CODE TOUR"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .child(data.tour.title.clone()),
                )
                .child(meta_row(data.cost, data.duration, None, p))
                .child(div().flex().flex_col().gap_1().children(steps))
                .child(
                    ai_button(
                        "tour-regenerate",
                        AppIcon::RefreshCw.path(),
                        "Re-generate",
                        p,
                    )
                    .justify_center()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.generate_tour(cx))),
                ),
        )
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
    fn tour_parses_and_converts_to_markdown() {
        let tour = CodeTour::parse(
            r#"{"title":"Add retries","summary":"Why.","steps":[
                {"title":"Loop","description":"Bounded.","file":"src/a.rs","startLine":3,"endLine":9,"changeType":"added"},
                {"title":"Shape","description":"Cross-cutting.","file":""}]}"#,
        )
        .unwrap();
        assert_eq!(tour.steps[0].start_line, Some(3));
        assert_eq!(tour.steps[1].change_type, None);
        assert_eq!(
            tour_to_markdown(&tour, "acme", "app", "abc"),
            "## 🗺️ Code Tour: Add retries\n\nWhy.\n\n### Step 1: Loop\n\nBounded.\n\nhttps://github.com/acme/app/blob/abc/src/a.rs#L3-L9\n\n---\n\n### Step 2: Shape\n\nCross-cutting.\n"
        );
        assert!(tour_to_markdown(&tour, "", "app", "abc").contains("📄 `src/a.rs`"));
        assert!(CodeTour::parse("{}").is_none());
        assert!(CodeTour::parse("not json").is_none());
    }

    #[test]
    fn blob_url_single_line() {
        assert_eq!(
            github_blob_url("o", "r", "s", "f.rs", Some(4), Some(4)),
            "https://github.com/o/r/blob/s/f.rs#L4"
        );
        assert_eq!(
            github_blob_url("o", "r", "s", "f.rs", None, None),
            "https://github.com/o/r/blob/s/f.rs"
        );
    }

    #[test]
    fn durations_and_costs() {
        assert_eq!(format_duration(0.), None);
        assert_eq!(format_duration(42.4).as_deref(), Some("42s"));
        assert_eq!(format_duration(125.).as_deref(), Some("2m 5s"));
        assert_eq!(format_cost(0.), None);
        assert_eq!(format_cost(0.01234).as_deref(), Some("$0.0123"));
    }
}
