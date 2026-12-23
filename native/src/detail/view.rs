//! The pull request detail screen (`PRDetailPage.tsx`): a header, the centre tabs
//! (Walkthrough, Files with the tree beside the diff, Conversation, AI review), and a right
//! rail with reviewers, checks, labels, flags, commits and the review actions.
//!
//! The PR renders at once from the loaded lists (`useFindPR`), then refreshes from GitHub on
//! open and every `pr_refresh_interval_seconds`. A manual refresh reloads checks, commits,
//! files and comments, as the page reset its lazy tabs; a periodic one reloads only the checks
//! unless the PR's `updatedAt` or head moved. Every request carries a generation number per
//! kind, so a slow response never overwrites a newer one.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, KeyBinding, ScrollHandle,
    Subscription, Task, Window, actions, div, point, prelude::*, px,
};
use gpui_component::input::InputState;
use review_deck_core::ai::{ToolAvailability, WorkspaceService};
use review_deck_core::github::models::{
    CheckRun, Label, PrComments, PrCommit, PrFile, PullRequest, Review, ReviewRequest,
};
use review_deck_core::services::flags::{self, FlagRule};
use review_deck_core::services::{Core, PrSizeThresholds, ReviewTemplate};

use super::assign::{LabelPicker, PickerEvent, ReviewerPicker};
use super::diff_pane::{ContextRequest, DiffPane, DiffPaneEvent};
use super::file_tree::{FileTree, TreeFile};
use super::resume::ResumeUi;
use super::threads::{ConversationView, ReviewUi};
use super::viewed::{MemoryViewedStore, PrViewedStore, ViewedStore};
use crate::activity::ActivityIndicator;
use crate::state::AppState;
use crate::ui::markdown::Markdown;
use crate::ui::toast::ToastKind;

pub(super) const KEY_CONTEXT: &str = "PrDetail";
/// Shift+J/K scroll step, as the web app's `scrollBy(0, 150)`.
const SCROLL_STEP: f32 = 150.;

actions!(
    pr_detail,
    [
        Approve,
        RequestChanges,
        Merge,
        AssignReviewer,
        AssignLabel,
        OpenInGitHub,
        Refresh,
        CopyPr,
        PreviousSection,
        NextSection,
        ScrollDown,
        ScrollUp,
        CloseOverlay,
        SubmitRequestChanges,
        SelectNext,
        SelectPrevious,
        SelectFirst,
        SelectLast,
        OpenSelected,
        FocusDescription,
        FocusChecks,
        FocusConversation,
        FocusFiles,
        FocusCommits,
        FocusAi,
        FocusActivity
    ]
);

pub fn bind_keys(cx: &mut App) {
    let detail = Some("PrDetail && !Input");
    cx.bind_keys([
        KeyBinding::new("shift-a", Approve, detail),
        KeyBinding::new("d", RequestChanges, detail),
        KeyBinding::new("m", Merge, detail),
        KeyBinding::new("a", AssignReviewer, detail),
        KeyBinding::new("b", AssignLabel, detail),
        KeyBinding::new("o", OpenInGitHub, detail),
        KeyBinding::new("shift-r", Refresh, detail),
        KeyBinding::new("c", CopyPr, detail),
        KeyBinding::new("h", PreviousSection, detail),
        KeyBinding::new("l", NextSection, detail),
        // The centre tabs in order on 1-4, then the rail's Checks and Commits.
        KeyBinding::new("1", FocusDescription, detail),
        KeyBinding::new("2", FocusFiles, detail),
        KeyBinding::new("3", FocusConversation, detail),
        KeyBinding::new("4", FocusAi, detail),
        KeyBinding::new("5", FocusChecks, detail),
        KeyBinding::new("6", FocusCommits, detail),
        KeyBinding::new("7", FocusActivity, detail),
        KeyBinding::new("shift-j", ScrollDown, detail),
        KeyBinding::new("shift-k", ScrollUp, detail),
        KeyBinding::new("j", SelectNext, detail),
        KeyBinding::new("k", SelectPrevious, detail),
        KeyBinding::new("g g", SelectFirst, detail),
        KeyBinding::new("shift-g", SelectLast, detail),
        KeyBinding::new("enter", OpenSelected, detail),
        KeyBinding::new("escape", CloseOverlay, detail),
        // The request-changes box: Escape closes it, Cmd+Enter submits (the textarea's
        // `onKeyDown`).
        KeyBinding::new("escape", CloseOverlay, Some("RequestChangesBox > Input")),
        KeyBinding::new(
            "secondary-enter",
            SubmitRequestChanges,
            Some("RequestChangesBox > Input"),
        ),
    ]);
}

/// Places to focus: `1`-`4` are the centre tabs, `5`/`6` the rail's Checks and Commits;
/// `h`/`l` cycle through them in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// The Walkthrough tab: AI summary, title and description panels, the PR description
    /// and reviews.
    Description,
    Checks,
    /// Comments; Task 14b replaces the placeholder with threads and the timeline.
    Conversation,
    Files,
    Commits,
    /// The AI review tab: the review's counts, cohorts and findings.
    Ai,
}

impl Section {
    /// `h`/`l` order: the centre tabs as shown, then the rail.
    pub const ALL: [Self; 6] = [
        Self::Description,
        Self::Files,
        Self::Conversation,
        Self::Ai,
        Self::Checks,
        Self::Commits,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
}

/// The centre column's tab, under the header: React's Description (with its AI panels),
/// AI Review, Files and Comments with Activity. Checks and Commits live in
/// the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CentreTab {
    Walkthrough,
    Ai,
    Files,
    Conversation,
}

impl CentreTab {
    pub const ALL: [CentreTab; 4] = [
        CentreTab::Walkthrough,
        CentreTab::Files,
        CentreTab::Conversation,
        CentreTab::Ai,
    ];

    /// The section the tab focuses.
    pub fn section(self) -> Section {
        match self {
            CentreTab::Walkthrough => Section::Description,
            CentreTab::Ai => Section::Ai,
            CentreTab::Files => Section::Files,
            CentreTab::Conversation => Section::Conversation,
        }
    }
}

/// A popover or dialog over the rail; one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Reviewers,
    Labels,
    RequestChanges,
}

/// One lazily loaded part of the page.
#[derive(Clone, Debug)]
pub struct Loaded<T> {
    pub value: Option<T>,
    pub loading: bool,
    pub error: Option<String>,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self {
            value: None,
            loading: false,
            error: None,
        }
    }
}

impl<T> Loaded<T> {
    fn start(&mut self) {
        self.loading = true;
    }

    fn finish(&mut self, result: Result<T, String>) {
        self.loading = false;
        match result {
            Ok(value) => {
                self.value = Some(value);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

fn share_files(previous: Option<&Arc<Vec<PrFile>>>, files: Vec<PrFile>) -> Arc<Vec<PrFile>> {
    previous
        .filter(|previous| previous.as_ref() == &files)
        .cloned()
        .unwrap_or_else(|| Arc::new(files))
}

/// The request kinds that carry generation numbers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Load {
    Pr,
    Checks,
    Commits,
    Files,
    SinceFiles,
    CheckpointFiles,
    Comments,
    Branch,
    Tools,
}

/// What a refresh reloads after the PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RefreshKind {
    /// Opening, `R` or an action: everything.
    Full,
    /// The timer: the checks, and the rest only when the PR changed.
    Poll,
}

type RefreshCompletion = Box<dyn FnOnce(&mut PrDetail, bool, &mut Context<PrDetail>)>;

/// The settings the page reads when it opens and before each refresh.
#[derive(Clone, Debug, Default)]
pub struct DetailSettings {
    pub thresholds: PrSizeThresholds,
    pub flag_rules: Vec<FlagRule>,
    pub filtered_review_users: Vec<String>,
    /// "Filtered Comment Users": their comments and threads are hidden.
    pub filtered_comment_users: Vec<String>,
    /// The templates the comment boxes insert (`TemplateDropdown`).
    pub review_templates: Vec<ReviewTemplate>,
    /// The first tracked org, whose members the reviewer picker lists.
    pub org: Option<String>,
    /// `source_base_path` is set, so files offer "Open in GoLand".
    pub editor: bool,
}

impl DetailSettings {
    fn read(core: &Core) -> Self {
        let settings = core.settings();
        Self {
            thresholds: settings.pr_size_thresholds(),
            flag_rules: core.flags().load_rules(""),
            filtered_review_users: settings.filtered_review_users(),
            filtered_comment_users: settings.filtered_comment_users(),
            review_templates: settings.review_templates(),
            org: settings
                .get_tracked_orgs()
                .unwrap_or_default()
                .into_iter()
                .next(),
            editor: !settings.source_base_path().is_empty(),
        }
    }
}

/// Approve, request changes, merge and ready-for-review progress (the `Detail*Button`
/// components' local state).
#[derive(Clone, Debug, Default)]
pub struct ActionState {
    pub approving: bool,
    /// Approved here. It stays set while the page is open, as the button's local state did;
    /// the refreshed reviews say so too.
    pub approved: bool,
    pub approve_error: Option<String>,
    pub requesting_changes: bool,
    pub request_error: Option<String>,
    pub merging: bool,
    pub merge_result: Option<String>,
    pub merge_error: Option<String>,
    pub marking_ready: bool,
    pub ready_error: Option<String>,
    /// The first click on Close arms it; the second closes the PR.
    pub close_armed: bool,
    pub closing: bool,
    pub close_error: Option<String>,
}

pub struct PrDetail {
    pub(super) state: Entity<AppState>,
    pub(super) core: Option<Arc<Core>>,
    pub(super) workspace: Option<Arc<WorkspaceService>>,
    pub(super) node_id: String,
    focus: FocusHandle,
    pub(super) pr: Option<Arc<PullRequest>>,
    /// Derived from `pr` when it changes: reviews without the filtered users, and flags.
    reviews: Vec<Review>,
    flag_reasons: Vec<String>,
    /// The first fetch failed and no list had the PR.
    pub(super) not_found: Option<String>,
    pub(super) refreshing: bool,
    /// What the refresh in flight reloads once the PR arrives.
    refresh_kind: RefreshKind,
    /// A refresh was asked for (after an action) while one was in flight; it runs next.
    refresh_again: bool,
    /// Reconcile against a refresh started after the write, not one already in flight.
    refresh_completions: Vec<RefreshCompletion>,
    pub(super) refresh_error: Option<String>,
    pub(super) last_refreshed: Option<DateTime<Utc>>,
    /// The details requested when the page opened have not been superseded by a refresh.
    opened: bool,
    pub(super) checks: Loaded<Vec<CheckRun>>,
    pub(super) commits: Loaded<Vec<PrCommit>>,
    pub(super) files: Loaded<Arc<Vec<PrFile>>>,
    files_head: Arc<str>,
    /// Raw comments and review threads, for the conversation and inline threads.
    pub(super) comments: Loaded<PrComments>,
    /// Threads, the comment composer, the pending review and the conversation's UI state.
    pub(super) review: ReviewUi,
    pub(super) since_last_review: bool,
    since_files: Option<Arc<Vec<PrFile>>>,
    pub(super) resume: ResumeUi,
    /// Attachment UUIDs whose signed URLs were asked for (`resolve_attachments`).
    pub(super) attachments_asked: std::collections::HashSet<String>,
    /// The files last handed to the tree and diff, so unchanged refreshes skip re-highlighting.
    pub(super) shown_files: Option<Arc<Vec<PrFile>>>,
    pub(super) tools: Option<ToolAvailability>,
    /// The tracked local clone of the PR's repo (`trackedRepo.localPath`).
    pub(super) local_path: Option<String>,
    pub(super) current_branch: Option<String>,
    pub(super) checking_out: bool,
    pub(super) settings: DetailSettings,
    pub(super) description: Option<(String, Markdown)>,
    /// Parsed review bodies by review ID.
    pub(super) review_bodies: HashMap<String, Markdown>,
    pub(super) section: Section,
    pub(super) centre: CentreTab,
    pub(super) tree: Entity<FileTree>,
    /// The tree width set by dragging its edge; `None` fits the file names.
    pub(super) tree_width: Option<f32>,
    pub(super) tree_width_save: Option<Task<()>>,
    pub(super) pane: Entity<DiffPane>,
    viewed: Option<Arc<PrViewedStore>>,
    pub(super) rail_scroll: ScrollHandle,
    pub(super) walkthrough_scroll: ScrollHandle,
    pub(super) conversation_scroll: ScrollHandle,
    pub(super) actions: ActionState,
    pub(super) stack: Entity<super::stack::ReviewStack>,
    pub(super) overlay: Option<Overlay>,
    /// The overlay a mouse-down outside just closed, so the click that follows on its own
    /// trigger leaves it closed instead of reopening it. Cleared on mouse-up.
    dismissed: Option<Overlay>,
    /// The highlighted row of the Checks or Commits section (`j`/`k`), in display order.
    pub(super) selected_row: Option<usize>,
    pub(super) request_input: Entity<InputState>,
    /// Clear the request-changes box when it next opens (after a submit).
    clear_request_input: bool,
    pub(super) reviewer_picker: Entity<ReviewerPicker>,
    pub(super) label_picker: Entity<LabelPicker>,
    pub(super) refresh_activity: Entity<ActivityIndicator>,
    /// The summary, title, description, review and findings.
    pub(super) ai: super::ai_panels::AiUi,
    generations: HashMap<Load, u64>,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for PrDetail {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.centre == CentreTab::Files && self.section == Section::Files {
            self.active_diff_pane().read(cx).focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }
}

impl PrDetail {
    pub fn new(
        state: Entity<AppState>,
        node_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (core, workspace, store_pr, centre) = {
            let app = state.read(cx);
            let routed_from_stack = app.review_stack.as_ref().is_some_and(|stack| {
                stack
                    .entries
                    .iter()
                    .any(|entry| entry.pr.node_id == node_id)
            });
            (
                app.core.clone(),
                app.workspace.clone(),
                app.find_pr(&node_id).cloned(),
                if routed_from_stack {
                    CentreTab::Files
                } else {
                    CentreTab::Walkthrough
                },
            )
        };
        let tree_width = core.as_deref().and_then(super::layout::saved_tree_width);
        let resume = core.as_deref().map_or_else(ResumeUi::default, |core| {
            ResumeUi::new(core, state.read(cx).viewer_login(), &node_id)
        });
        let viewed = core
            .as_ref()
            .map(|core| Arc::new(PrViewedStore::new(core.clone(), &node_id)));
        let store: Arc<dyn ViewedStore> = match &viewed {
            Some(viewed) => viewed.clone(),
            None => Arc::new(MemoryViewedStore::default()),
        };
        let tree = cx.new(|cx| FileTree::new(window, cx));
        let pane = cx.new(|cx| DiffPane::new(store, window, cx));
        let request_input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(4)
                .placeholder("What needs to change...")
        });
        let reviewer_picker = cx.new(|cx| ReviewerPicker::new(window, cx));
        let label_picker = cx.new(|cx| LabelPicker::new(window, cx));
        let stack = cx.new(|_| super::stack::ReviewStack::new(state.clone()));
        let subscriptions = vec![
            cx.observe(&stack, |_, _, cx| cx.notify()),
            cx.subscribe_in(&tree, window, |this, _, event, window, cx| {
                if this.resume_diff_pane().is_none() {
                    this.on_file_tree_event(event, window, cx);
                }
            }),
            cx.subscribe_in(&pane, window, |this, _, event, window, cx| {
                this.on_pane_event(event, window, cx)
            }),
            cx.subscribe_in(&reviewer_picker, window, Self::on_picker_event),
            cx.subscribe_in(&label_picker, window, Self::on_picker_event),
        ];
        let settings = core
            .as_deref()
            .map(DetailSettings::read)
            .unwrap_or_default();
        let ai = super::ai_panels::AiUi::new(
            workspace
                .clone()
                .map(|w| w as Arc<dyn super::ai_panels::AiBackend>),
            window,
            cx,
        );
        let mut this = Self {
            state,
            core,
            workspace,
            node_id,
            focus: cx.focus_handle(),
            pr: None,
            reviews: Vec::new(),
            flag_reasons: Vec::new(),
            not_found: None,
            refreshing: false,
            refresh_kind: RefreshKind::Full,
            refresh_again: false,
            refresh_completions: Vec::new(),
            refresh_error: None,
            last_refreshed: None,
            opened: true,
            checks: Loaded::default(),
            commits: Loaded::default(),
            files: Loaded::default(),
            files_head: Arc::from(""),
            comments: Loaded::default(),
            review: ReviewUi::new(window, cx),
            since_last_review: false,
            since_files: None,
            resume,
            attachments_asked: Default::default(),
            shown_files: None,
            tools: None,
            local_path: None,
            current_branch: None,
            checking_out: false,
            settings,
            description: None,
            review_bodies: HashMap::new(),
            section: centre.section(),
            centre,
            tree,
            tree_width,
            tree_width_save: None,
            pane,
            viewed,
            rail_scroll: ScrollHandle::new(),
            walkthrough_scroll: ScrollHandle::new(),
            conversation_scroll: ScrollHandle::new(),
            actions: ActionState::default(),
            stack,
            overlay: None,
            dismissed: None,
            selected_row: None,
            request_input,
            clear_request_input: false,
            reviewer_picker,
            label_picker,
            refresh_activity: cx.new(|_| ActivityIndicator::new()),
            ai,
            generations: HashMap::new(),
            _poll: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.attach_background_review(cx);
        if this.core.is_none() {
            return this;
        }
        this.resume_tab_changed(CentreTab::Walkthrough, cx);
        if let Some(pr) = store_pr {
            this.apply_pr(Arc::new(pr), false, cx);
        }
        this.refresh(cx);
        this.load_node_details(cx);
        if this.pr.is_some() {
            this.load_files(cx);
        }
        this.check_tools(cx);
        this.load_ai_cache(cx);
        this._poll = this.poll(cx);
        crate::views::chrome::tick_every_30s(cx);
        this
    }

    // ---- Accessors for later tasks and tests ------------------------------------------------

    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    pub fn pull_request(&self) -> Option<&PullRequest> {
        self.pr.as_deref()
    }

    /// The tracked local clone of the PR's repo, once found.
    pub fn local_path(&self) -> Option<&str> {
        self.local_path.as_deref()
    }

    pub fn comments(&self) -> Option<&PrComments> {
        self.comments.value.as_ref()
    }

    pub fn check_runs(&self) -> Option<&[CheckRun]> {
        self.checks.value.as_deref()
    }

    pub fn pr_commits(&self) -> Option<&[PrCommit]> {
        self.commits.value.as_deref()
    }

    pub fn diff_pane(&self) -> &Entity<DiffPane> {
        &self.pane
    }

    pub fn review_stack(&self) -> &Entity<super::stack::ReviewStack> {
        &self.stack
    }

    pub fn file_tree(&self) -> &Entity<FileTree> {
        &self.tree
    }

    pub fn section(&self) -> Section {
        self.section
    }

    pub fn overlay(&self) -> Option<Overlay> {
        self.overlay
    }

    pub fn action_state(&self) -> &ActionState {
        &self.actions
    }

    pub fn is_refreshing(&self) -> bool {
        self.refreshing
    }

    pub fn request_input(&self) -> &Entity<InputState> {
        &self.request_input
    }

    pub fn reviewer_picker(&self) -> &Entity<ReviewerPicker> {
        &self.reviewer_picker
    }

    pub fn label_picker(&self) -> &Entity<LabelPicker> {
        &self.label_picker
    }

    /// The paths in the active diff.
    pub fn shown_paths(&self) -> Vec<String> {
        self.active_diff_files()
            .into_iter()
            .flat_map(|files| files.iter())
            .map(|f| f.filename.clone())
            .collect()
    }

    /// The Walkthrough or AI tab is shown.
    pub fn walkthrough_open(&self) -> bool {
        matches!(self.centre, CentreTab::Walkthrough | CentreTab::Ai)
    }

    pub fn centre(&self) -> CentreTab {
        self.centre
    }

    // ---- Background work --------------------------------------------------------------------

    /// Runs `work` off the main thread, then `apply`s its result unless a newer request of the
    /// same kind started meanwhile.
    pub(super) fn spawn_load<T: Send + 'static>(
        &mut self,
        key: Load,
        work: impl FnOnce(&Core) -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let generation = {
            let entry = self.generations.entry(key.clone()).or_default();
            *entry += 1;
            *entry
        };
        let task = cx.background_spawn(async move { work(&core) });
        cx.spawn(async move |this, cx| {
            let value = task.await;
            this.update(cx, |this, cx| {
                if this.generations.get(&key) == Some(&generation) {
                    apply(this, value, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Like [`Self::spawn_load`] for user actions, which never supersede each other.
    pub(super) fn spawn_action<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Core) -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let task = cx.background_spawn(async move { work(&core) });
        cx.spawn(async move |this, cx| {
            let value = task.await;
            this.update(cx, |this, cx| {
                apply(this, value, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Like [`Self::spawn_action`], with the window for moving focus afterwards.
    pub(super) fn spawn_action_in<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Core) -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let task = cx.background_spawn(async move { work(&core) });
        cx.spawn_in(window, async move |this, cx| {
            let value = task.await;
            this.update_in(cx, |this, window, cx| {
                apply(this, value, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn toast(
        &self,
        message: impl Into<String>,
        kind: ToastKind,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        self.state
            .update(cx, |state, cx| state.toast(message, kind, cx));
    }

    /// The periodic refresh (`setInterval(handleRefresh, prRefreshIntervalSeconds)`). The
    /// interval is re-read every cycle, so a settings change applies on the next one.
    fn poll(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(seconds) = this.update(cx, |this, _| this.refresh_interval()) else {
                    return;
                };
                cx.background_executor()
                    .timer(Duration::from_secs(seconds))
                    .await;
                let refreshed = this.update(cx, |this, cx| {
                    if this.pr.is_some() && !this.refreshing {
                        this.start_refresh(RefreshKind::Poll, cx);
                    }
                });
                if refreshed.is_err() {
                    return;
                }
            }
        })
    }

    pub fn refresh_interval(&self) -> u64 {
        self.core
            .as_ref()
            .map_or(60, |core| core.settings().pr_refresh_interval_seconds())
            .max(5) as u64
    }

    // ---- Loading ------------------------------------------------------------------------------

    /// `handleRefresh`: fetch the PR (by owner, repo and number once known, else by node ID),
    /// then reload everything else. Asked for while one is in flight (after an action), it
    /// runs again once that one lands, so the action's effect is fetched.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.start_refresh(RefreshKind::Full, cx);
    }

    pub(super) fn reconcile_after_refresh(
        &mut self,
        completion: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.refresh_completions.push(Box::new(completion));
        self.refresh(cx);
    }

    fn start_refresh(&mut self, kind: RefreshKind, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.refreshing = true;
        self.refresh_kind = kind;
        self.refresh_error = None;
        self.settings = DetailSettings::read(&core);
        let color = crate::theme::Palette::current(cx).muted;
        self.refresh_activity
            .update(cx, |activity, cx| activity.set_active(true, color, cx));
        let info = self
            .pr
            .as_ref()
            .map(|pr| (pr.repo_owner.clone(), pr.repo_name.clone(), pr.number));
        let node_id = self.node_id.clone();
        let completions = std::mem::take(&mut self.refresh_completions);
        self.spawn_load(
            Load::Pr,
            move |core| {
                let prs = core.pull_requests();
                match info {
                    Some((owner, repo, number)) => prs.get_single_pr(&owner, &repo, number),
                    None => prs.get_single_pr_by_node_id(&node_id),
                }
                .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                let refreshed = result.as_ref().is_ok_and(|pr| pr.node_id == this.node_id);
                this.refreshing = false;
                this.refresh_activity.update(cx, |activity, cx| {
                    activity.set_active(false, Default::default(), cx)
                });
                match result {
                    Ok(pr) => {
                        this.not_found = None;
                        this.last_refreshed = Some(Utc::now());
                        let unchanged = this.pr.as_ref().is_some_and(|old| {
                            old.updated_at == pr.updated_at && old.head_ref_oid == pr.head_ref_oid
                        });
                        // The list copy the page opened with was at another head.
                        let stale = this
                            .pr
                            .as_ref()
                            .is_some_and(|old| old.head_ref_oid != pr.head_ref_oid);
                        this.apply_pr(Arc::new(pr), true, cx);
                        if std::mem::take(&mut this.opened) && !stale {
                            if this.shown_files.is_none() && !this.files.loading {
                                this.load_files(cx);
                            }
                        } else if this.refresh_kind == RefreshKind::Poll && unchanged {
                            this.load_checks(cx);
                        } else {
                            this.load_node_details(cx);
                            this.load_files(cx);
                        }
                    }
                    Err(error) => {
                        if this.pr.is_none() {
                            this.not_found = Some(error.clone());
                        }
                        this.refresh_error = Some(error);
                        this.resume_head_failed(cx);
                    }
                }
                for completion in completions {
                    completion(this, refreshed, cx);
                }
                if std::mem::take(&mut this.refresh_again) {
                    this.start_refresh(RefreshKind::Full, cx);
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Installs a `fetched` (or list) copy of the PR and everything derived from it. Only a
    /// fetched copy moves the viewed marks to its head: a list copy may be stale.
    fn apply_pr(&mut self, pr: Arc<PullRequest>, fetched: bool, cx: &mut Context<Self>) {
        let previous = self.pr.take();
        let head_moved = previous
            .as_ref()
            .is_some_and(|p| p.head_ref_oid != pr.head_ref_oid);
        if let Some(viewed) = &self.viewed
            && fetched
            && viewed.set_head(&pr.head_ref_oid)
        {
            let marks = viewed.viewed();
            self.tree.update(cx, |tree, cx| tree.set_viewed(marks, cx));
            self.pane.update(cx, |pane, cx| pane.reload_viewed(cx));
        }
        // The comparison and the published file set belong to the old head, even if
        // the new head returns identical patches.
        if head_moved {
            self.since_files = None;
            self.shown_files = None;
        }
        if self
            .description
            .as_ref()
            .is_none_or(|(body, _)| *body != pr.body)
        {
            self.description = Some((pr.body.clone(), Markdown::parse(&pr.body)));
        }
        self.derive(&pr);
        let mut bodies = HashMap::new();
        for review in &self.reviews {
            if review.body.is_empty() {
                continue;
            }
            let parsed = match self.review_bodies.remove(&review.id) {
                Some(parsed) => parsed,
                None => Markdown::parse(&review.body),
            };
            bodies.insert(review.id.clone(), parsed);
        }
        self.review_bodies = bodies;

        // Wait for fresh PR metadata before authorizing expansion on a cached diff.
        let context_head = (fetched
            && !pr.repo_owner.is_empty()
            && !pr.repo_name.is_empty()
            && !pr.head_ref_oid.is_empty())
        .then(|| Arc::from(pr.head_ref_oid.as_str()));
        let editor = self.settings.editor.then(|| pr.repo_name.clone());
        let since = last_review_commit(&pr.reviews, self.state.read(cx).viewer_login())
            .map(|_| self.since_last_review);
        if since.is_none() {
            self.since_last_review = false;
            self.since_files = None;
        }
        self.pane.update(cx, |pane, cx| {
            pane.set_context_head(context_head.clone(), cx);
            pane.set_editor_project(editor, cx);
            pane.set_since_last_review(since, cx);
        });

        let repo_changed = previous
            .as_ref()
            .is_none_or(|p| p.repo_owner != pr.repo_owner || p.repo_name != pr.repo_name);
        // Merged or approved elsewhere: the local "Approved" and merge results give way to
        // the fetched state.
        self.actions.merge_result = None;
        self.stack.update(cx, |stack, cx| stack.set_pr(&pr, cx));
        self.pr = Some(pr);
        if fetched {
            self.resume_head_fetched(context_head, cx);
        }
        self.resolve_attachments(cx);
        if repo_changed {
            self.find_local_clone(cx);
        }
        cx.notify();
    }

    fn derive(&mut self, pr: &PullRequest) {
        self.reviews = filtered_reviews(&pr.reviews, &self.settings.filtered_review_users)
            .into_iter()
            .cloned()
            .collect();
        self.flag_reasons = flags::flag_reasons(&self.settings.flag_rules, pr);
    }

    /// Applies an optimistic local change to the PR (an approval, label or reviewer) until
    /// the refresh that follows replaces it.
    pub(super) fn update_pr(&mut self, change: impl FnOnce(&mut PullRequest)) {
        let Some(pr) = &mut self.pr else {
            return;
        };
        change(Arc::make_mut(pr));
        let pr = pr.clone();
        self.derive(&pr);
    }

    /// Checks, commits and comments, which need only the node ID.
    fn load_node_details(&mut self, cx: &mut Context<Self>) {
        self.load_checks(cx);
        self.load_commits_and_comments(self.node_id.clone(), cx);
    }

    /// The check runs, reloaded by every refresh.
    fn load_checks(&mut self, cx: &mut Context<Self>) {
        let id = self.node_id.clone();
        self.checks.start();
        self.spawn_load(
            Load::Checks,
            move |core| {
                core.pull_requests()
                    .get_pr_check_runs(&id)
                    .map_err(|e| e.to_string())
            },
            |this, result, _| this.checks.finish(result),
            cx,
        );
    }

    fn load_commits_and_comments(&mut self, id: String, cx: &mut Context<Self>) {
        self.commits.start();
        self.spawn_load(
            Load::Commits,
            {
                let id = id.clone();
                move |core| {
                    // Newest first, as the commits tab reversed them.
                    core.pull_requests()
                        .get_pr_commits(&id)
                        .map(|mut commits| {
                            commits.reverse();
                            commits
                        })
                        .map_err(|e| e.to_string())
                }
            },
            |this, result, _| this.commits.finish(result),
            cx,
        );
        self.load_comments(cx);
    }

    /// Private attachments in the description, reviews and comments load through signed
    /// URLs (see `image_client`): asks the API for them once per new attachment.
    pub(super) fn resolve_attachments(&mut self, cx: &mut Context<Self>) {
        use review_deck_core::github::attachments::attachment_ids;
        let mut texts: Vec<&str> = Vec::new();
        if let Some(pr) = &self.pr {
            texts.push(&pr.body);
            texts.extend(pr.reviews.iter().map(|r| r.body.as_str()));
        }
        if let Some(comments) = &self.comments.value {
            texts.extend(comments.issue_comments.iter().map(|c| c.body.as_str()));
            for thread in &comments.review_threads {
                texts.extend(thread.comments.iter().map(|c| c.body.as_str()));
            }
        }
        let new: Vec<String> = texts
            .into_iter()
            .flat_map(attachment_ids)
            .filter(|id| {
                !self.attachments_asked.contains(id)
                    && !crate::image_client::has_signed_attachment(id)
            })
            .collect();
        if new.is_empty() {
            return;
        }
        self.attachments_asked.extend(new);
        let node = self.node_id.clone();
        self.spawn_action(
            move |core| {
                core.client()
                    .map(|client| client.attachment_urls(&node))
                    .transpose()
            },
            |_, result, _| match result {
                Ok(Some(urls)) => crate::image_client::register_attachments(urls),
                Ok(None) => {}
                Err(error) => crate::debug_log::report(
                    "image",
                    format!("signed attachment urls: {error}"),
                    crate::debug_log::LogLevel::Warn,
                ),
            },
            cx,
        );
    }

    /// `GetPRComments`, after a load or any comment mutation (`refreshComments`). The threads
    /// in the diff are rebuilt once the comments land.
    pub(super) fn load_comments(&mut self, cx: &mut Context<Self>) {
        let id = self.node_id.clone();
        self.comments.start();
        self.spawn_load(
            Load::Comments,
            move |core| {
                core.pull_requests()
                    .get_pr_comments(&id)
                    .map_err(|e| e.to_string())
            },
            |this, result, cx| {
                this.comments.finish(result);
                this.on_comments_loaded(cx);
            },
            cx,
        );
    }

    /// Drops any comments request in flight, so it cannot undo an optimistic change.
    pub(super) fn supersede_comments(&mut self) {
        *self.generations.entry(Load::Comments).or_default() += 1;
        self.comments.loading = false;
    }

    /// The PR's changed files; with "since last review" on, that comparison too.
    fn load_files(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else {
            return;
        };
        let (owner, repo, number) = (pr.repo_owner.clone(), pr.repo_name.clone(), pr.number);
        let head: Arc<str> = Arc::from(pr.head_ref_oid.as_str());
        self.files.start();
        if self.shown_files.is_none() {
            self.pane.update(cx, |pane, cx| pane.set_loading(true, cx));
        }
        self.spawn_load(
            Load::Files,
            move |core| {
                core.pull_requests()
                    .get_pr_files(&owner, &repo, number)
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                if this
                    .pr
                    .as_ref()
                    .is_none_or(|pr| pr.head_ref_oid != head.as_ref())
                {
                    return;
                }
                let failed = result.as_ref().err().cloned();
                let result = result.map(|files| {
                    this.files_head = head;
                    share_files(this.files.value.as_ref(), files)
                });
                this.files.finish(result);
                if let Some(error) = failed
                    && this.shown_files.is_none()
                {
                    this.pane.update(cx, |pane, cx| {
                        pane.set_loading(false, cx);
                        pane.set_error(Some(error), cx);
                    });
                }
                this.show_files(cx);
            },
            cx,
        );
        if self.since_last_review {
            let quiet = self.shown_files.is_some();
            self.load_since_files(!quiet, cx);
        }
    }

    /// `GetFilesSinceCommit(owner, repo, lastReviewCommitOid, headRefOid)`. The skeleton shows
    /// only while nothing is shown or on a toggle, not on refreshes.
    fn load_since_files(&mut self, show_loading: bool, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else {
            return;
        };
        let Some(base) = last_review_commit(&pr.reviews, self.state.read(cx).viewer_login()) else {
            return;
        };
        let (owner, repo) = (pr.repo_owner.clone(), pr.repo_name.clone());
        let head: Arc<str> = Arc::from(pr.head_ref_oid.as_str());
        let requested_head = head.clone();
        if show_loading {
            self.pane.update(cx, |pane, cx| pane.set_loading(true, cx));
        }
        self.spawn_load(
            Load::SinceFiles,
            move |core| {
                core.pull_requests()
                    .get_files_since_commit(&owner, &repo, &base, &head)
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                if !this.since_last_review
                    || this
                        .pr
                        .as_ref()
                        .is_none_or(|pr| pr.head_ref_oid != requested_head.as_ref())
                {
                    return;
                }
                // A failed comparison falls back to every change, as the page did.
                this.since_files = result
                    .ok()
                    .map(|files| share_files(this.since_files.as_ref(), files));
                this.pane.update(cx, |pane, cx| pane.set_loading(false, cx));
                this.show_files(cx);
            },
            cx,
        );
    }

    /// Hands the active file set to the tree and diff only when its data changed.
    fn show_files(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else {
            return;
        };
        let full = self
            .files
            .value
            .as_ref()
            .filter(|_| pr.head_ref_oid == self.files_head.as_ref());
        let active = if self.since_last_review {
            self.since_files.as_ref().or(full)
        } else {
            full
        };
        let Some(active) = active else {
            return;
        };
        if self
            .shown_files
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, active) || shown.as_ref() == active.as_ref())
        {
            return;
        }
        let active = active.clone();
        let head = if pr.head_ref_oid == self.files_head.as_ref() {
            self.files_head.clone()
        } else {
            Arc::from(pr.head_ref_oid.as_str())
        };
        self.tree.update(cx, |tree, cx| {
            tree.set_files(active.iter().map(TreeFile::from_pr_file).collect(), cx)
        });
        self.pane
            .update(cx, |pane, cx| pane.set_files(head, active.clone(), cx));
        self.shown_files = Some(active);
    }

    fn on_pane_event(
        &mut self,
        event: &DiffPaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DiffPaneEvent::FilesInstalled => self.finish_resume_navigation(cx),
            DiffPaneEvent::ExpandContext(request) => self.fetch_content(request.clone(), cx),
            DiffPaneEvent::ViewedChanged { path, viewed } => self
                .tree
                .update(cx, |tree, cx| tree.set_file_viewed(path, *viewed, cx)),
            DiffPaneEvent::FileSelected { path } => {
                if self.resume_diff_pane().is_none() {
                    self.diff_file_selected(path, cx);
                }
            }
            DiffPaneEvent::SinceLastReviewToggled(on) => self.set_since_last_review(*on, cx),
            DiffPaneEvent::FocusTree => {
                self.pane
                    .update(cx, |pane, cx| pane.set_focus_mode(false, cx));
                self.tree.read(cx).focus_handle(cx).focus(window);
            }
            DiffPaneEvent::FocusModeChanged => cx.notify(),
            DiffPaneEvent::LineSelected {
                path,
                side,
                start_line,
                end_line,
            } => self.open_composer(path.clone(), *side, *start_line, *end_line, window, cx),
        }
    }

    pub fn set_since_last_review(&mut self, on: bool, cx: &mut Context<Self>) {
        self.since_last_review = on;
        self.pane
            .update(cx, |pane, cx| pane.set_since_last_review(Some(on), cx));
        if on {
            self.load_since_files(true, cx);
        } else {
            self.since_files = None;
            // Supersede a comparison in flight (bumped, never reset, so no stale generation
            // can match a later request).
            *self.generations.entry(Load::SinceFiles).or_default() += 1;
            self.pane.update(cx, |pane, cx| pane.set_loading(false, cx));
            self.show_files(cx);
        }
        cx.notify();
    }

    /// GitHub's per-file contents links address the base repository at the
    /// PR's immutable head, including for fork PRs.
    fn fetch_content(&mut self, request: ContextRequest, cx: &mut Context<Self>) {
        if !self.pane.read(cx).expects_content(&request) {
            return;
        }
        let Some(pr) = self
            .pr
            .as_ref()
            .filter(|pr| pr.head_ref_oid == request.head())
        else {
            self.pane
                .update(cx, |pane, cx| pane.content_failed(&request, cx));
            return;
        };
        let (owner, repo) = (pr.repo_owner.clone(), pr.repo_name.clone());
        let fetch = request.clone();
        self.spawn_action(
            move |core| {
                core.pull_requests()
                    .get_file_content(&owner, &repo, fetch.path(), fetch.head())
            },
            move |this, result, cx| {
                this.pane.update(cx, |pane, cx| match result {
                    Ok(text) => pane.set_file_content(request, text, cx),
                    Err(_) => pane.content_failed(&request, cx),
                });
            },
            cx,
        );
    }

    /// `CheckToolAvailability` (gh, codex), once per page.
    fn check_tools(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        self.spawn_load(
            Load::Tools,
            move |_| workspace.check_tool_availability(),
            |this, tools, _| this.tools = Some(tools),
            cx,
        );
    }

    /// The tracked clone of the PR's repo, then its current branch (`GetCurrentBranch`).
    fn find_local_clone(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(pr)) = (self.core.clone(), self.pr.as_ref()) else {
            return;
        };
        self.local_path = core
            .repos()
            .get_tracked_repos()
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.repo_owner == pr.repo_owner && r.repo_name == pr.repo_name)
            .map(|r| r.local_path)
            .filter(|path| !path.is_empty());
        self.current_branch = None;
        self.load_current_branch(cx);
    }

    pub(super) fn load_current_branch(&mut self, cx: &mut Context<Self>) {
        let (Some(workspace), Some(pr), Some(_)) = (
            self.workspace.clone(),
            self.pr.as_ref(),
            self.local_path.as_ref(),
        ) else {
            return;
        };
        let (owner, repo) = (pr.repo_owner.clone(), pr.repo_name.clone());
        self.spawn_load(
            Load::Branch,
            move |_| workspace.get_current_branch(&owner, &repo).ok(),
            |this, branch, _| {
                if branch.is_some() {
                    this.current_branch = branch;
                }
            },
            cx,
        );
    }

    // ---- Derived data ---------------------------------------------------------------------------

    pub fn viewer_login<'a>(&self, cx: &'a App) -> &'a str {
        self.state.read(cx).viewer_login()
    }

    /// Reviews without the "Filtered Review Users".
    pub fn reviews(&self) -> Vec<&Review> {
        self.reviews.iter().collect()
    }

    pub fn flag_reasons(&self) -> &[String] {
        &self.flag_reasons
    }

    pub fn is_own_pr(&self, cx: &App) -> bool {
        let viewer = self.viewer_login(cx);
        !viewer.is_empty() && self.pr.as_ref().is_some_and(|pr| pr.author == viewer)
    }

    // ---- Sections and overlays --------------------------------------------------------------

    pub fn focus_section(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.centre;
        if self.section != section {
            self.selected_row = None;
        }
        self.section = section;
        self.overlay = None;
        match section {
            Section::Description | Section::Ai => {
                (self.centre, self.ai.view) = if section == Section::Ai {
                    (CentreTab::Ai, super::ai_panels::WalkthroughView::Ai)
                } else {
                    (
                        CentreTab::Walkthrough,
                        super::ai_panels::WalkthroughView::Overview,
                    )
                };
                self.walkthrough_scroll.set_offset(point(px(0.), px(0.)));
                self.focus.focus(window);
            }
            Section::Checks | Section::Commits => {
                self.active_diff_pane()
                    .update(cx, |pane, cx| pane.set_focus_mode(false, cx));
                if let Some(index) = self.rail_index(section) {
                    self.rail_scroll.scroll_to_item(index);
                }
                self.focus.focus(window);
            }
            Section::Conversation => {
                self.centre = CentreTab::Conversation;
                self.focus.focus(window);
            }
            Section::Files => {
                self.centre = CentreTab::Files;
                self.active_diff_pane()
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window);
            }
        }
        self.resume_tab_changed(previous, cx);
        cx.notify();
    }

    fn step_section(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = Section::ALL.len() as isize;
        let next = (self.section.index() as isize + delta).rem_euclid(count) as usize;
        self.focus_section(Section::ALL[next], window, cx);
    }

    /// Shift+J/K: scroll the focused section's container.
    fn scroll(&mut self, delta: f32, cx: &mut Context<Self>) {
        let handle = match self.section {
            Section::Checks | Section::Commits => &self.rail_scroll,
            Section::Conversation => &self.conversation_scroll,
            _ => &self.walkthrough_scroll,
        };
        let offset = handle.offset();
        let max = handle.max_offset();
        let y = (offset.y - px(delta)).clamp(-max.height, px(0.));
        handle.set_offset(point(offset.x, y));
        cx.notify();
    }

    /// The URLs of the Checks or Commits rows, in display order, when that section is focused.
    fn section_rows(&self) -> Option<Vec<String>> {
        let pr = self.pr.as_ref()?;
        match self.section {
            Section::Checks => Some(
                super::rail::sorted_checks(self.checks.value.as_deref().unwrap_or_default())
                    .into_iter()
                    .map(|run| run.details_url.clone())
                    .collect(),
            ),
            Section::Conversation => self.conversation_urls(),
            Section::Commits => Some(
                self.commits
                    .value
                    .iter()
                    .flatten()
                    .map(|commit| format!("{}/commits/{}", pr.url, commit.oid))
                    .collect(),
            ),
            _ => None,
        }
    }

    /// `j`/`k`: the next or previous row in Checks or Commits; elsewhere, a scroll.
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.ai_move_focus(delta, cx) {
            return;
        }
        let Some(rows) = self.section_rows() else {
            self.scroll(SCROLL_STEP * delta as f32, cx);
            return;
        };
        if rows.is_empty() {
            return;
        }
        let last = rows.len() - 1;
        self.selected_row = Some(match self.selected_row {
            None if delta > 0 => 0,
            None => last,
            Some(row) => row.saturating_add_signed(delta).min(last),
        });
        if self.section == Section::Conversation {
            self.scroll_conversation_to_selection();
        }
        cx.notify();
    }

    /// `gg` / `G`: the first or last row of Checks, Conversation or Commits.
    fn select_edge(&mut self, last: bool, cx: &mut Context<Self>) {
        let Some(rows) = self.section_rows() else {
            return;
        };
        if rows.is_empty() {
            return;
        }
        self.selected_row = Some(if last { rows.len() - 1 } else { 0 });
        if self.section == Section::Conversation {
            self.scroll_conversation_to_selection();
        }
        cx.notify();
    }

    /// The selected row's URL (a check's details or a commit on GitHub).
    pub(super) fn selected_url(&self) -> Option<String> {
        let rows = self.section_rows()?;
        rows.into_iter()
            .nth(self.selected_row?)
            .filter(|url| !url.is_empty())
    }

    /// Enter: opens the selected check or commit.
    fn open_selected(&mut self, cx: &mut Context<Self>) {
        if self.ai_open_selected(cx) {
            return;
        }
        if let Some(url) = self.selected_url() {
            cx.open_url(&url);
        }
    }

    /// Between the Walkthrough (or AI) tab and Files, keeping the focused section.
    pub fn toggle_walkthrough(&mut self, cx: &mut Context<Self>) {
        let previous = self.centre;
        self.centre = match self.centre {
            CentreTab::Walkthrough | CentreTab::Ai => CentreTab::Files,
            _ => match self.ai.view {
                super::ai_panels::WalkthroughView::Ai => CentreTab::Ai,
                super::ai_panels::WalkthroughView::Overview => CentreTab::Walkthrough,
            },
        };
        self.resume_tab_changed(previous, cx);
        cx.notify();
    }

    /// A tab's click: shows it and focuses its section.
    pub fn select_tab(&mut self, tab: CentreTab, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_section(tab.section(), window, cx);
    }

    /// Opens `overlay`, or closes it when it is already open.
    pub fn toggle_overlay(
        &mut self,
        overlay: Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay == Some(overlay) {
            self.close_overlay(window, cx);
            return;
        }
        self.dismissed = None;
        let (Some(core), Some(pr)) = (self.core.clone(), self.pr.clone()) else {
            return;
        };
        match overlay {
            Overlay::Reviewers => {
                if pr.state != "OPEN" {
                    return;
                }
                let org = self.settings.org.clone();
                let current = pr
                    .review_requests
                    .iter()
                    .map(|r| r.reviewer.clone())
                    .collect();
                self.reviewer_picker.update(cx, |picker, cx| {
                    picker.open(core, pr.node_id.clone(), org, current, window, cx)
                });
            }
            Overlay::Labels => {
                self.label_picker.update(cx, |picker, cx| {
                    picker.open(
                        core,
                        pr.node_id.clone(),
                        pr.repo_owner.clone(),
                        pr.repo_name.clone(),
                        &pr.labels,
                        window,
                        cx,
                    )
                });
            }
            Overlay::RequestChanges => {
                if pr.state != "OPEN" || self.is_own_pr(cx) {
                    return;
                }
                let clear = std::mem::take(&mut self.clear_request_input);
                self.request_input.update(cx, |input, cx| {
                    if clear {
                        input.set_value("", window, cx);
                    }
                    input.focus(window, cx);
                });
            }
        }
        self.overlay = Some(overlay);
        cx.notify();
    }

    /// A click on an overlay's trigger: toggles it, unless the mouse-down of this click
    /// already closed it from outside.
    pub fn click_overlay_trigger(
        &mut self,
        overlay: Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dismissed.take() == Some(overlay) {
            return;
        }
        self.toggle_overlay(overlay, window, cx);
    }

    /// A mouse-down outside the open overlay.
    pub(super) fn dismiss_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissed = self.overlay;
        self.close_overlay(window, cx);
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay.take().is_some() {
            self.focus.focus(window);
            cx.notify();
        }
    }

    fn on_picker_event<P>(
        &mut self,
        _: &Entity<P>,
        event: &PickerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PickerEvent::Close => self.close_overlay(window, cx),
            PickerEvent::ReviewerRequested(login) => {
                self.update_pr(|pr| {
                    if !pr.review_requests.iter().any(|r| r.reviewer == *login) {
                        pr.review_requests.push(ReviewRequest {
                            reviewer: login.clone(),
                            reviewer_type: "user".into(),
                        });
                    }
                });
                self.toast(
                    format!("Requested review from {login}"),
                    ToastKind::Success,
                    cx,
                );
                self.close_overlay(window, cx);
                self.refresh(cx);
            }
            PickerEvent::LabelToggled { label, applied } => {
                self.apply_label(label, *applied);
                self.refresh(cx);
                cx.notify();
            }
        }
    }

    fn apply_label(&mut self, label: &Label, applied: bool) {
        self.update_pr(|pr| {
            pr.labels.retain(|l| l.id != label.id);
            if applied {
                pr.labels.push(label.clone());
            }
        });
    }

    pub(super) fn mark_request_input_for_clearing(&mut self) {
        self.clear_request_input = true;
    }

    fn render_actions(&self, el: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        el.on_action(cx.listener(|this, _: &Approve, _, cx| this.approve(cx)))
            .on_action(cx.listener(|this, _: &RequestChanges, window, cx| {
                this.toggle_overlay(Overlay::RequestChanges, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SubmitRequestChanges, window, cx| {
                this.submit_request_changes(window, cx)
            }))
            .on_action(cx.listener(|this, _: &Merge, _, cx| this.merge(cx)))
            .on_action(cx.listener(|this, _: &AssignReviewer, window, cx| {
                this.toggle_overlay(Overlay::Reviewers, window, cx)
            }))
            .on_action(cx.listener(|this, _: &AssignLabel, window, cx| {
                this.toggle_overlay(Overlay::Labels, window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenInGitHub, _, cx| this.open_in_github(cx)))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(|this, _: &CopyPr, _, cx| this.copy_pr(cx)))
            .on_action(cx.listener(|this, _: &PreviousSection, window, cx| {
                this.step_section(-1, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &NextSection, window, cx| this.step_section(1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusDescription, window, cx| {
                this.focus_section(Section::Description, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusChecks, window, cx| {
                this.focus_section(Section::Checks, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusConversation, window, cx| {
                // Tab 3 was Comments; 8 was Activity.
                this.focus_section(Section::Conversation, window, cx);
                this.set_conversation_view(ConversationView::Comments, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusFiles, window, cx| {
                this.focus_section(Section::Files, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusCommits, window, cx| {
                this.focus_section(Section::Commits, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusAi, window, cx| {
                this.focus_section(Section::Ai, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusActivity, window, cx| {
                this.focus_section(Section::Conversation, window, cx);
                this.set_conversation_view(ConversationView::Activity, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.select_edge(false, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| this.select_edge(true, cx)))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| this.open_selected(cx)))
            .on_action(cx.listener(|this, _: &ScrollDown, _, cx| this.scroll(SCROLL_STEP, cx)))
            .on_action(cx.listener(|this, _: &ScrollUp, _, cx| this.scroll(-SCROLL_STEP, cx)))
            .on_action(cx.listener(|this, _: &CloseOverlay, window, cx| {
                // As the web Escape cascade: close a dropdown first, otherwise go back.
                if this.overlay.is_some() {
                    this.close_overlay(window, cx);
                } else {
                    this.state.update(cx, |state, cx| state.go_back(cx));
                }
            }))
    }
}

/// Reviews whose author is not in `blocked` (case-insensitive).
pub fn filtered_reviews<'a>(reviews: &'a [Review], blocked: &[String]) -> Vec<&'a Review> {
    let blocked: Vec<String> = blocked.iter().map(|u| u.to_lowercase()).collect();
    reviews
        .iter()
        .filter(|r| !blocked.contains(&r.author.to_lowercase()))
        .collect()
}

/// The commit of the viewer's latest review that recorded one (`lastReviewCommitOid`).
pub fn last_review_commit(reviews: &[Review], viewer: &str) -> Option<String> {
    if viewer.is_empty() {
        return None;
    }
    reviews
        .iter()
        .filter(|r| r.author.eq_ignore_ascii_case(viewer) && !r.commit_oid.is_empty())
        .max_by_key(|r| *r.submitted_at)
        .map(|r| r.commit_oid.clone())
}

/// The latest review per author (`ReviewersSidebar`'s `latestReviews`), in first-seen order.
pub fn latest_reviews<'a>(reviews: &[&'a Review]) -> Vec<&'a Review> {
    let mut latest: Vec<&Review> = Vec::new();
    for review in reviews {
        match latest.iter_mut().find(|r| r.author == review.author) {
            None => latest.push(review),
            Some(existing) => {
                if *review.submitted_at > *existing.submitted_at {
                    *existing = review;
                }
            }
        }
    }
    latest
}

/// Requests from reviewers who have not reviewed yet.
pub fn pending_requests<'a>(
    requests: &'a [ReviewRequest],
    latest: &[&Review],
) -> Vec<&'a ReviewRequest> {
    requests
        .iter()
        .filter(|rr| !latest.iter().any(|r| r.author == rr.reviewer))
        .collect()
}

/// Whether the viewer's latest review approved (`alreadyApproved`).
pub fn viewer_approved(reviews: &[Review], viewer: &str) -> bool {
    if viewer.is_empty() {
        return false;
    }
    reviews
        .iter()
        .filter(|r| r.author == viewer)
        .max_by_key(|r| *r.submitted_at)
        .is_some_and(|r| r.state == "APPROVED")
}

/// `DetailMergeButton`'s `canMerge` and the tooltip explaining a disabled button.
pub fn merge_blocker(pr: &PullRequest) -> Option<&'static str> {
    if pr.is_draft {
        Some("Cannot merge draft PRs")
    } else if pr.review_decision == "CHANGES_REQUESTED" {
        Some("Changes have been requested")
    } else if pr.review_decision == "REVIEW_REQUIRED" {
        Some("Review approval is required")
    } else if pr.mergeable == "CONFLICTING" {
        Some("This branch has conflicts")
    } else if pr.mergeable != "MERGEABLE" {
        Some("Cannot merge this PR")
    } else {
        None
    }
}

impl Render for PrDetail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .debug_selector(|| "pr-detail".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            // After any click has been handled: see `dismissed`.
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.dismissed = None),
            );
        let root = self.render_actions(root, cx);
        let root = self.render_review_actions(root, cx);
        self.sync_ai_section();
        let root = self.render_ai_actions(root, cx);
        self.render_body(root, window, cx)
    }
}
