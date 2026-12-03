//! Application state shared by every screen.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext, Context, SharedString, Task};

use crate::preferences::{MemoryPreferences, PreferenceStore};
use crate::route::{Navigator, Route};
use crate::theme::Appearance;
use crate::ui::toast::{DEFAULT_DURATION, ToastAction, ToastKind, Toasts};

/// The engine handle. Task 6 replaces this with `review_deck_core::services::Core`.
pub type CoreHandle = ();

/// The signed-in GitHub user shown in the sidebar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Viewer {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
}

/// Sidebar badge counts; zero hides a badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BadgeCounts {
    pub my_prs: usize,
    pub reviews: usize,
    pub flagged: usize,
}

pub struct AppState {
    pub core: Option<Arc<CoreHandle>>,
    pub navigator: Navigator,
    pub toasts: Toasts,
    pub viewer: Option<Viewer>,
    pub badges: BadgeCounts,
    pub preferences: Arc<dyn PreferenceStore>,
    pub appearance: Appearance,
    generations: HashMap<SharedString, u64>,
    // The latest task per key; superseded ones are detached and their results ignored.
    tasks: HashMap<SharedString, Task<()>>,
}

impl AppState {
    pub fn new(preferences: Arc<dyn PreferenceStore>) -> Self {
        let appearance = Appearance::from_setting(&preferences.theme().unwrap_or_default());
        Self {
            core: None,
            // As App.tsx: unauthenticated users land on onboarding.
            navigator: Navigator::new(Route::Onboarding),
            toasts: Toasts::default(),
            viewer: None,
            badges: BadgeCounts::default(),
            preferences,
            appearance,
            generations: HashMap::new(),
            tasks: HashMap::new(),
        }
    }

    pub fn in_memory() -> Self {
        Self::new(Arc::new(MemoryPreferences::default()))
    }

    pub fn route(&self) -> &Route {
        self.navigator.current()
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.navigator.push(route) {
            cx.notify();
        }
    }

    pub fn replace_route(&mut self, route: Route, cx: &mut Context<Self>) {
        if self.navigator.replace(route) {
            cx.notify();
        }
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) -> bool {
        let moved = self.navigator.back();
        if moved {
            cx.notify();
        }
        moved
    }

    pub fn set_viewer(&mut self, viewer: Option<Viewer>, cx: &mut Context<Self>) {
        let signed_in = viewer.is_some();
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
            let messages: Vec<_> = state.toasts.items().iter().map(|t| t.message.clone()).collect();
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
