//! Application state shared by every screen.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Context, SharedString, Task};
use review_deck_core::ai::WorkspaceService;
use review_deck_core::github::models::ViewerInfo;
use review_deck_core::services::{Core, Notification, PollEvent, PollResult};

use crate::debug_log::{DebugLog, LogLevel};
use crate::preferences::{CorePreferences, MemoryPreferences, PreferenceStore};
use crate::route::{Navigator, Route};
use crate::theme::Appearance;
use crate::ui::toast::{DEFAULT_DURATION, ToastAction, ToastKind, Toasts};

/// The signed-in GitHub user shown in the sidebar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Viewer {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

impl From<ViewerInfo> for Viewer {
    fn from(info: ViewerInfo) -> Self {
        let non_empty = |s: String| (!s.is_empty()).then_some(s);
        Self {
            login: info.login,
            name: non_empty(info.name),
            avatar_url: non_empty(info.avatar_url),
        }
    }
}

/// Sidebar badge counts; zero hides a badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BadgeCounts {
    pub my_prs: usize,
    pub reviews: usize,
    pub flagged: usize,
}

pub struct AppState {
    pub core: Option<Arc<Core>>,
    pub workspace: Option<Arc<WorkspaceService>>,
    pub navigator: Navigator,
    pub toasts: Toasts,
    pub viewer: Option<Viewer>,
    pub badges: BadgeCounts,
    pub preferences: Arc<dyn PreferenceStore>,
    pub appearance: Appearance,
    /// The last login failure (`authStore.error`), shown by onboarding and settings.
    pub auth_error: Option<String>,
    /// A login request is in flight.
    pub login_pending: bool,
    pub debug_log: DebugLog,
    pub debug_panel_open: bool,
    /// The latest poller snapshot (`poller:update`). The web app ignored poller events;
    /// kept for the list screens.
    pub last_poll: Option<PollResult>,
    /// Changes the poller found in its latest cycle (`poller:notifications`).
    pub poll_notifications: Vec<Notification>,
    /// The PR lists behind My PRs, Reviews and Flagged (`prStore`).
    pub prs: crate::prs::PrStore,
    /// Bumped when a PR page saves or deletes an AI review, so the lists re-read which
    /// rows have one.
    pub ai_reviews_revision: u64,
    /// Staged review comments per PR (`draftReviewStore`): they outlive the detail page for
    /// the session, as the web store did.
    pub drafts: crate::detail::pending_review::DraftReviews,
    /// An open review stack carried along when navigating to another PR in the stack.
    pub(crate) review_stack: Option<Arc<review_deck_core::github::stack::PullRequestStack>>,
    /// AI reviews still running, which outlive the page that started them.
    pub(crate) ai_reviews: crate::ai_reviews::AiReviews,
    generations: HashMap<SharedString, u64>,
    // The latest task per key; superseded ones are detached and their results ignored.
    tasks: HashMap<SharedString, Task<()>>,
}

impl AppState {
    /// A cached AI review was saved or deleted: the lists' AI indicators refresh.
    pub fn ai_reviews_changed(&mut self, cx: &mut Context<Self>) {
        self.ai_reviews_revision += 1;
        cx.notify();
    }

    pub fn new(preferences: Arc<dyn PreferenceStore>) -> Self {
        let appearance = Appearance::from_setting(&preferences.theme().unwrap_or_default());
        Self {
            core: None,
            workspace: None,
            // As App.tsx: unauthenticated users land on onboarding.
            navigator: Navigator::new(Route::Onboarding),
            toasts: Toasts::default(),
            viewer: None,
            badges: BadgeCounts::default(),
            preferences,
            appearance,
            auth_error: None,
            login_pending: false,
            debug_log: DebugLog::default(),
            debug_panel_open: false,
            last_poll: None,
            poll_notifications: Vec::new(),
            prs: crate::prs::PrStore::default(),
            ai_reviews_revision: 0,
            drafts: Default::default(),
            review_stack: None,
            ai_reviews: Default::default(),
            generations: HashMap::new(),
            tasks: HashMap::new(),
        }
    }

    pub fn in_memory() -> Self {
        Self::new(Arc::new(MemoryPreferences::default()))
    }

    /// State backed by `core`, with the theme read from its settings and the signed-in
    /// viewer restored (App.tsx's startup `checkAuth`): signed-in users start on My PRs,
    /// everyone else on onboarding.
    pub fn with_core(core: Arc<Core>) -> Self {
        let mut state = Self::new(Arc::new(CorePreferences::new(core.clone())));
        state.workspace = Some(Arc::new(WorkspaceService::new(core.db_handle())));
        state.core = Some(core);
        state.check_auth();
        state
    }

    /// `authStore.checkAuth`: the cached viewer, if a token is configured.
    fn check_auth(&mut self) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.dlog("auth:checkAuth", "starting");
        let authed = core.auth().is_authenticated();
        self.dlog("auth:checkAuth", format!("IsAuthenticated={authed}"));
        if !authed {
            self.dlog("auth:checkAuth", "not authenticated");
            return;
        }
        match core.auth().get_user() {
            Ok(user) => {
                self.dlog("auth:checkAuth", format!("user={}", user.login));
                self.viewer = Some(user.into());
                self.navigator.replace(Route::MyPrs);
            }
            Err(error) => {
                self.debug_log
                    .push("auth:checkAuth", format!("ERROR: {error}"), LogLevel::Error)
            }
        }
    }

    /// Whether the user may use the app beyond onboarding. Without a core (UI tests of the
    /// shell) there is nothing to sign in to, so nothing is guarded.
    pub fn is_signed_in(&self) -> bool {
        self.core.is_none() || self.viewer.is_some()
    }

    /// Appends a debug-panel entry (`dlog`).
    pub fn dlog(&mut self, tag: impl Into<String>, detail: impl Into<String>) {
        self.debug_log.push(tag, detail, LogLevel::Debug);
    }

    pub fn log(
        &mut self,
        tag: impl Into<String>,
        detail: impl Into<String>,
        level: LogLevel,
        cx: &mut Context<Self>,
    ) {
        self.debug_log.push(tag, detail, level);
        if self.debug_panel_open {
            cx.notify();
        }
    }

    pub fn toggle_debug_panel(&mut self, cx: &mut Context<Self>) {
        self.debug_panel_open = !self.debug_panel_open;
        cx.notify();
    }

    pub fn set_debug_panel_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.debug_panel_open != open {
            self.debug_panel_open = open;
            cx.notify();
        }
    }

    /// Records a poller message.
    pub fn apply_poll_event(&mut self, event: PollEvent, cx: &mut Context<Self>) {
        match event {
            PollEvent::Notifications(notifications) => self.poll_notifications = notifications,
            PollEvent::Update(result) => {
                if !result.error.is_empty() {
                    self.debug_log.push(
                        "poller",
                        format!("ERROR: {}", result.error),
                        LogLevel::Warn,
                    );
                }
                self.last_poll = Some(result);
            }
        }
        cx.notify();
    }

    /// Sidebar badge counts; the list screens compute them from their loaded pages, as
    /// Sidebar.tsx does.
    pub fn set_badges(&mut self, badges: BadgeCounts, cx: &mut Context<Self>) {
        if self.badges != badges {
            self.badges = badges;
            cx.notify();
        }
    }

    /// `authStore.login`: validates and stores `token`, then signs in. Failures land in
    /// [`AppState::auth_error`].
    pub fn login(&mut self, token: String, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.dlog("auth:login", "starting");
        self.auth_error = None;
        self.login_pending = true;
        cx.notify();
        self.spawn_background(
            "auth:login",
            move || core.auth().login(&token),
            |state, result, cx| {
                state.login_pending = false;
                match result {
                    Ok(viewer) => {
                        state.dlog("auth:login", format!("OK user={}", viewer.login));
                        state.auth_error = None;
                        state.set_viewer(Some(viewer.into()), cx);
                    }
                    Err(error) => {
                        state.debug_log.push(
                            "auth:login",
                            format!("ERROR: {error}"),
                            LogLevel::Error,
                        );
                        state.auth_error = Some(error.to_string());
                    }
                }
            },
            cx,
        );
    }

    /// `authStore.logout`: forgets the token and viewer.
    pub fn logout(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = &self.core
            && let Err(error) = core.auth().logout()
        {
            self.debug_log
                .push("auth:logout", format!("ERROR: {error}"), LogLevel::Error);
        }
        self.invalidate("auth:login");
        self.login_pending = false;
        self.auth_error = None;
        self.badges = BadgeCounts::default();
        self.reset_prs();
        self.set_viewer(None, cx);
    }

    pub fn clear_auth_error(&mut self, cx: &mut Context<Self>) {
        if self.auth_error.take().is_some() {
            cx.notify();
        }
    }

    /// Screens a signed-out user may open: onboarding, and settings with its own
    /// sign-in form.
    fn allowed_signed_out(route: &Route) -> bool {
        matches!(route, Route::Onboarding | Route::Settings)
    }

    pub fn route(&self) -> &Route {
        self.navigator.current()
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if !self.is_signed_in() && !Self::allowed_signed_out(&route) {
            return;
        }
        if self.navigator.push(route) {
            cx.notify();
        }
    }

    pub fn replace_route(&mut self, route: Route, cx: &mut Context<Self>) {
        if !self.is_signed_in() && !Self::allowed_signed_out(&route) {
            return;
        }
        if self.navigator.replace(route) {
            cx.notify();
        }
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_signed_in() {
            return false;
        }
        let moved = self.navigator.back();
        if moved {
            cx.notify();
        }
        moved
    }

    pub fn set_viewer(&mut self, viewer: Option<Viewer>, cx: &mut Context<Self>) {
        let signed_in = viewer.is_some();
        if self.viewer.as_ref().map(|viewer| &viewer.login)
            != viewer.as_ref().map(|viewer| &viewer.login)
        {
            self.review_stack = None;
        }
        self.viewer = viewer;
        if signed_in && *self.route() == Route::Onboarding {
            self.navigator.replace(Route::MyPrs);
        }
        cx.notify();
    }

    pub fn set_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        if self.appearance != appearance {
            self.appearance = appearance;
            self.preferences.set_theme(appearance.setting_value());
            cx.notify();
        }
    }

    pub fn toast(
        &mut self,
        message: impl Into<SharedString>,
        kind: ToastKind,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.toast_with(message, kind, Some(DEFAULT_DURATION), None, cx)
    }

    pub fn toast_with(
        &mut self,
        message: impl Into<SharedString>,
        kind: ToastKind,
        duration: Option<Duration>,
        on_click: Option<ToastAction>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.toasts.push(message, kind, duration, on_click);
        if let Some(duration) = duration {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(duration).await;
                this.update(cx, |this, cx| this.dismiss_toast(id, cx)).ok();
            })
            .detach();
        }
        cx.notify();
        id
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.toasts.dismiss(id) {
            cx.notify();
        }
    }

    /// Runs `work` off the main thread, then `apply`s its result only if no newer request
    /// for `key` started meanwhile. Superseded work still runs to completion (it may already
    /// be running on another thread); only its result is discarded.
    pub fn spawn_background<T: Send + 'static>(
        &mut self,
        key: impl Into<SharedString>,
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut AppState, T, &mut Context<AppState>) + 'static,
        cx: &mut Context<Self>,
    ) -> u64 {
        let key = key.into();
        let generation = self.next_generation(&key);
        let work = cx.background_spawn(async move { work() });
        let task_key = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let value = work.await;
            this.update(cx, |this, cx| {
                if this.is_current(&task_key, generation) {
                    // This task is running; detach rather than drop (cancel) its handle.
                    if let Some(task) = this.tasks.remove(&task_key) {
                        task.detach();
                    }
                    apply(this, value, cx);
                    cx.notify();
                }
            })
            .ok();
        });
        if let Some(superseded) = self.tasks.insert(key, task) {
            superseded.detach();
        }
        generation
    }

    /// Drops any pending result for `key`.
    pub fn invalidate(&mut self, key: impl Into<SharedString>) {
        let key = key.into();
        self.next_generation(&key);
        if let Some(task) = self.tasks.remove(&key) {
            task.detach();
        }
    }

    pub fn is_current(&self, key: &SharedString, generation: u64) -> bool {
        self.generations.get(key) == Some(&generation)
    }

    fn next_generation(&mut self, key: &SharedString) -> u64 {
        let generation = self.generations.entry(key.clone()).or_default();
        *generation += 1;
        *generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[gpui::test]
    fn stale_background_results_are_dropped(cx: &mut TestAppContext) {
        let state = cx.new(|_| AppState::in_memory());
        let applied = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));

        let first_finished = Arc::new(AtomicUsize::new(0));
        let finished = first_finished.clone();
        let log = applied.clone();
        state.update(cx, |state, cx| {
            state.spawn_background(
                "detail",
                move || {
                    finished.fetch_add(1, Ordering::SeqCst);
                    "first"
                },
                move |_, value, _| log.borrow_mut().push(value),
                cx,
            );
        });
        let log = applied.clone();
        state.update(cx, |state, cx| {
            state.spawn_background(
                "detail",
                || "second",
                move |_, value, _| log.borrow_mut().push(value),
                cx,
            );
        });
        cx.run_until_parked();
        // The first request finished after the second was issued; its result is dropped.
        assert_eq!(first_finished.load(Ordering::SeqCst), 1);
        assert_eq!(*applied.borrow(), ["second"]);

        // Keys are independent, and invalidation drops a pending result.
        let log = applied.clone();
        state.update(cx, |state, cx| {
            state.spawn_background(
                "other",
                || "other",
                move |_, value, _| log.borrow_mut().push(value),
                cx,
            );
            state.invalidate("other");
        });
        let log = applied.clone();
        state.update(cx, |state, cx| {
            state.spawn_background(
                "badges",
                || 3usize,
                move |state, count, _| {
                    state.badges.flagged = count;
                    log.borrow_mut().push("badges");
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(*applied.borrow(), ["second", "badges"]);
        state.read_with(cx, |state, _| assert_eq!(state.badges.flagged, 3));
    }

    #[gpui::test]
    fn toasts_dismiss_on_their_timer(cx: &mut TestAppContext) {
        let state = cx.new(|_| AppState::in_memory());
        state.update(cx, |state, cx| {
            state.toast("Saved", ToastKind::Success, cx);
            state.toast_with("Sticky", ToastKind::Error, None, None, cx);
        });
        cx.executor()
            .advance_clock(DEFAULT_DURATION - Duration::from_millis(1));
        cx.run_until_parked();
        state.read_with(cx, |state, _| assert_eq!(state.toasts.items().len(), 2));
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        state.read_with(cx, |state, _| {
            let messages: Vec<_> = state
                .toasts
                .items()
                .iter()
                .map(|t| t.message.clone())
                .collect();
            assert_eq!(messages, ["Sticky"]);
        });
    }

    #[gpui::test]
    fn signing_in_leaves_onboarding_without_history(cx: &mut TestAppContext) {
        let state = cx.new(|_| AppState::in_memory());
        state.update(cx, |state, cx| {
            assert_eq!(state.route(), &Route::Onboarding);
            state.set_viewer(
                Some(Viewer {
                    login: "octocat".into(),
                    ..Default::default()
                }),
                cx,
            );
            assert_eq!(state.route(), &Route::MyPrs);
            assert!(!state.go_back(cx));
        });
    }
}
