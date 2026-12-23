//! Screens driven through the window with a core backed by `FakeTransport` and a
//! temporary database.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use review_deck_core::github::fake::FakeTransport;
use review_deck_core::github::{GithubError, GraphQlRequest, HttpResponse, Transport};
use review_deck_core::services::Core;
use review_deck_core::storage::Db;
use tempfile::TempDir;

use crate::app::{Root, Screen};
use crate::route::Route;
use crate::state::AppState;
use crate::theme::Appearance;
use crate::views::settings::{
    NumberSetting, PROMPT_DEBOUNCE, PromptKind, SettingsTab, SettingsView, SizeBucket,
};

pub(super) const VIEWER: &str =
    r#"{"data":{"viewer":{"login":"octocat","name":"Mona","avatarUrl":""}}}"#;

pub(super) struct Harness {
    _dir: TempDir,
    pub(super) core: Arc<Core>,
    pub(super) fake: FakeTransport,
}

pub(super) fn harness(signed_in: bool) -> Harness {
    harness_with_transport(signed_in, |fake| Arc::new(fake))
}

fn harness_with_transport(
    signed_in: bool,
    make_transport: impl FnOnce(FakeTransport) -> Arc<dyn Transport>,
) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeTransport::new();
    let transport = make_transport(fake.clone());
    let db = Db::open(dir.path().join("reviewdeck.db")).unwrap();
    let core = Core::open_with(db, move |_: &str| Ok(transport.clone())).unwrap();
    if signed_in {
        fake.on_graphql("{viewer{", VIEWER);
        core.auth().login("tok").unwrap();
    }
    Harness {
        _dir: dir,
        core: Arc::new(core),
        fake,
    }
}

pub(super) fn open<'a>(
    harness: &Harness,
    cx: &'a mut TestAppContext,
) -> (Entity<Root>, &'a mut VisualTestContext) {
    cx.update(crate::initialize_ui);
    let slot = Rc::new(RefCell::new(None));
    let root_slot = slot.clone();
    let core = harness.core.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let state = cx.new(|_| AppState::with_core(core));
        let root = cx.new(|cx| Root::new(state, window, cx));
        *root_slot.borrow_mut() = Some(root.clone());
        gpui_component::Root::new(root, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let root = slot.borrow().clone().unwrap();
    (root, cx)
}

pub(super) fn state(root: &Entity<Root>, cx: &mut VisualTestContext) -> Entity<AppState> {
    cx.update(|_, cx| root.read(cx).state().clone())
}

pub(super) fn route(root: &Entity<Root>, cx: &mut VisualTestContext) -> Route {
    cx.update(|_, cx| root.read(cx).state().read(cx).route().clone())
}

pub(super) fn settings_view(
    root: &Entity<Root>,
    cx: &mut VisualTestContext,
) -> Entity<SettingsView> {
    cx.update(|_, cx| match root.read(cx).screen() {
        Some(Screen::Settings(view)) => view.clone(),
        _ => panic!("settings is not open"),
    })
}

pub(super) fn setting(harness: &Harness, key: &str) -> Option<String> {
    harness.core.settings().get_setting(key).unwrap()
}

pub(super) fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn type_token(root: &Entity<Root>, token: &str, cx: &mut VisualTestContext) {
    let input = cx.update(|_, cx| match root.read(cx).screen() {
        Some(Screen::Onboarding(view)) => view.read(cx).form().read(cx).input().clone(),
        _ => panic!("onboarding is not open"),
    });
    cx.update(|window, cx| input.update(cx, |input, cx| input.focus(window, cx)));
    cx.simulate_input(token);
}

#[gpui::test]
fn onboarding_submit_signs_in_stores_the_token_and_routes_away(cx: &mut TestAppContext) {
    let harness = harness(false);
    harness.fake.on_graphql("{viewer{", VIEWER);
    let (root, cx) = open(&harness, cx);
    assert_eq!(route(&root, cx), Route::Onboarding);

    // Signed out, the list screens stay closed; settings (with its own form) opens.
    cx.simulate_keystrokes("cmd-2");
    assert_eq!(route(&root, cx), Route::Onboarding);

    type_token(&root, "  ghp_secret  ", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    assert_eq!(route(&root, cx), Route::MyPrs);
    assert_eq!(
        setting(&harness, "github_token").as_deref(),
        Some("ghp_secret")
    );
    let state = state(&root, cx);
    cx.update(|_, cx| {
        let state = state.read(cx);
        assert_eq!(state.viewer.as_ref().unwrap().login, "octocat");
        assert_eq!(state.viewer.as_ref().unwrap().name.as_deref(), Some("Mona"));
        assert!(state.auth_error.is_none());
        let tags: Vec<_> = state
            .debug_log
            .entries()
            .iter()
            .map(|e| e.detail.clone())
            .collect();
        assert!(tags.contains(&"OK user=octocat".to_string()), "{tags:?}");
    });
}

#[gpui::test]
fn an_invalid_token_shows_the_error_and_stays_on_onboarding(cx: &mut TestAppContext) {
    let harness = harness(false);
    harness
        .fake
        .on_graphql_response("{viewer{", 401, r#"{"message":"Bad credentials"}"#);
    let (root, cx) = open(&harness, cx);

    // A blank token is ignored.
    type_token(&root, "   ", cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(harness.fake.graphql_calls().is_empty());

    type_token(&root, "bad", cx);
    click(cx, "token-connect");

    assert_eq!(route(&root, cx), Route::Onboarding);
    assert_eq!(setting(&harness, "github_token"), None);
    let state = state(&root, cx);
    let error = cx
        .update(|_, cx| state.read(cx).auth_error.clone())
        .unwrap();
    assert!(
        error.contains("invalid token") && error.contains("Bad credentials"),
        "{error}"
    );
    assert!(cx.debug_bounds("auth-error").is_some());
}

#[gpui::test]
fn signing_in_offline_reports_connectivity_not_bad_credentials(cx: &mut TestAppContext) {
    struct Offline;
    impl Transport for Offline {
        fn graphql(&self, _: &GraphQlRequest) -> review_deck_core::Result<HttpResponse> {
            Err(GithubError::Transport("network unreachable".into()).into())
        }

        fn get(&self, _: &str, _: Option<&str>) -> review_deck_core::Result<HttpResponse> {
            unreachable!("sign-in only queries GraphQL")
        }
    }
    let harness = harness_with_transport(false, |_| Arc::new(Offline));
    let (root, cx) = open(&harness, cx);
    type_token(&root, "ghp_existing", cx);
    click(cx, "token-connect");

    let state = state(&root, cx);
    let error = cx
        .update(|_, cx| state.read(cx).auth_error.clone())
        .unwrap();
    assert!(error.contains("could not connect to GitHub"), "{error}");
    assert!(!error.contains("invalid token"), "{error}");
    assert_eq!(route(&root, cx), Route::Onboarding);
    assert_eq!(setting(&harness, "github_token"), None);
    assert!(cx.debug_bounds("auth-error").is_some());
}

#[gpui::test]
fn a_stored_token_starts_on_my_prs_and_logout_returns_to_the_form(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    assert_eq!(route(&root, cx), Route::MyPrs);

    cx.simulate_keystrokes("cmd-4");
    assert_eq!(route(&root, cx), Route::Settings);
    assert!(cx.debug_bounds("settings-account").is_some());
    click(cx, "settings-disconnect");

    assert_eq!(setting(&harness, "github_token"), None);
    assert!(!harness.core.auth().is_authenticated());
    assert_eq!(route(&root, cx), Route::Settings);
    assert!(cx.debug_bounds("token-input").is_some());
    cx.simulate_keystrokes("cmd-1");
    assert_eq!(
        route(&root, cx),
        Route::Settings,
        "signed out users stay off the lists"
    );
}

#[gpui::test]
fn settings_controls_write_their_keys(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    cx.simulate_keystrokes("cmd-4");
    let view = settings_view(&root, cx);

    click(cx, "reviews-just-me");
    assert_eq!(
        setting(&harness, "reviews_just_me").as_deref(),
        Some("true")
    );
    click(cx, "reviews-just-me");
    assert_eq!(
        setting(&harness, "reviews_just_me").as_deref(),
        Some("false")
    );

    click(cx, "theme-light");
    assert_eq!(setting(&harness, "theme").as_deref(), Some("light"));
    let appearance = cx.update(|_, cx| root.read(cx).state().read(cx).appearance);
    assert_eq!(appearance, Appearance::Light);

    // Page size clamps to 5..=100 and the input shows the stored value.
    let set_text = |cx: &mut VisualTestContext, setting: NumberSetting, text: &str| {
        let input = cx.update(|_, cx| view.read(cx).number_input(setting).unwrap().clone());
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.set_value(text.to_string(), window, cx)
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| input.read(cx).value().to_string())
    };
    assert_eq!(set_text(cx, NumberSetting::PageSize, "3"), "5");
    assert_eq!(setting(&harness, "pr_page_size").as_deref(), Some("5"));
    assert_eq!(set_text(cx, NumberSetting::PageSize, "40"), "40");
    assert_eq!(setting(&harness, "pr_page_size").as_deref(), Some("40"));
    // Unparseable text is left alone and not stored.
    assert_eq!(set_text(cx, NumberSetting::PageSize, ""), "");
    assert_eq!(setting(&harness, "pr_page_size").as_deref(), Some("40"));

    set_text(
        cx,
        NumberSetting::Threshold(crate::views::settings::SizeBucket::M),
        "300",
    );
    let stored: serde_json::Value =
        serde_json::from_str(&setting(&harness, "pr_size_thresholds").unwrap()).unwrap();
    assert_eq!(stored["m"], 300);
    cx.update(|window, cx| view.update(cx, |view, cx| view.reset_thresholds(window, cx)));
    cx.run_until_parked();
    assert_eq!(
        harness.core.settings().pr_size_thresholds(),
        Default::default()
    );

    // Advanced: the poll interval updates the running poller's interval too.
    click(cx, "settings-tab-2");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).tab()),
        SettingsTab::Advanced
    );
    assert_eq!(set_text(cx, NumberSetting::PollInterval, "90"), "60");
    // As Go's SetPollInterval: the running poller changes, the stored key does not.
    assert_eq!(setting(&harness, "poll_interval_minutes"), None);
    assert_eq!(
        harness.core.poller().interval(),
        std::time::Duration::from_secs(60 * 60)
    );
    assert_eq!(set_text(cx, NumberSetting::CacheTtl, "15"), "15");
    assert_eq!(
        setting(&harness, "cache_ttl_minutes").as_deref(),
        Some("15")
    );
    assert_eq!(set_text(cx, NumberSetting::PrRefreshInterval, "5"), "10");
    assert_eq!(
        setting(&harness, "pr_refresh_interval_seconds").as_deref(),
        Some("10")
    );
}

#[gpui::test]
fn the_review_timeout_stores_valid_minutes_on_enter_and_reverts_otherwise(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    cx.simulate_keystrokes("cmd-4");
    let view = settings_view(&root, cx);
    // Vim keys switch tabs while no input has focus.
    cx.simulate_keystrokes("2");
    assert_eq!(cx.update(|_, cx| view.read(cx).tab()), SettingsTab::Ai);

    let input = cx.update(|_, cx| {
        view.read(cx)
            .number_input(NumberSetting::AiReviewTimeout)
            .unwrap()
            .clone()
    });
    let commit = |cx: &mut VisualTestContext, text: &str| {
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.set_value(text.to_string(), window, cx);
            })
        });
        cx.run_until_parked();
        // Typing alone stores nothing; leaving the field does (Enter blurs it too).
        cx.update(|window, cx| view.read(cx).focus_handle(cx).focus(window));
        cx.run_until_parked();
        cx.update(|_, cx| input.read(cx).value().to_string())
    };
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value("33".to_string(), window, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(setting(&harness, "ai_review_timeout_minutes"), None);
    assert_eq!(commit(cx, "12"), "12");
    assert_eq!(
        setting(&harness, "ai_review_timeout_minutes").as_deref(),
        Some("12")
    );
    assert_eq!(commit(cx, "70"), "12");
    assert_eq!(commit(cx, "2.5"), "12");
    assert_eq!(
        setting(&harness, "ai_review_timeout_minutes").as_deref(),
        Some("12")
    );
}

#[gpui::test]
fn numeric_inputs_show_the_stored_value_again_when_left_invalid(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    cx.simulate_keystrokes("cmd-4");
    let view = settings_view(&root, cx);
    for setting in [
        NumberSetting::PageSize,
        NumberSetting::Threshold(SizeBucket::M),
    ] {
        let input = cx.update(|_, cx| view.read(cx).number_input(setting).unwrap().clone());
        let stored = cx.update(|_, cx| input.read(cx).value().to_string());
        for text in ["", "abc"] {
            cx.update(|window, cx| {
                input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.set_value(text.to_string(), window, cx);
                })
            });
            cx.run_until_parked();
            assert_eq!(cx.update(|_, cx| input.read(cx).value().to_string()), text);
            cx.update(|window, cx| view.read(cx).focus_handle(cx).focus(window));
            cx.run_until_parked();
            assert_eq!(
                cx.update(|_, cx| input.read(cx).value().to_string()),
                stored,
                "{setting:?} with {text:?}"
            );
        }
    }
}

#[gpui::test]
fn prompts_store_edits_and_reset_to_the_built_in_default(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    cx.simulate_keystrokes("cmd-4");
    let view = settings_view(&root, cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.set_tab(SettingsTab::Ai, cx)));
    cx.run_until_parked();

    let input = cx.update(|_, cx| {
        view.read(cx)
            .prompt_input(PromptKind::Title)
            .unwrap()
            .clone()
    });
    cx.update(|window, cx| input.update(cx, |input, cx| input.set_value("Be", window, cx)));
    cx.run_until_parked();
    cx.update(|window, cx| input.update(cx, |input, cx| input.set_value("Be brief.", window, cx)));
    cx.run_until_parked();
    // Writes wait for typing to pause.
    assert_eq!(setting(&harness, "ai_title_prompt"), None);
    cx.executor().advance_clock(PROMPT_DEBOUNCE);
    cx.run_until_parked();
    assert_eq!(
        setting(&harness, "ai_title_prompt").as_deref(),
        Some("Be brief.")
    );
    // Whitespace clears the setting so the default applies.
    cx.update(|window, cx| input.update(cx, |input, cx| input.set_value("  ", window, cx)));
    cx.executor().advance_clock(PROMPT_DEBOUNCE);
    cx.run_until_parked();
    assert_eq!(setting(&harness, "ai_title_prompt").as_deref(), Some(""));

    // Closing the screen before the pause still saves.
    cx.update(|window, cx| input.update(cx, |input, cx| input.set_value("Unsaved", window, cx)));
    cx.run_until_parked();
    drop(view);
    cx.simulate_keystrokes("cmd-1");
    cx.run_until_parked();
    assert_eq!(
        setting(&harness, "ai_title_prompt").as_deref(),
        Some("Unsaved")
    );
    cx.simulate_keystrokes("cmd-4");
    let view = settings_view(&root, cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.set_tab(SettingsTab::Ai, cx)));
    cx.run_until_parked();

    click(cx, "reset-prompt-Review");
    cx.run_until_parked();
    let default = cx.update(|_, cx| {
        root.read(cx)
            .state()
            .read(cx)
            .workspace
            .as_ref()
            .unwrap()
            .get_default_review_prompt()
    });
    assert!(!default.is_empty());
    assert_eq!(setting(&harness, "ai_review_prompt"), Some(default.clone()));
    let review = cx.update(|_, cx| {
        view.read(cx)
            .prompt_input(PromptKind::Review)
            .unwrap()
            .clone()
    });
    assert_eq!(
        cx.update(|_, cx| review.read(cx).value().to_string()),
        default
    );
}

#[gpui::test]
fn backtick_opens_the_debug_console_with_core_logs_and_escape_closes_it(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    cx.update(|_, cx| {
        state.update(cx, |state, cx| {
            state.log(
                "graphql",
                "query viewer",
                crate::debug_log::LogLevel::Debug,
                cx,
            );
            state.log("console.warn", "slow", crate::debug_log::LogLevel::Warn, cx);
        })
    });

    cx.simulate_keystrokes("`");
    assert!(cx.update(|_, cx| state.read(cx).debug_panel_open));
    assert!(cx.debug_bounds("debug-panel").is_some());
    let panel = cx.update(|_, cx| root.read(cx).debug_panel().clone());
    let visible = cx.update(|_, cx| panel.read(cx).visible(cx));
    assert!(
        visible
            .iter()
            .any(|e| e.tag == "graphql" && e.detail == "query viewer")
    );

    // The text filter matches tags and details, ignoring case.
    let search = cx.update(|_, cx| panel.read(cx).search().clone());
    cx.update(|window, cx| search.update(cx, |input, cx| input.set_value("SLOW", window, cx)));
    let visible = cx.update(|_, cx| panel.read(cx).visible(cx));
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].tag, "console.warn");

    // Clear empties the view until the next entry arrives.
    cx.update(|window, cx| search.update(cx, |input, cx| input.set_value("", window, cx)));
    click(cx, "debug-clear");
    assert!(cx.update(|_, cx| panel.read(cx).visible(cx)).is_empty());
    cx.update(|_, cx| {
        state.update(cx, |state, cx| {
            state.log("next", "", crate::debug_log::LogLevel::Debug, cx)
        })
    });
    assert!(!cx.update(|_, cx| panel.read(cx).visible(cx)).is_empty());

    // Escape closes it, even from the filter input.
    cx.update(|window, cx| search.update(cx, |input, cx| input.focus(window, cx)));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| state.read(cx).debug_panel_open));
    // (Debug bounds are never cleared between frames, so ask the root instead.)
    assert!(!cx.update(|_, cx| root.read(cx).debug_panel_visible()));
}

#[gpui::test]
fn the_debug_console_filters_as_the_buffer_rotates_and_stops_following_when_scrolled_up(
    cx: &mut TestAppContext,
) {
    use crate::debug_log::{LogLevel, MAX_ENTRIES};
    use gpui::{ScrollDelta, ScrollWheelEvent, point, px};

    let harness = harness(true);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    let push = |cx: &mut VisualTestContext, from: usize, to: usize| {
        cx.update(|_, cx| {
            state.update(cx, |state, cx| {
                for i in from..to {
                    let level = if i % 3 == 0 {
                        LogLevel::Warn
                    } else {
                        LogLevel::Debug
                    };
                    state.log("row", format!("entry {i}\nsecond line"), level, cx);
                }
            })
        });
        cx.run_until_parked();
    };
    cx.simulate_keystrokes("`");
    let panel = cx.update(|_, cx| root.read(cx).debug_panel().clone());
    cx.update(|_, cx| panel.update(cx, |panel, cx| panel.set_filter(Some(LogLevel::Warn), cx)));
    // More than the buffer holds, in several batches, so old rows rotate out.
    for batch in 0..4 {
        push(cx, batch * 200, (batch + 1) * 200);
    }
    let expected: Vec<_> = cx.update(|_, cx| {
        state
            .read(cx)
            .debug_log
            .entries()
            .iter()
            .filter(|e| e.level == LogLevel::Warn)
            .cloned()
            .collect()
    });
    assert!(expected.len() < MAX_ENTRIES);
    assert_eq!(cx.update(|_, cx| panel.read(cx).visible(cx)), expected);
    assert!(cx.update(|_, cx| panel.read(cx).auto_scroll()));

    // Scrolling up stops following; new entries leave it off.
    let center = cx.debug_bounds("debug-panel").unwrap().center();
    cx.simulate_event(ScrollWheelEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(0.), px(400.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| panel.read(cx).auto_scroll()));
    push(cx, 800, 830);
    assert!(!cx.update(|_, cx| panel.read(cx).auto_scroll()));
    click(cx, "debug-autoscroll");
    assert!(cx.update(|_, cx| panel.read(cx).auto_scroll()));
}
