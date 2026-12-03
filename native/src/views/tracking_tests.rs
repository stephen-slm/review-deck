//! Settings > Tracking driven through the window, with a core backed by `FakeTransport`
//! and a temporary database.

use gpui::{Entity, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, point, px};
use review_deck_core::services::flags::{FlagRuleType, SizeOp, enabled_rule_count};
use review_deck_core::storage::ReviewPriority;
use serde_json::json;

use super::screen_tests::{Harness, click, harness, open, settings_view, state};
use crate::app::{Root, Screen};
use crate::prs::ListKey;
use crate::route::Route;
use crate::views::settings::{SettingsTab, Tracking, TrackingSettings};

const TEAMS: &str = r#"{"data":{"organization":{"teams":{"nodes":[{"slug":"infra","name":"Infra"},{"slug":"web","name":"Web"}],"pageInfo":{"hasNextPage":false,"endCursor":""}}}}}"#;

/// Opens Settings on the Tracking tab with the `4` key.
fn open_tracking<'a>(
    harness: &Harness,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Root>,
    Entity<TrackingSettings>,
    &'a mut VisualTestContext,
) {
    let (root, cx) = open(harness, cx);
    cx.simulate_keystrokes("cmd-4");
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    let view = settings_view(&root, cx);
    assert_eq!(
        cx.update(|_, cx| view.read(cx).tab()),
        SettingsTab::Tracking
    );
    let tracking = cx.update(|_, cx| view.read(cx).tracking().clone());
    (root, tracking, cx)
}

fn data(tracking: &Entity<TrackingSettings>, cx: &mut VisualTestContext) -> Tracking {
    cx.update(|_, cx| tracking.read(cx).data().clone())
}

fn type_into(
    cx: &mut VisualTestContext,
    input: impl FnOnce(&TrackingSettings) -> Entity<gpui_component::input::InputState>,
    tracking: &Entity<TrackingSettings>,
    text: &str,
) {
    let input = cx.update(|_, cx| input(tracking.read(cx)));
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value(text.to_string(), window, cx);
        })
    });
    cx.run_until_parked();
}

/// Clicks `selector`, first scrolling the page so it is well inside the window.
fn tap(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"));
    let overflow = bounds.center().y - px(600.);
    if overflow > px(0.) {
        let at = cx.debug_bounds("settings").unwrap().center();
        cx.simulate_event(ScrollWheelEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), -overflow)),
            ..Default::default()
        });
        cx.run_until_parked();
    }
    click(cx, selector);
}

fn names(priorities: &[ReviewPriority]) -> Vec<String> {
    priorities.iter().map(|p| p.name.clone()).collect()
}

/// A tracked org with the fake's two teams, set up before the window opens.
fn with_org(harness: &Harness) {
    harness.fake.on_graphql("teams(first: 100", TEAMS);
    harness.core.settings().add_tracked_org("acme").unwrap();
    harness
        .core
        .pull_requests()
        .sync_teams_for_org("acme")
        .unwrap();
}

/// Every search answers with two PRs: `p1` (11 lines, branch `feat-p1`) and `p2` (41).
fn with_reviews(harness: &Harness) {
    let node = |id: &str, number: i64, additions: i64| {
        json!({
            "id": id,
            "number": number,
            "title": format!("PR {id}"),
            "url": format!("https://github.com/acme/api/pull/{number}"),
            "state": "OPEN",
            "baseRefName": "main",
            "headRefName": format!("feat-{id}"),
            "additions": additions,
            "deletions": 1,
            "author": {"login": "bob"},
            "repository": {"name": "api", "owner": {"login": "acme"}},
            "createdAt": "2026-11-01T00:00:00Z",
            "updatedAt": "2026-11-20T00:00:00Z",
        })
    };
    let body = json!({"data": {"search": {
        "issueCount": 2,
        "pageInfo": {"hasNextPage": false, "endCursor": ""},
        "nodes": [node("p1", 1, 10), node("p2", 2, 40)],
    }}});
    harness.fake.on_graphql("search(", &body.to_string());
}

#[gpui::test]
fn key_4_opens_tracking_and_h_l_cycle_through_four_tabs(cx: &mut TestAppContext) {
    let harness = harness(true);
    let (root, _, cx) = open_tracking(&harness, cx);
    let view = settings_view(&root, cx);
    let tab = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).tab());
    cx.simulate_keystrokes("l");
    assert_eq!(tab(cx), SettingsTab::General);
    cx.simulate_keystrokes("h");
    assert_eq!(tab(cx), SettingsTab::Tracking);
    cx.simulate_keystrokes("h");
    assert_eq!(tab(cx), SettingsTab::Advanced);
    click(cx, "settings-tab-3");
    assert_eq!(tab(cx), SettingsTab::Tracking);
    assert!(cx.debug_bounds("settings-tracking").is_some());
}

#[gpui::test]
fn adding_an_org_syncs_its_teams_and_removing_it_untracks_it(cx: &mut TestAppContext) {
    let harness = harness(true);
    harness.fake.on_graphql("teams(first: 100", TEAMS);
    let (root, tracking, cx) = open_tracking(&harness, cx);
    let state = state(&root, cx);

    // Blank names are ignored.
    type_into(cx, |t| t.org_input().clone(), &tracking, "   ");
    tap(cx, "tracking-org-add");
    assert!(
        harness
            .core
            .settings()
            .get_tracked_orgs()
            .unwrap()
            .is_empty()
    );

    type_into(cx, |t| t.org_input().clone(), &tracking, " acme ");
    tap(cx, "tracking-org-add");
    assert_eq!(
        harness.core.settings().get_tracked_orgs().unwrap(),
        ["acme"]
    );
    let teams_query = harness
        .fake
        .graphql_calls()
        .into_iter()
        .find(|c| c.query.contains("teams(first: 100"))
        .expect("teams were synced");
    assert_eq!(teams_query.variables.unwrap()["org"], "acme");
    let org = data(&tracking, cx).orgs.remove(0);
    assert_eq!(org.org, "acme");
    let slugs: Vec<_> = org.teams.iter().map(|t| t.team_slug.as_str()).collect();
    assert_eq!(slugs, ["infra", "web"]);
    assert!(org.teams.iter().all(|t| t.enabled));
    assert!(cx.update(|_, cx| tracking.read(cx).org_input().read(cx).value().is_empty()));
    cx.update(|_, cx| {
        let state = state.read(cx);
        assert_eq!(state.prs.settings.teams.len(), 2);
        assert!(
            state
                .toasts
                .items()
                .iter()
                .any(|t| t.message.as_ref() == "Synced 2 teams for acme")
        );
    });
    // The org's teams, priorities and excluded repositories are listed.
    assert!(cx.debug_bounds("tracking-team-acme-web").is_some());
    assert!(cx.debug_bounds("tracking-priority-input-acme").is_some());
    assert!(cx.debug_bounds("tracking-excluded-input-acme").is_some());

    tap(cx, "tracking-org-remove-acme");
    assert!(
        harness
            .core
            .settings()
            .get_tracked_orgs()
            .unwrap()
            .is_empty()
    );
    assert!(data(&tracking, cx).orgs.is_empty());
    cx.update(|_, cx| assert!(state.read(cx).prs.settings.teams.is_empty()));
}

#[gpui::test]
fn a_failed_team_sync_shows_an_error_toast(cx: &mut TestAppContext) {
    let harness = harness(true);
    harness.fake.on_graphql_response(
        "teams(first: 100",
        200,
        r#"{"errors":[{"message":"org not found"}]}"#,
    );
    let (root, tracking, cx) = open_tracking(&harness, cx);
    type_into(cx, |t| t.org_input().clone(), &tracking, "nope");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // The org is tracked; only its teams are missing.
    assert_eq!(
        harness.core.settings().get_tracked_orgs().unwrap(),
        ["nope"]
    );
    assert!(!cx.update(|_, cx| tracking.read(cx).is_syncing("nope")));
    let state = state(&root, cx);
    cx.update(|_, cx| {
        let toasts = state.read(cx).toasts.items().to_vec();
        assert!(
            toasts
                .iter()
                .any(|t| t.message.starts_with("Sync teams for nope:")),
            "{:?}",
            toasts.iter().map(|t| t.message.clone()).collect::<Vec<_>>()
        );
    });
}

#[gpui::test]
fn toggling_a_team_stores_it_and_refetches_review_requests(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_org(&harness);
    with_reviews(&harness);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(Route::Reviews, cx)));
    cx.run_until_parked();
    let fetched = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            state
                .read(cx)
                .prs
                .list(ListKey::ReviewRequests)
                .last_fetched
                .is_some()
        })
    };
    assert!(fetched(cx));

    cx.simulate_keystrokes("cmd-4");
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    tap(cx, "tracking-team-acme-infra");
    let teams = harness.core.settings().get_tracked_teams("acme").unwrap();
    let infra = teams.iter().find(|t| t.team_slug == "infra").unwrap();
    assert!(!infra.enabled);
    assert!(teams.iter().find(|t| t.team_slug == "web").unwrap().enabled);
    // Disabled teams are filtered at fetch time, so Reviews fetches again on its next visit.
    assert!(!fetched(cx));
    cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(Route::Reviews, cx)));
    cx.run_until_parked();
    assert!(fetched(cx));

    cx.simulate_keystrokes("cmd-4");
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    tap(cx, "tracking-team-acme-infra");
    let teams = harness.core.settings().get_tracked_teams("acme").unwrap();
    assert!(teams.iter().all(|t| t.enabled));
}

#[gpui::test]
fn priorities_add_reorder_and_remove(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_org(&harness);
    for name in ["alice", "bob"] {
        harness
            .core
            .settings()
            .add_review_priority("acme", name, "user")
            .unwrap();
    }
    let (root, tracking, cx) = open_tracking(&harness, cx);
    let state = state(&root, cx);
    let stored = || {
        names(
            &harness
                .core
                .settings()
                .get_review_priorities("acme")
                .unwrap(),
        )
    };
    assert_eq!(stored(), ["bob", "alice"]);

    // New entries go to the top; Enter adds too.
    type_into(
        cx,
        |t| t.priority_input("acme").unwrap().clone(),
        &tracking,
        " carol ",
    );
    tap(cx, "tracking-priority-add-acme");
    assert_eq!(stored(), ["carol", "bob", "alice"]);
    assert_eq!(names(&data(&tracking, cx).orgs[0].priorities), stored());
    cx.update(|_, cx| assert!(state.read(cx).prs.settings.priority_names.contains("carol")));

    tap(cx, "tracking-priority-down-acme-user-carol");
    assert_eq!(stored(), ["bob", "carol", "alice"]);
    tap(cx, "tracking-priority-up-acme-user-alice");
    assert_eq!(stored(), ["bob", "alice", "carol"]);
    // The ends do not move further.
    tap(cx, "tracking-priority-up-acme-user-bob");
    assert_eq!(stored(), ["bob", "alice", "carol"]);

    // Teams are added with their type.
    tap(cx, "tracking-priority-kind-acme");
    assert_eq!(
        cx.update(|_, cx| tracking.read(cx).priority_kind("acme")),
        crate::views::settings::PriorityKind::Team
    );
    type_into(
        cx,
        |t| t.priority_input("acme").unwrap().clone(),
        &tracking,
        "infra",
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let all = harness
        .core
        .settings()
        .get_review_priorities("acme")
        .unwrap();
    assert_eq!(
        (all[0].name.as_str(), all[0].kind.as_str()),
        ("infra", "team")
    );

    tap(cx, "tracking-priority-remove-acme-user-alice");
    assert_eq!(stored(), ["infra", "bob", "carol"]);
    cx.update(|_, cx| assert!(!state.read(cx).prs.settings.priority_names.contains("alice")));
}

#[gpui::test]
fn excluded_repositories_apply_to_every_list_search(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_org(&harness);
    with_reviews(&harness);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    let navigate = |cx: &mut VisualTestContext, route: Route| {
        cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(route, cx)));
        cx.run_until_parked();
    };
    // My PRs (the start screen) and Reviews are loaded.
    navigate(cx, Route::Reviews);
    let fetched = |cx: &mut VisualTestContext, key: ListKey| {
        cx.update(|_, cx| state.read(cx).prs.list(key).last_fetched.is_some())
    };
    assert!(fetched(cx, ListKey::MyPrs) && fetched(cx, ListKey::ReviewRequests));
    let searches = |harness: &Harness| -> Vec<String> {
        harness
            .fake
            .graphql_calls()
            .into_iter()
            .filter(|c| c.query.contains("search("))
            .filter_map(|c| c.variables?["query"].as_str().map(str::to_string))
            .collect()
    };
    assert!(searches(&harness).iter().all(|q| !q.contains("-repo:")));

    cx.simulate_keystrokes("cmd-4");
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    let view = settings_view(&root, cx);
    let tracking = cx.update(|_, cx| view.read(cx).tracking().clone());
    let excluded = || harness.core.settings().get_excluded_repos("acme").unwrap();
    let excluded_input = |t: &TrackingSettings| t.excluded_input("acme").unwrap().clone();

    // `org/name` is stored as the bare name, the org matched ignoring case.
    type_into(cx, excluded_input, &tracking, "ACME/legacy");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // Paths and names with spaces are not repository names.
    for text in ["acme/a/b", "other/legacy", "my repo"] {
        type_into(cx, excluded_input, &tracking, text);
        tap(cx, "tracking-excluded-add-acme");
    }
    type_into(cx, excluded_input, &tracking, "sandbox");
    tap(cx, "tracking-excluded-add-acme");
    assert_eq!(excluded(), ["legacy", "sandbox"]);
    assert_eq!(data(&tracking, cx).orgs[0].excluded, ["legacy", "sandbox"]);

    // Every loaded list is stale, and fetches again with the exclusions.
    for key in ListKey::ALL {
        assert!(!fetched(cx, key), "{key:?}");
    }
    let before = searches(&harness).len();
    navigate(cx, Route::Reviews);
    let new = searches(&harness)[before..].to_vec();
    assert!(!new.is_empty());
    assert!(
        new.iter()
            .all(|q| q.ends_with(" -repo:acme/legacy -repo:acme/sandbox")),
        "{new:?}"
    );

    navigate(cx, Route::Settings);
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    tap(cx, "tracking-excluded-remove-acme-legacy");
    assert_eq!(excluded(), ["sandbox"]);
    assert!(!fetched(cx, ListKey::ReviewRequests));
}

#[gpui::test]
fn a_tracking_change_drops_a_review_fetch_in_flight(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_reviews(&harness);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    // Start a fetch and change the teams before it answers.
    cx.update(|_, cx| {
        state.update(cx, |state, cx| {
            state.refresh_list(ListKey::ReviewRequests, cx);
            assert!(state.prs.list(ListKey::ReviewRequests).loading);
            state.tracking_changed(None, &[ListKey::ReviewRequests], cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let list = state.read(cx).prs.list(ListKey::ReviewRequests);
        assert!(!list.loading);
        assert!(list.last_fetched.is_none(), "the stale answer was dropped");
        assert!(list.page.items.is_empty());
    });
}

#[gpui::test]
fn an_out_of_order_reload_still_marks_review_requests_stale(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_org(&harness);
    with_reviews(&harness);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(Route::Reviews, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-4");
    cx.run_until_parked();
    let view = settings_view(&root, cx);
    let tracking = cx.update(|_, cx| view.read(cx).tracking().clone());
    let fetched = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            state
                .read(cx)
                .prs
                .list(ListKey::ReviewRequests)
                .last_fetched
                .is_some()
        })
    };
    assert!(fetched(cx));
    let (current, applied) = cx.update(|_, cx| {
        (
            tracking.read(cx).data().clone(),
            tracking.read(cx).applied(),
        )
    });
    assert!(applied > 0);
    let lists = crate::prs::read_list_settings(&harness.core);
    // A reload older than the one shown: its snapshot is ignored, its effect is not.
    cx.update(|_, cx| {
        tracking.update(cx, |tracking, cx| {
            tracking.land_team_reload(applied, Tracking::default(), lists, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(data(&tracking, cx), current);
    assert!(!fetched(cx));
}

#[gpui::test]
fn orgs_are_not_tracked_twice_under_another_case(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_org(&harness);
    let (root, tracking, cx) = open_tracking(&harness, cx);
    type_into(cx, |t| t.org_input().clone(), &tracking, " ACME ");
    tap(cx, "tracking-org-add");
    assert_eq!(
        harness.core.settings().get_tracked_orgs().unwrap(),
        ["acme"]
    );
    let state = state(&root, cx);
    cx.update(|_, cx| {
        assert!(
            state
                .read(cx)
                .toasts
                .items()
                .iter()
                .any(|t| t.message.as_ref() == "Add organization: acme is already tracked")
        );
    });
}

#[gpui::test]
fn a_user_and_a_team_with_the_same_name_are_separate_rows(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_org(&harness);
    for kind in ["user", "team"] {
        harness
            .core
            .settings()
            .add_review_priority("acme", "infra", kind)
            .unwrap();
    }
    let (_, _, cx) = open_tracking(&harness, cx);
    assert!(
        cx.debug_bounds("tracking-priority-remove-acme-user-infra")
            .is_some()
    );
    tap(cx, "tracking-priority-remove-acme-team-infra");
    let left = harness
        .core
        .settings()
        .get_review_priorities("acme")
        .unwrap();
    assert_eq!(
        left.iter()
            .map(|p| (p.name.as_str(), p.kind.as_str()))
            .collect::<Vec<_>>(),
        [("infra", "user")]
    );
}

#[gpui::test]
fn tracked_repositories_are_listed_and_removed(cx: &mut TestAppContext) {
    let harness = harness(true);
    let repo = harness
        .core
        .db()
        .insert_tracked_repo("/tmp/api", "acme", "api", "git@github.com:acme/api.git")
        .unwrap();
    let (_, tracking, cx) = open_tracking(&harness, cx);
    assert_eq!(data(&tracking, cx).repos, std::slice::from_ref(&repo));
    // Selectors are static; the first repo in a fresh database has ID 1.
    assert_eq!(repo.id, 1);
    tap(cx, "tracking-repo-remove-1");
    assert!(harness.core.repos().get_tracked_repos().unwrap().is_empty());
    assert!(data(&tracking, cx).repos.is_empty());
}

#[gpui::test]
fn flag_rules_add_toggle_and_remove_update_flagged(cx: &mut TestAppContext) {
    let harness = harness(true);
    with_reviews(&harness);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    // Flagged shows what the review lists loaded.
    cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(Route::Reviews, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-4");
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    let view = settings_view(&root, cx);
    let tracking = cx.update(|_, cx| view.read(cx).tracking().clone());
    let flagged = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let state = state.read(cx);
            assert_eq!(state.badges.flagged, state.prs.flagged().len());
            (
                state.badges.flagged,
                enabled_rule_count(&state.prs.settings.flag_rules),
            )
        })
    };
    assert_eq!(flagged(cx), (0, 0));

    // A size rule: switch the form to size and the operator to "<".
    tap(cx, "flag-rule-kind");
    assert_eq!(
        cx.update(|_, cx| tracking.read(cx).rule_kind()),
        FlagRuleType::Size
    );
    tap(cx, "flag-size-op");
    assert_eq!(cx.update(|_, cx| tracking.read(cx).size_op()), SizeOp::Lt);
    // Negative sizes are not added.
    type_into(cx, |t| t.size_input().clone(), &tracking, "-5");
    tap(cx, "flag-rule-add");
    assert!(harness.core.flags().load_rules("").is_empty());
    type_into(cx, |t| t.size_input().clone(), &tracking, "20");
    tap(cx, "flag-rule-add");
    let rules = harness.core.flags().load_rules("");
    assert_eq!(rules.len(), 1);
    assert_eq!(
        (rules[0].kind, rules[0].size_op, rules[0].size_value),
        (FlagRuleType::Size, Some(SizeOp::Lt), Some(20))
    );
    assert_eq!(flagged(cx), (1, 1), "p1 has 11 lines");

    // Disabling the rule unflags; enabling it flags again.
    tap(cx, "flag-rule-toggle-0");
    assert!(!harness.core.flags().load_rules("")[0].enabled);
    assert_eq!(flagged(cx), (0, 0));
    tap(cx, "flag-rule-toggle-0");
    assert_eq!(flagged(cx), (1, 1));

    // A keyword rule, matched against the branch.
    tap(cx, "flag-rule-kind");
    type_into(cx, |t| t.keyword_input().clone(), &tracking, " FEAT-P2 ");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let rules = harness.core.flags().load_rules("");
    assert_eq!(rules[1].keyword.as_deref(), Some("FEAT-P2"));
    assert_eq!(flagged(cx), (2, 2));
    assert_eq!(data(&tracking, cx).rules, rules);

    tap(cx, "flag-rule-remove-0");
    let rules = harness.core.flags().load_rules("");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].kind, FlagRuleType::Keyword);
    assert_eq!(flagged(cx), (1, 1));

    // The Flagged page lists what the rules match, without a restart.
    cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(Route::Flagged, cx)));
    cx.run_until_parked();
    let table = cx.update(|_, cx| match root.read(cx).screen() {
        Some(Screen::Flagged(view)) => view.read(cx).table().clone(),
        _ => panic!("flagged is not open"),
    });
    assert_eq!(cx.update(|_, cx| table.read(cx).visible_ids()), ["p2"]);
}
