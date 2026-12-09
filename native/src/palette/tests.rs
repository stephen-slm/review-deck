use std::cell::RefCell;
use std::rc::Rc;

use chrono::{TimeZone, Utc};
use gpui::{TestAppContext, VisualTestContext};
use review_deck_core::github::models::Label;
use review_deck_core::time::GoTime;

use super::*;
use crate::app::{Root, Screen};

fn pr(number: i64, title: &str) -> PullRequest {
    PullRequest {
        node_id: format!("PR_{number}"),
        number,
        title: title.into(),
        author: "octocat".into(),
        head_ref: format!("branch-{number}"),
        repo_owner: "acme".into(),
        repo_name: "widgets".into(),
        updated_at: GoTime(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap()),
        ..Default::default()
    }
}

fn numbers(prs: &[&PullRequest]) -> Vec<i64> {
    prs.iter().map(|pr| pr.number).collect()
}

#[test]
fn numeric_queries_rank_exact_then_prefix_then_contains() {
    let prs = [pr(3123, "a"), pr(1234, "b"), pr(123, "c"), pr(99, "d")];
    let refs: Vec<_> = prs.iter().collect();
    assert_eq!(numbers(&search_prs(&refs, "123")), [123, 1234, 3123]);
    assert_eq!(numbers(&search_prs(&refs, "#123")), [123, 1234, 3123]);
    // `#` alone is not a number; nothing has it in a title.
    assert!(search_prs(&refs, "#").is_empty());
}

#[test]
fn text_queries_rank_title_prefix_then_title_match_then_recency() {
    let mut older = pr(1, "Fix the parser");
    older.updated_at = GoTime(Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 0).unwrap());
    let newer = pr(2, "Refactor: fix the lexer");
    let prefix = pr(3, "fix: crash on start");
    let mut by_branch = pr(4, "Unrelated");
    by_branch.head_ref = "fix-ci".into();
    by_branch.updated_at = GoTime(Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap());
    let prs = [older, newer, prefix, by_branch];
    let refs: Vec<_> = prs.iter().collect();
    // Both "Fix the parser" and "fix: crash" start with "fix"; the newer one first.
    assert_eq!(numbers(&search_prs(&refs, "  FIX ")), [3, 1, 2, 4]);
}

#[test]
fn prs_match_author_branch_repo_and_labels_but_not_an_empty_query() {
    let mut labelled = pr(7, "Seven");
    labelled.labels = vec![Label {
        name: "needs-QA".into(),
        ..Default::default()
    }];
    let mut other = pr(8, "Eight");
    other.author = "hubot".into();
    other.repo_name = "gadgets".into();
    let prs = [labelled, other];
    let refs: Vec<_> = prs.iter().collect();
    assert_eq!(numbers(&search_prs(&refs, "qa")), [7]);
    assert_eq!(numbers(&search_prs(&refs, "HUBOT")), [8]);
    assert_eq!(numbers(&search_prs(&refs, "branch-8")), [8]);
    assert_eq!(numbers(&search_prs(&refs, "acme/gadgets")), [8]);
    assert_eq!(numbers(&search_prs(&refs, "gadg")), [8]);
    assert!(search_prs(&refs, "   ").is_empty());
    // Numbers only match a numeric query.
    assert!(search_prs(&refs, "7a").is_empty());
}

#[test]
fn pr_results_are_capped_and_deduplicated() {
    let prs: Vec<_> = (1..=15).map(|n| pr(n, "Same title")).collect();
    let doubled: Vec<_> = prs.iter().chain(prs.iter()).collect();
    let unique = collect_prs(doubled.into_iter());
    assert_eq!(unique.len(), 15);
    assert_eq!(search_prs(&unique, "same").len(), MAX_PR_RESULTS);
}

fn context<'a>(
    route: Route,
    page_action: &'a dyn Fn(PageCommand) -> Option<Box<dyn Action>>,
) -> CommandContext<'a> {
    CommandContext {
        route,
        signed_in: true,
        viewer_login: "octocat".into(),
        appearance: Appearance::System,
        hidden_count: 0,
        detail: None,
        ready_drafts: 0,
        mergeable: 0,
        page_action,
    }
}

fn all_page_actions(command: PageCommand) -> Option<Box<dyn Action>> {
    command.candidates().into_iter().next()
}

fn ids(commands: &[Command]) -> Vec<&str> {
    commands.iter().map(|c| c.id.as_ref()).collect()
}

#[test]
fn selected_drafts_offer_a_bulk_mark_ready() {
    let mut ctx = context(Route::MyPrs, &all_page_actions);
    assert!(!ids(&build_commands(&ctx)).contains(&"pr:mark-selected-ready"));
    ctx.ready_drafts = 3;
    let commands = build_commands(&ctx);
    let command = commands
        .iter()
        .find(|c| c.id.as_ref() == "pr:mark-selected-ready")
        .expect("offered");
    assert_eq!(command.label.as_ref(), "Mark 3 Drafts Ready for Review");
    ctx.ready_drafts = 1;
    let commands = build_commands(&ctx);
    assert!(
        commands
            .iter()
            .any(|c| c.label.as_ref() == "Mark 1 Draft Ready for Review")
    );
}

#[test]
fn list_pages_offer_their_actions_and_filters() {
    let commands = build_commands(&context(Route::Reviews, &all_page_actions));
    assert_eq!(
        ids(&commands),
        [
            "nav:/my-prs",
            "nav:/review-requests",
            "nav:/flagged",
            "nav:/settings",
            "nav:/global-settings",
            "nav:back",
            "action:refresh",
            "action:focus-search",
            "action:show-shortcuts",
            "action:force-refresh",
            "action:copy",
            "action:sign-out",
            "filter:drafts",
            "filter:stacked",
            "filter:approved",
            "filter:hide",
            "theme:light",
            "theme:dark",
            "theme:ayu",
        ]
    );
    let shortcuts: Vec<_> = commands.iter().map(|c| c.shortcut.as_ref()).collect();
    assert_eq!(shortcuts[0], format!("{}1", mod_key()));
    assert_eq!(shortcuts[4], "");
    assert_eq!(shortcuts[6], "R");
}

#[test]
fn filters_follow_the_handlers_and_unhide_counts_hidden_prs() {
    // As the My PRs table: no Hide or Toggle Approved handler.
    let my_prs = |command: PageCommand| match command {
        PageCommand::Hide | PageCommand::ToggleApproved => None,
        command => all_page_actions(command),
    };
    let mut ctx = context(Route::MyPrs, &my_prs);
    ctx.hidden_count = 3;
    let commands = build_commands(&ctx);
    let filters: Vec<_> = commands
        .iter()
        .filter(|c| c.category == FILTERS)
        .map(|c| c.label.as_ref())
        .collect();
    assert_eq!(
        filters,
        [
            "Toggle Draft PRs",
            "Toggle Stacked PRs",
            "Unhide All PRs (3 hidden)"
        ]
    );
    // Filters are list-page only, whatever the screen handles.
    let settings = build_commands(&context(Route::Settings, &all_page_actions));
    assert!(settings.iter().all(|c| c.category != FILTERS));
}

#[test]
fn page_commands_need_a_handler_and_auth_commands_need_a_viewer() {
    let none = |_: PageCommand| None;
    let mut ctx = context(Route::Settings, &none);
    ctx.signed_in = false;
    ctx.hidden_count = 5;
    ctx.appearance = Appearance::Nord;
    let commands = build_commands(&ctx);
    assert_eq!(
        ids(&commands),
        [
            "nav:/my-prs",
            "nav:/review-requests",
            "nav:/flagged",
            "nav:/settings",
            "nav:/global-settings",
            "nav:back",
            "action:show-shortcuts",
            "theme:light",
            "theme:system",
            "theme:ayu",
        ]
    );
}

#[test]
fn detail_offers_pr_workspace_and_ai_commands() {
    let route = Route::Detail {
        node_id: "PR_1".into(),
    };
    // AI commands only when the page handles them.
    let without_ai = |command: PageCommand| match command {
        PageCommand::GenerateTitle | PageCommand::GenerateDescription => None,
        command => all_page_actions(command),
    };
    let mut ctx = context(route, &without_ai);
    ctx.detail = Some(DetailContext {
        head_ref: "feat/x".into(),
        is_draft: true,
        is_open: true,
        author: "octocat".into(),
        has_local_clone: true,
    });
    let commands = build_commands(&ctx);
    let filters: Vec<_> = commands.iter().filter(|c| c.category == FILTERS).collect();
    assert!(filters.is_empty());
    let detail: Vec<_> = commands
        .iter()
        .filter(|c| [PR_ACTIONS, WORKSPACE, AI].contains(&c.category))
        .map(|c| c.label.as_ref())
        .collect();
    assert_eq!(
        detail,
        [
            "Open in GitHub",
            "Approve PR",
            "Request Changes",
            "Merge PR",
            "Assign Reviewer",
            "Assign Label",
            "Checkout Branch: feat/x",
            "Open Terminal in Repo",
            "Mark Ready for Review",
            "Close Pull Request",
            "Generate AI Review",
        ]
    );
    // Mark Ready joins the PR Actions group, which comes first.
    let refs: Vec<_> = commands.iter().collect();
    let groups: Vec<_> = group_by_category(&refs)
        .into_iter()
        .map(|(category, items)| (category, items.len()))
        .collect();
    assert_eq!(
        groups,
        [
            (NAVIGATION, 6),
            (ACTIONS, 6),
            (PR_ACTIONS, 8),
            (WORKSPACE, 2),
            (AI, 1),
            (THEME, 3),
        ]
    );

    // Someone else's draft, no clone: no workspace or ready commands.
    ctx.detail = Some(DetailContext {
        is_draft: true,
        author: "hubot".into(),
        ..Default::default()
    });
    let commands = build_commands(&ctx);
    assert!(commands.iter().all(|c| c.category != WORKSPACE));
    assert!(!ids(&commands).contains(&"pr:mark-ready"));
    // A closed or merged PR offers no Close.
    assert!(!ids(&commands).contains(&"pr:close"));
}

#[test]
fn commands_filter_by_label_or_category() {
    let my_prs = |command: PageCommand| match command {
        PageCommand::Hide | PageCommand::ToggleApproved => None,
        command => all_page_actions(command),
    };
    let commands = build_commands(&context(Route::MyPrs, &my_prs));
    let labels = |q| {
        filter_commands(&commands, q)
            .iter()
            .map(|c| c.label.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels("  THEME "),
        [
            "Switch to Light Theme",
            "Switch to Dark Theme",
            "Switch to Ayu Theme"
        ]
    );
    assert_eq!(
        labels("filters"),
        ["Toggle Draft PRs", "Toggle Stacked PRs"]
    );
    assert_eq!(
        labels("go to"),
        [
            "Go to My PRs",
            "Go to Reviews",
            "Go to Flagged PRs",
            "Go to Repo Settings",
            "Go to Global Settings",
        ]
    );
    assert_eq!(labels("").len(), commands.len());
    assert!(labels("zzz").is_empty());
}

// ---- Window tests -------------------------------------------------------------------------------

fn open(cx: &mut TestAppContext) -> (Entity<Root>, &mut VisualTestContext) {
    cx.update(crate::initialize_ui);
    let slot = Rc::new(RefCell::new(None));
    let root_slot = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let state = cx.new(|_| AppState::in_memory());
        let root = cx.new(|cx| Root::new(state, window, cx));
        *root_slot.borrow_mut() = Some(root.clone());
        gpui_component::Root::new(root, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let root = slot.borrow().clone().unwrap();
    (root, cx)
}

fn navigate(root: &Entity<Root>, route: Route, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let state = root.read(cx).state().clone();
        state.update(cx, |state, cx| state.navigate(route, cx));
    });
    cx.run_until_parked();
}

fn palette(root: &Entity<Root>, cx: &mut VisualTestContext) -> Option<Entity<CommandPalette>> {
    cx.update(|_, cx| root.read(cx).palette().cloned())
}

fn item_ids(root: &Entity<Root>, cx: &mut VisualTestContext) -> Vec<String> {
    let palette = palette(root, cx).expect("palette is open");
    cx.update(|_, cx| {
        palette
            .read(cx)
            .items()
            .iter()
            .map(|item| match item {
                PaletteItem::Command(cmd) => cmd.id.to_string(),
                PaletteItem::Pr(pr) => pr.node_id.clone(),
                PaletteItem::AddRepo => "add-repo".into(),
            })
            .collect()
    })
}

#[gpui::test]
fn cmd_k_opens_and_closes_and_escape_returns_focus(cx: &mut TestAppContext) {
    let (root, cx) = open(cx);
    navigate(&root, Route::MyPrs, cx);
    assert!(palette(&root, cx).is_none());
    cx.simulate_keystrokes("cmd-k");
    let view = palette(&root, cx).expect("cmd-k opens the palette");
    assert!(cx.debug_bounds("command-palette").is_some());
    // The query box has focus, so vim keys type instead of acting.
    cx.simulate_input("j");
    assert_eq!(cx.update(|_, cx| view.read(cx).query(cx)), "j");
    cx.simulate_keystrokes("cmd-k");
    assert!(palette(&root, cx).is_none());

    cx.simulate_keystrokes("cmd-k");
    cx.simulate_keystrokes("escape");
    assert!(palette(&root, cx).is_none());
    // Focus is back on the table: `?` works again.
    cx.simulate_keystrokes("?");
    assert!(cx.update(|_, cx| root.read(cx).shortcuts().is_some()));
}

#[gpui::test]
fn the_list_page_registers_its_commands(cx: &mut TestAppContext) {
    let (root, cx) = open(cx);
    cx.update(|_, cx| {
        let state = root.read(cx).state().clone();
        state.update(cx, |state, cx| {
            state.set_viewer(
                Some(crate::state::Viewer {
                    login: "octocat".into(),
                    ..Default::default()
                }),
                cx,
            )
        });
    });
    navigate(&root, Route::Reviews, cx);
    cx.simulate_keystrokes("cmd-k");
    let ids = item_ids(&root, cx);
    for id in [
        "action:refresh",
        "action:focus-search",
        "action:copy",
        "filter:drafts",
        "filter:stacked",
        "filter:approved",
        "filter:hide",
    ] {
        assert!(ids.contains(&id.to_string()), "{id} missing from {ids:?}");
    }
    assert!(!ids.iter().any(|id| id.starts_with("pr:")));
    assert_eq!(ids.last().unwrap(), "add-repo");

    // My PRs has no Hide or Toggle Approved; Flagged has no Refresh either.
    cx.simulate_keystrokes("escape");
    navigate(&root, Route::MyPrs, cx);
    cx.simulate_keystrokes("cmd-k");
    let ids = item_ids(&root, cx);
    assert!(ids.contains(&"action:refresh".to_string()));
    assert!(ids.contains(&"filter:drafts".to_string()));
    assert!(!ids.contains(&"filter:approved".to_string()));
    assert!(!ids.contains(&"filter:hide".to_string()));

    cx.simulate_keystrokes("escape");
    navigate(&root, Route::Flagged, cx);
    cx.simulate_keystrokes("cmd-k");
    let ids = item_ids(&root, cx);
    assert!(!ids.contains(&"action:refresh".to_string()));
    assert!(ids.contains(&"filter:stacked".to_string()));
    assert!(!ids.contains(&"filter:approved".to_string()));
    assert!(!ids.contains(&"filter:hide".to_string()));

    // A route change closes the palette.
    navigate(&root, Route::Reviews, cx);
    assert!(palette(&root, cx).is_none());

    // On settings no page commands are registered.
    cx.simulate_keystrokes("escape");
    navigate(&root, Route::Settings, cx);
    cx.simulate_keystrokes("cmd-k");
    let ids = item_ids(&root, cx);
    assert!(!ids.contains(&"action:refresh".to_string()));
    assert!(!ids.iter().any(|id| id.starts_with("filter:")));
}

#[gpui::test]
fn the_detail_page_registers_its_pr_commands(cx: &mut TestAppContext) {
    let (root, cx) = open(cx);
    navigate(
        &root,
        Route::Detail {
            node_id: "PR_kw".into(),
        },
        cx,
    );
    cx.simulate_keystrokes("cmd-k");
    let ids = item_ids(&root, cx);
    for id in [
        "action:refresh",
        "action:copy",
        "pr:Open in GitHub",
        "pr:Approve PR",
        "pr:Merge PR",
        "pr:Assign Label",
    ] {
        assert!(ids.contains(&id.to_string()), "{id} missing from {ids:?}");
    }
    // Not handled by the detail page yet.
    assert!(!ids.iter().any(|id| id.starts_with("ai:")));
    assert!(!ids.contains(&"action:focus-search".to_string()));
}

#[gpui::test]
fn typing_filters_and_enter_runs_the_highlighted_command(cx: &mut TestAppContext) {
    let (root, cx) = open(cx);
    navigate(&root, Route::MyPrs, cx);
    cx.simulate_keystrokes("cmd-k");
    cx.simulate_input("go to rev");
    assert_eq!(item_ids(&root, cx), ["nav:/review-requests", "add-repo"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(palette(&root, cx).is_none());
    let route = cx.update(|_, cx| root.read(cx).state().read(cx).route().clone());
    assert_eq!(route, Route::Reviews);

    // Arrow keys wrap; Enter on a theme command switches the theme.
    cx.simulate_keystrokes("cmd-k");
    cx.simulate_input("theme");
    cx.simulate_keystrokes("up");
    let view = palette(&root, cx).unwrap();
    assert_eq!(cx.update(|_, cx| view.read(cx).highlighted()), 3);
    cx.simulate_keystrokes("up up down");
    assert_eq!(cx.update(|_, cx| view.read(cx).highlighted()), 2);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let appearance = cx.update(|_, cx| root.read(cx).state().read(cx).appearance);
    assert_eq!(appearance, Appearance::Ayu);
}

#[gpui::test]
fn page_commands_dispatch_to_the_screen_that_had_focus(cx: &mut TestAppContext) {
    let (root, cx) = open(cx);
    navigate(&root, Route::MyPrs, cx);
    cx.simulate_keystrokes("cmd-k");
    cx.simulate_input("focus search");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let focused = cx.update(|window, cx| {
        let Some(Screen::MyPrs(view)) = root.read(cx).screen() else {
            panic!("My PRs is not open");
        };
        let table = view.read(cx).table().clone();
        let search = table.read(cx).search_input().clone();
        search.read(cx).focus_handle(cx).is_focused(window)
    });
    assert!(
        focused,
        "Focus Search / Filter focused the table's search box"
    );
}

#[gpui::test]
fn show_shortcuts_opens_the_overlay_for_the_page(cx: &mut TestAppContext) {
    let (root, cx) = open(cx);
    navigate(&root, Route::Reviews, cx);
    cx.simulate_keystrokes("cmd-k");
    cx.simulate_input("keyboard");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let overlay = cx
        .update(|_, cx| root.read(cx).shortcuts().cloned())
        .expect("the shortcut overlay is open");
    assert_eq!(
        cx.update(|_, cx| overlay.read(cx).route().clone()),
        Route::Reviews
    );
    assert!(cx.debug_bounds("shortcut-overlay").is_some());
    cx.simulate_keystrokes("escape");
    assert!(cx.update(|_, cx| root.read(cx).shortcuts().is_none()));
    // `?` toggles it.
    cx.simulate_keystrokes("?");
    assert!(cx.update(|_, cx| root.read(cx).shortcuts().is_some()));
    cx.simulate_keystrokes("?");
    assert!(cx.update(|_, cx| root.read(cx).shortcuts().is_none()));
}
