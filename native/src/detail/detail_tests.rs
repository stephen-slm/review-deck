//! The detail screen driven through the window, with a core on `FakeTransport`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use review_deck_core::github::Transport;
use review_deck_core::github::fake::{FakeTransport, json_response};
use review_deck_core::services::Core;
use review_deck_core::storage::Db;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::view::{Overlay, PrDetail, Section};
use crate::app::{Root, Screen};
use crate::route::Route;
use crate::state::AppState;
use crate::ui::toast::ToastKind;

const VIEWER: &str = r#"{"data":{"viewer":{"login":"octocat","name":"Mona","avatarUrl":""}}}"#;
pub(super) const NODE: &str = "PR_1";

pub(super) struct Harness {
    _dir: TempDir,
    pub(super) core: Arc<Core>,
    pub(super) fake: FakeTransport,
}

pub(super) fn pr_node(title: &str, head: &str) -> Value {
    json!({
        "id": NODE,
        "number": 7,
        "title": title,
        "url": "https://github.com/acme/app/pull/7",
        "state": "OPEN",
        "body": "Adds **things**.",
        "mergeable": "MERGEABLE",
        "reviewDecision": "APPROVED",
        "baseRefName": "main",
        "headRefName": "feat-x",
        "headRefOid": head,
        "additions": 3,
        "deletions": 1,
        "changedFiles": 1,
        "author": {"login": "bob", "avatarUrl": ""},
        "repository": {"name": "app", "owner": {"login": "acme"}},
        "createdAt": "2026-11-01T00:00:00Z",
        "updatedAt": "2026-11-20T00:00:00Z",
        "reviews": {"nodes": [{
            "id": "RV_1",
            "author": {"login": "octocat", "avatarUrl": ""},
            "state": "COMMENTED",
            "body": "",
            "submittedAt": "2026-11-10T00:00:00Z",
            "commit": {"oid": "base1"}
        }]},
    })
}

fn set_pr(fake: &FakeTransport, title: &str, head: &str) {
    set_pr_node(fake, pr_node(title, head));
}

pub(super) fn set_pr_node(fake: &FakeTransport, node: Value) {
    fake.on_graphql(
        "pullRequest(number: $number)",
        &json!({"data": {"repository": {"pullRequest": node}}}).to_string(),
    );
    fake.on_graphql(
        "node(id: $id){... on PullRequest{id,number",
        &json!({"data": {"node": node}}).to_string(),
    );
}

pub(super) fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeTransport::new();
    let transport = fake.clone();
    let db = Db::open(dir.path().join("reviewdeck.db")).unwrap();
    let core = Core::open_with(db, move |_: &str| {
        Ok(Arc::new(transport.clone()) as Arc<dyn Transport>)
    })
    .unwrap();
    fake.on_graphql("{viewer{", VIEWER);
    core.auth().login("tok").unwrap();
    // Every list search finds the PR, so the lists hold it before the detail opens.
    let mut listed = pr_node("Listed title", "head1");
    listed["commits"] = json!({"totalCount": 1, "nodes": []});
    fake.on_graphql(
        "search(",
        &json!({"data": {"search": {
            "issueCount": 1,
            "pageInfo": {"hasNextPage": false, "endCursor": ""},
            "nodes": [listed],
        }}})
        .to_string(),
    );
    set_pr(&fake, "Fresh title", "head1");
    fake.on_graphql(
        "checkSuites",
        &json!({"data": {"node": {"commits": {"nodes": [{"commit": {"checkSuites": {"nodes": [
            {"checkRuns": {"nodes": [
                {"name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS",
                 "detailsUrl": "https://ci.example/lint"},
                {"name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
                 "detailsUrl": "https://ci.example/test"}
            ]}}
        ]}}}]}}}})
        .to_string(),
    );
    fake.on_graphql(
        "commits(first: 250)",
        &json!({"data": {"node": {"commits": {"nodes": [
            {"commit": {"oid": "aaaaaaa1", "messageHeadline": "first", "message": "first",
                "additions": 1, "deletions": 0, "committedDate": "2026-11-02T00:00:00Z",
                "author": {"name": "Bob", "user": {"login": "bob", "avatarUrl": ""}}}},
            {"commit": {"oid": "bbbbbbb2", "messageHeadline": "second", "message": "second",
                "additions": 2, "deletions": 1, "committedDate": "2026-11-03T00:00:00Z",
                "author": {"name": "Bob", "user": {"login": "bob", "avatarUrl": ""}}}}
        ]}}}})
        .to_string(),
    );
    fake.on_graphql(
        "reviewThreads(first: 100)",
        r#"{"data":{"node":{"comments":{"nodes":[]},"reviewThreads":{"nodes":[]}}}}"#,
    );
    fake.on_get(
        "/pulls/7/files",
        json_response(
            &json!([{
                "filename": "src/a.rs", "status": "modified", "additions": 1, "deletions": 0,
                "changes": 1, "patch": "@@ -11,2 +11,3 @@\n a\n+b\n c"
            }])
            .to_string(),
        ),
    );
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

/// Opens the detail route without letting background work run.
pub(super) fn navigate_detail(root: &Entity<Root>, cx: &mut VisualTestContext) -> Entity<PrDetail> {
    let state = state(root, cx);
    cx.update(|_, cx| {
        state.update(cx, |state, cx| {
            state.navigate(
                Route::Detail {
                    node_id: NODE.into(),
                },
                cx,
            )
        })
    });
    detail(root, cx)
}

fn detail(root: &Entity<Root>, cx: &mut VisualTestContext) -> Entity<PrDetail> {
    cx.update(|_, cx| match root.read(cx).screen() {
        Some(Screen::Detail(view, _)) => view.clone(),
        _ => panic!("the detail screen is not open"),
    })
}

pub(super) fn open_detail<'a>(
    harness: &Harness,
    cx: &'a mut TestAppContext,
) -> (Entity<Root>, Entity<PrDetail>, &'a mut VisualTestContext) {
    let (root, cx) = open(harness, cx);
    let view = navigate_detail(&root, cx);
    cx.run_until_parked();
    (root, view, cx)
}

pub(super) fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

pub(super) fn calls(harness: &Harness, pattern: &str) -> Vec<Value> {
    harness
        .fake
        .graphql_calls()
        .into_iter()
        .filter(|call| call.query.contains(pattern))
        .map(|call| call.variables.unwrap_or_default())
        .collect()
}

pub(super) fn toasts(root: &Entity<Root>, cx: &mut VisualTestContext) -> Vec<(String, ToastKind)> {
    let state = state(root, cx);
    cx.update(|_, cx| {
        state
            .read(cx)
            .toasts
            .items()
            .iter()
            .map(|t| (t.message.to_string(), t.kind))
            .collect()
    })
}

fn title(view: &Entity<PrDetail>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| view.read(cx).pull_request().unwrap().title.clone())
}

#[gpui::test]
fn detail_renders_the_listed_pr_then_refreshes_everything(cx: &mut TestAppContext) {
    let harness = harness();
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    assert!(cx.update(|_, cx| state.read(cx).find_pr(NODE).is_some()));

    let view = navigate_detail(&root, cx);
    assert_eq!(
        title(&view, cx),
        "Listed title",
        "renders at once from the lists"
    );
    cx.run_until_parked();

    assert_eq!(title(&view, cx), "Fresh title");
    assert!(cx.debug_bounds("detail-header").is_some());
    assert!(cx.debug_bounds("detail-rail").is_some());
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.check_runs().unwrap().len(), 2);
        let commits: Vec<_> = view
            .pr_commits()
            .unwrap()
            .iter()
            .map(|c| c.oid.as_str())
            .collect();
        assert_eq!(commits, ["bbbbbbb2", "aaaaaaa1"], "newest first");
        assert!(view.comments().is_some());
        assert_eq!(view.file_tree().read(cx).rows().len(), 2);
    });
    // The fast path refetches by owner, repo and number.
    assert_eq!(calls(&harness, "pullRequest(number: $number)").len(), 1);

    // The periodic refresh reloads the PR and the checks; with `updatedAt` and the head
    // unchanged, files, commits and comments stay.
    let files = |harness: &Harness| {
        harness
            .fake
            .get_calls()
            .iter()
            .filter(|(url, _)| url.contains("/pulls/7/files"))
            .count()
    };
    set_pr(&harness.fake, "Polled title", "head1");
    let interval = cx.update(|_, cx| view.read(cx).refresh_interval());
    let tick = Duration::from_secs(interval) + Duration::from_millis(10);
    cx.executor().advance_clock(tick);
    cx.run_until_parked();
    assert_eq!(title(&view, cx), "Polled title");
    assert_eq!(calls(&harness, "checkSuites").len(), 2);
    assert_eq!(calls(&harness, "commits(first: 250)").len(), 1);
    assert_eq!(calls(&harness, "reviewThreads(first: 100)").len(), 1);
    assert_eq!(files(&harness), 1);

    // A changed PR reloads everything.
    let mut node = pr_node("Updated title", "head1");
    node["updatedAt"] = json!("2026-11-21T00:00:00Z");
    set_pr_node(&harness.fake, node);
    cx.executor().advance_clock(tick);
    cx.run_until_parked();
    assert_eq!(calls(&harness, "checkSuites").len(), 3);
    assert_eq!(calls(&harness, "commits(first: 250)").len(), 2);
    assert_eq!(calls(&harness, "reviewThreads(first: 100)").len(), 2);
    assert_eq!(files(&harness), 2);

    // Escape with nothing open goes back.
    cx.simulate_keystrokes("escape");
    assert_eq!(
        cx.update(|_, cx| state.read(cx).route().clone()),
        Route::MyPrs
    );
}

#[gpui::test]
fn an_unknown_pr_that_fails_to_load_says_so(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql_response(
        "node(id: $id){... on PullRequest{id,number",
        200,
        r#"{"errors":[{"message":"Could not resolve to a node"}]}"#,
    );
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    cx.update(|_, cx| {
        state.update(cx, |state, cx| {
            state.navigate(
                Route::Detail {
                    node_id: "PR_missing".into(),
                },
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("detail-not-found").is_some());
    click(cx, "detail-go-back");
    assert_eq!(
        cx.update(|_, cx| state.read(cx).route().clone()),
        Route::MyPrs
    );
}

#[gpui::test]
fn approve_disables_while_running_and_shows_errors_inline(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql_response(
        "addPullRequestReview(",
        200,
        r#"{"errors":[{"message":"insufficient scopes"}]}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);
    assert!(cx.update(|_, cx| view.read(cx).can_approve(cx)));

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.approve(cx);
            assert!(view.action_state().approving);
            assert!(!view.can_approve(cx), "disabled while running");
            view.approve(cx);
        })
    });
    cx.run_until_parked();

    assert_eq!(calls(&harness, "addPullRequestReview(").len(), 1);
    cx.update(|_, cx| {
        let actions = view.read(cx).action_state();
        assert!(!actions.approving && !actions.approved);
        assert!(
            actions
                .approve_error
                .as_deref()
                .unwrap()
                .contains("insufficient scopes")
        );
        assert!(view.read(cx).can_approve(cx), "re-enabled after the error");
    });
    assert!(cx.debug_bounds("detail-approve-error").is_some());
    assert!(
        toasts(&root, cx).is_empty(),
        "inline only, as DetailApproveButton"
    );

    // Shift+A approves; success shows "Approved".
    harness.fake.on_graphql(
        "addPullRequestReview(",
        r#"{"data":{"addPullRequestReview":{"pullRequestReview":{"id":"R1"}}}}"#,
    );
    cx.simulate_keystrokes("shift-a");
    cx.run_until_parked();
    let sent = calls(&harness, "addPullRequestReview(");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1]["input"]["event"], "APPROVE");
    assert!(cx.update(|_, cx| view.read(cx).action_state().approved));
    assert!(cx.debug_bounds("detail-approved").is_some());
    assert!(toasts(&root, cx).is_empty(), "no success toast either");
}

#[gpui::test]
fn request_changes_box_submits_with_cmd_enter(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "addPullRequestReview(",
        r#"{"data":{"addPullRequestReview":{"pullRequestReview":{"id":"R1"}}}}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);

    cx.simulate_keystrokes("d");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).overlay()),
        Some(Overlay::RequestChanges)
    );
    // An empty body does nothing; Escape closes the box.
    cx.simulate_keystrokes("cmd-enter");
    assert!(calls(&harness, "addPullRequestReview(").is_empty());
    cx.simulate_keystrokes("escape");
    assert_eq!(cx.update(|_, cx| view.read(cx).overlay()), None);

    cx.simulate_keystrokes("d");
    cx.simulate_input("Please add tests");
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();

    let sent = calls(&harness, "addPullRequestReview(");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["input"]["event"], "REQUEST_CHANGES");
    assert_eq!(sent[0]["input"]["body"], "Please add tests");
    assert_eq!(cx.update(|_, cx| view.read(cx).overlay()), None);
    assert!(
        toasts(&root, cx).is_empty(),
        "DetailRequestChangesButton never toasted"
    );
    // Reopened, the box starts empty.
    cx.simulate_keystrokes("d");
    let body = cx.update(|_, cx| view.read(cx).request_input().read(cx).value().to_string());
    assert_eq!(body, "");
}

#[gpui::test]
fn merge_squashes_then_goes_back(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "mergePullRequest(",
        r#"{"data":{"mergePullRequest":{"pullRequest":{"state":"MERGED","merged":true}}}}"#,
    );
    let (root, _view, cx) = open_detail(&harness, cx);
    assert!(
        cx.debug_bounds("detail-merge-method").is_none(),
        "no method chooser"
    );

    cx.simulate_keystrokes("m");
    cx.run_until_parked();
    let sent = calls(&harness, "mergePullRequest(");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["input"]["mergeMethod"], "SQUASH");
    let state = state(&root, cx);
    assert_eq!(
        cx.update(|_, cx| state.read(cx).route().clone()),
        Route::MyPrs
    );
    assert!(
        toasts(&root, cx).is_empty(),
        "DetailMergeButton never toasted"
    );
}

#[gpui::test]
fn ambiguous_merge_checks_github_once_and_accepts_a_confirmed_merge(cx: &mut TestAppContext) {
    let harness = harness();
    let (root, view, cx) = open_detail(&harness, cx);
    let before = calls(&harness, "pullRequest(number: $number)").len();
    harness
        .fake
        .on_graphql_response("mergePullRequest(", 504, "<html>proxy timed out</html>");
    let mut merged = pr_node("Fresh title", "head1");
    merged["state"] = json!("MERGED");
    set_pr_node(&harness.fake, merged);

    cx.simulate_keystrokes("m");
    cx.run_until_parked();

    assert_eq!(calls(&harness, "mergePullRequest(").len(), 1);
    assert_eq!(
        calls(&harness, "pullRequest(number: $number)").len(),
        before + 1
    );
    cx.update(|_, cx| {
        let actions = view.read(cx).action_state();
        assert!(!actions.merging);
        assert!(actions.merge_error.is_none());
        assert_eq!(actions.merge_result.as_deref(), Some("merged"));
        assert_eq!(root.read(cx).state().read(cx).route(), &Route::MyPrs);
    });
}

#[gpui::test]
fn a_refresh_asked_for_mid_refresh_runs_after_it(cx: &mut TestAppContext) {
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);
    let fetches = || calls(&harness, "pullRequest(number: $number)").len();
    assert_eq!(fetches(), 1);

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.refresh(cx);
            assert!(view.is_refreshing());
            // As an action finishing while the first refresh is in flight.
            view.refresh(cx);
            view.refresh(cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(fetches(), 3, "the queued refresh ran once, after the first");
    assert!(!cx.update(|_, cx| view.read(cx).is_refreshing()));
}

#[gpui::test]
fn checks_and_commits_rows_select_with_j_k_and_open(cx: &mut TestAppContext) {
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);

    cx.simulate_keystrokes("5");
    assert_eq!(cx.update(|_, cx| view.read(cx).section()), Section::Checks);
    // Failed checks sort first.
    cx.simulate_keystrokes("j enter");
    assert_eq!(cx.opened_url().as_deref(), Some("https://ci.example/test"));
    cx.simulate_keystrokes("j o");
    assert_eq!(cx.opened_url().as_deref(), Some("https://ci.example/lint"));
    // At the last row, j stays.
    cx.simulate_keystrokes("j enter");
    assert_eq!(cx.opened_url().as_deref(), Some("https://ci.example/lint"));

    cx.simulate_keystrokes("6");
    assert_eq!(cx.update(|_, cx| view.read(cx).section()), Section::Commits);
    // No row yet: o opens the PR.
    cx.simulate_keystrokes("o");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/acme/app/pull/7")
    );
    cx.simulate_keystrokes("k enter");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/acme/app/pull/7/commits/aaaaaaa1"),
        "k from nothing selects the last (oldest) commit"
    );
    cx.simulate_keystrokes("k o");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/acme/app/pull/7/commits/bbbbbbb2")
    );
}

#[gpui::test]
fn gg_and_shift_g_jump_to_the_first_and_last_row(cx: &mut TestAppContext) {
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);

    cx.simulate_keystrokes("5 shift-g enter");
    assert_eq!(cx.opened_url().as_deref(), Some("https://ci.example/lint"));
    cx.simulate_keystrokes("g g enter");
    assert_eq!(cx.opened_url().as_deref(), Some("https://ci.example/test"));
    assert_eq!(cx.update(|_, cx| view.read(cx).section()), Section::Checks);
}

#[gpui::test]
fn reviewer_picker_requests_a_review(cx: &mut TestAppContext) {
    let harness = harness();
    harness.core.settings().add_tracked_org("acme").unwrap();
    harness
        .core
        .db()
        .upsert_org_members(
            "acme",
            &[
                review_deck_core::github::models::User {
                    node_id: "U_alice".into(),
                    login: "alice".into(),
                    name: "Alice".into(),
                    avatar_url: String::new(),
                },
                review_deck_core::github::models::User {
                    node_id: "U_carol".into(),
                    login: "carol".into(),
                    name: "Carol".into(),
                    avatar_url: String::new(),
                },
            ],
        )
        .unwrap();
    harness.fake.on_graphql(
        "requestReviews(",
        r#"{"data":{"requestReviews":{"pullRequest":{"id":"PR_1"}}}}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);

    cx.simulate_keystrokes("a");
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| view.read(cx).overlay()),
        Some(Overlay::Reviewers)
    );
    cx.simulate_input("car");
    let picker = cx.update(|_, cx| view.read(cx).reviewer_picker().clone());
    let logins: Vec<String> = cx.update(|_, cx| {
        picker
            .read(cx)
            .visible(cx)
            .into_iter()
            .map(|u| u.login)
            .collect()
    });
    assert_eq!(logins, ["carol"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    let sent = calls(&harness, "requestReviews(");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["input"]["userIds"], json!(["U_carol"]));
    assert_eq!(cx.update(|_, cx| view.read(cx).overlay()), None);
    assert!(
        toasts(&root, cx)
            .iter()
            .any(|(m, k)| *k == ToastKind::Success && m.contains("carol"))
    );
}

#[gpui::test]
fn a_draft_can_be_marked_ready(cx: &mut TestAppContext) {
    let harness = harness();
    let mut node = pr_node("Draft", "head1");
    node["isDraft"] = json!(true);
    set_pr_node(&harness.fake, node);
    harness.fake.on_graphql(
        "markPullRequestReadyForReview(",
        r#"{"data":{"markPullRequestReadyForReview":{"pullRequest":{"id":"PR_1"}}}}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);
    assert!(cx.update(|_, cx| view.read(cx).pull_request().unwrap().is_draft));
    assert!(
        !cx.update(|_, cx| view.read(cx).can_merge()),
        "drafts cannot merge"
    );

    // The refresh after the action fetches the PR as GitHub now has it.
    set_pr(&harness.fake, "Draft", "head1");
    click(cx, "detail-ready");
    let sent = calls(&harness, "markPullRequestReadyForReview(");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["input"]["pullRequestId"], NODE);
    assert!(!cx.update(|_, cx| view.read(cx).pull_request().unwrap().is_draft));
    assert!(
        toasts(&root, cx).is_empty(),
        "DetailReadyForReviewButton never toasted"
    );
}

#[gpui::test]
fn the_viewers_own_pr_cannot_be_approved_or_have_changes_requested(cx: &mut TestAppContext) {
    let harness = harness();
    let mut node = pr_node("Mine", "head1");
    node["author"] = json!({"login": "octocat", "avatarUrl": ""});
    set_pr_node(&harness.fake, node);
    let (_root, view, cx) = open_detail(&harness, cx);
    assert!(cx.update(|_, cx| view.read(cx).is_own_pr(cx)));
    assert!(!cx.update(|_, cx| view.read(cx).can_approve(cx)));

    cx.simulate_keystrokes("shift-a d");
    cx.run_until_parked();
    assert!(calls(&harness, "addPullRequestReview(").is_empty());
    assert_eq!(cx.update(|_, cx| view.read(cx).overlay()), None);
}

#[gpui::test]
fn clicking_an_open_overlays_trigger_closes_it(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "labels(first: 100",
        r#"{"data":{"repository":{"labels":{"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":""}}}}}"#,
    );
    let (_root, view, cx) = open_detail(&harness, cx);
    let overlay = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).overlay());

    click(cx, "detail-assign-label");
    assert_eq!(overlay(cx), Some(Overlay::Labels));
    click(cx, "detail-assign-label");
    assert_eq!(overlay(cx), None);
    click(cx, "detail-assign-label");
    assert_eq!(
        overlay(cx),
        Some(Overlay::Labels),
        "the next click opens it again"
    );
    // A click elsewhere closes it, and does not swallow the next trigger click.
    click(cx, "detail-header");
    assert_eq!(overlay(cx), None);
    click(cx, "detail-assign-label");
    assert_eq!(overlay(cx), Some(Overlay::Labels));
}

#[gpui::test]
fn label_picker_adds_and_removes_labels(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "labels(first: 100",
        r#"{"data":{"repository":{"labels":{"nodes":[{"id":"L1","name":"bug","color":"d73a4a"},{"id":"L2","name":"docs","color":"0075ca"}],"pageInfo":{"hasNextPage":false,"endCursor":""}}}}}"#,
    );
    harness.fake.on_graphql(
        "addLabelsToLabelable(",
        r#"{"data":{"addLabelsToLabelable":{"labelable":{"__typename":"PullRequest"}}}}"#,
    );
    harness.fake.on_graphql(
        "removeLabelsFromLabelable(",
        r#"{"data":{"removeLabelsFromLabelable":{"labelable":{"__typename":"PullRequest"}}}}"#,
    );
    let (_root, view, cx) = open_detail(&harness, cx);

    cx.simulate_keystrokes("b");
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| view.read(cx).overlay()),
        Some(Overlay::Labels)
    );
    // Typing filters; Enter toggles the highlighted label.
    cx.simulate_input("bu");
    let picker = cx.update(|_, cx| view.read(cx).label_picker().clone());
    let names: Vec<String> = cx.update(|_, cx| {
        picker
            .read(cx)
            .visible(cx)
            .into_iter()
            .map(|l| l.name)
            .collect()
    });
    assert_eq!(names, ["bug"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    let added = calls(&harness, "addLabelsToLabelable(");
    assert_eq!(added.len(), 1);
    assert_eq!(added[0]["input"]["labelIds"], json!(["L1"]));
    let labels = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.update(|_, cx| {
            view.read(cx)
                .pull_request()
                .unwrap()
                .labels
                .iter()
                .map(|l| l.name.clone())
                .collect()
        })
    };
    // The refresh's PR has no labels yet; the picker's state is what GitHub now holds.
    assert!(cx.update(|_, cx| picker.read(cx).is_applied("L1")));

    click(cx, "label-option-bug");
    let removed = calls(&harness, "removeLabelsFromLabelable(");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0]["input"]["labelIds"], json!(["L1"]));
    assert!(!cx.update(|_, cx| picker.read(cx).is_applied("L1")));
    assert!(!labels(cx).contains(&"bug".to_string()));

    cx.simulate_keystrokes("escape");
    assert_eq!(cx.update(|_, cx| view.read(cx).overlay()), None);
}

#[gpui::test]
fn expanding_context_fetches_head_content(cx: &mut TestAppContext) {
    let harness = harness();
    let content: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    harness.fake.on_get("/contents/", json_response(&content));
    let (_root, view, cx) = open_detail(&harness, cx);
    super::review_tests::show_files(&view, cx);

    assert!(cx.debug_bounds("expand-trailing-0").is_none());
    click(cx, "expand-all-0-0");
    let fetched: Vec<_> = harness
        .fake
        .get_calls()
        .into_iter()
        .filter(|(url, _)| url.contains("/contents/"))
        .collect();
    assert_eq!(fetched.len(), 1);
    assert!(
        fetched[0]
            .0
            .ends_with("/repos/acme/app/contents/src/a.rs?ref=head1")
    );
    // With the content known, the lines after the last hunk can be shown too.
    assert!(cx.debug_bounds("expand-trailing-0").is_some());
}

const FORK_HEAD: &str = "057df26bae7bd2f6c572462684302ea58c8fbdef";

fn set_fork_patch(fake: &FakeTransport) {
    // GitHub's /files response for a fork uses the base repository in the
    // contents link and the fork's exact commit as its ref.
    fake.on_get(
        "/pulls/7/files",
        json_response(
            &json!([{
                "filename": "src/a.rs", "status": "modified", "additions": 1, "deletions": 0,
                "changes": 1, "patch": "@@ -11,2 +11,3 @@\n a\n+b\n c",
                "contents_url": format!("https://api.github.com/repos/acme/app/contents/src%2Fa.rs?ref={FORK_HEAD}"),
            }])
            .to_string(),
        ),
    );
}

#[gpui::test]
fn expanding_fork_context_uses_githubs_base_repo_and_fork_commit(cx: &mut TestAppContext) {
    let harness = harness();
    set_pr(&harness.fake, "Fork PR", FORK_HEAD);
    set_fork_patch(&harness.fake);
    let content: String = (1..=20).map(|n| format!("fork line {n}\n")).collect();
    let url = format!("/repos/acme/app/contents/src/a.rs?ref={FORK_HEAD}");
    harness.fake.on_get(&url, json_response(&content));

    let (_root, view, cx) = open_detail(&harness, cx);
    super::review_tests::show_files(&view, cx);
    click(cx, "expand-all-0-0");

    assert!(cx.debug_bounds("expand-trailing-0").is_some());
    let fetched: Vec<_> = harness
        .fake
        .get_calls()
        .into_iter()
        .filter(|(url, _)| url.contains("/contents/"))
        .collect();
    assert_eq!(fetched.len(), 1);
    assert!(fetched[0].0.ends_with(&url));
}

#[gpui::test]
fn context_is_unavailable_until_patch_and_pr_head_agree(cx: &mut TestAppContext) {
    let harness = harness();
    // The upstream files endpoint has moved to a newer head, while the PR response
    // still reports the old one. The patch remains usable but expansion is unsafe.
    set_fork_patch(&harness.fake);

    let (_root, view, cx) = open_detail(&harness, cx);
    super::review_tests::show_files(&view, cx);
    assert!(cx.debug_bounds("code-0-new-12").is_some());
    assert!(cx.debug_bounds("expand-all-0-0").is_none());

    set_pr(&harness.fake, "Fork PR", FORK_HEAD);
    cx.update(|_, cx| view.update(cx, |view, cx| view.refresh(cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("expand-all-0-0").is_some());
}

#[gpui::test]
#[ignore = "manual timing for a scaled Files-tab fixture"]
fn time_first_usable_diff_and_refreshes(cx: &mut TestAppContext) {
    use std::time::Instant;

    let harness = harness();
    let context: String = (0..120)
        .map(|n| format!(" let value_{n} = {n};\n"))
        .collect();
    let mut files: Vec<_> = (0..36)
        .map(|n| {
            json!({
                "filename": format!("src/file_{n:02}.rs"),
                "status": "modified",
                "additions": 1,
                "deletions": 1,
                "changes": 2,
                "patch": format!("@@ -11,121 +11,121 @@\n-old()\n+new()\n{context}"),
            })
        })
        .collect();
    harness
        .fake
        .on_get("/pulls/7/files", json_response(&json!(files).to_string()));

    let (root, cx) = open(&harness, cx);
    let first = Instant::now();
    let view = navigate_detail(&root, cx);
    super::review_tests::show_files(&view, cx);
    assert!(cx.debug_bounds("code-0-new-11").is_some());
    eprintln!("first usable diff: {:?}", first.elapsed());

    let refresh = |cx: &mut VisualTestContext| {
        let timer = Instant::now();
        cx.update(|_, cx| view.update(cx, |view, cx| view.refresh(cx)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("code-0-new-11").is_some());
        timer.elapsed()
    };
    eprintln!("unchanged refresh: {:?}", refresh(cx));

    files[0]["patch"] = json!(format!(
        "@@ -11,121 +11,121 @@\n-old()\n+updated()\n{context}"
    ));
    set_pr(&harness.fake, "Fresh title", "head2");
    harness
        .fake
        .on_get("/pulls/7/files", json_response(&json!(files).to_string()));
    eprintln!("one-file refresh: {:?}", refresh(cx));
}

#[gpui::test]
fn viewed_marks_persist_per_head(cx: &mut TestAppContext) {
    let harness = harness();
    let (root, view, cx) = open_detail(&harness, cx);
    let pane = cx.update(|_, cx| view.read(cx).diff_pane().clone());
    cx.update(|_, cx| pane.update(cx, |pane, cx| pane.toggle_viewed("src/a.rs", cx)));
    let stored = harness
        .core
        .settings()
        .get_setting(&super::viewed::setting_key(NODE))
        .unwrap()
        .unwrap();
    assert!(stored.contains("head1") && stored.contains("src/a.rs"));

    // Reopening the PR keeps the mark.
    cx.simulate_keystrokes("escape");
    let view = navigate_detail(&root, cx);
    cx.run_until_parked();
    let pane = cx.update(|_, cx| view.read(cx).diff_pane().clone());
    assert!(cx.update(|_, cx| pane.read(cx).is_viewed("src/a.rs")));

    // A new push starts unviewed.
    set_pr(&harness.fake, "Fresh title", "head2");
    cx.simulate_keystrokes("shift-r");
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| pane.read(cx).is_viewed("src/a.rs")));
}

#[gpui::test]
fn since_last_review_shows_the_comparison(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_get(
        "/compare/base1...head1",
        json_response(
            &json!({"files": [
                {"filename": "src/b.rs", "status": "added", "additions": 1, "deletions": 0,
                 "changes": 1, "patch": "@@ -0,0 +1 @@\n+x"}
            ]})
            .to_string(),
        ),
    );
    let (_root, view, cx) = open_detail(&harness, cx);
    super::review_tests::show_files(&view, cx);
    let rows = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).file_tree().read(cx).rows().len())
    };
    assert_eq!(rows(cx), 2);
    click(cx, "since-last-review");
    let compared = harness
        .fake
        .get_calls()
        .into_iter()
        .any(|(url, _)| url.contains("/compare/base1...head1"));
    assert!(compared);
    let paths = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).shown_paths());
    assert_eq!(paths(cx), ["src/b.rs"]);
    click(cx, "since-last-review");
    assert_eq!(paths(cx), ["src/a.rs"]);
}

fn resume_checkpoint(harness: &Harness) -> Option<Value> {
    harness
        .core
        .settings()
        .get_setting(&super::resume::setting_key("octocat", NODE))
        .unwrap()
        .map(|row| serde_json::from_str(&row).unwrap())
}

fn resume_full_files(harness: &Harness) {
    harness.fake.on_get(
        "/pulls/7/files",
        json_response(
            r#"[
                {"filename":"src/a.rs","status":"modified","patch":"@@ -12 +12 @@\n-a\n+b"},
                {"filename":"src/b.rs","status":"modified","patch":"@@ -24 +24 @@\n-x\n+y"}
            ]"#,
        ),
    );
}

#[gpui::test]
fn resume_restores_the_last_file_only_after_a_files_visit(cx: &mut TestAppContext) {
    let harness = harness();
    resume_full_files(&harness);
    let (root, _, cx) = open_detail(&harness, cx);
    assert!(resume_checkpoint(&harness).is_none());
    assert!(cx.debug_bounds("resume-review").is_none());

    click(cx, "centre-files");
    assert_eq!(resume_checkpoint(&harness).unwrap()["path"], "src/a.rs");
    click(cx, "tree-file-1");
    assert_eq!(resume_checkpoint(&harness).unwrap()["path"], "src/b.rs");

    cx.simulate_keystrokes("escape");
    let view = navigate_detail(&root, cx);
    cx.run_until_parked();
    click(cx, "resume-review");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.centre(), super::view::CentreTab::Files);
        assert_eq!(view.diff_pane().read(cx).selected_path(), Some("src/b.rs"));
        assert_eq!(view.file_tree().read(cx).selected(), Some("src/b.rs"));
    });
    assert!(
        !harness
            .fake
            .get_calls()
            .iter()
            .any(|(url, _)| url.contains("/compare/"))
    );
}

#[gpui::test]
fn resume_compares_immutable_heads_without_replacing_review_state(cx: &mut TestAppContext) {
    let harness = harness();
    resume_full_files(&harness);
    let (root, _, cx) = open_detail(&harness, cx);
    click(cx, "centre-files");
    click(cx, "tree-file-1");
    cx.simulate_keystrokes("escape");

    set_pr(&harness.fake, "Fresh title", "head2");
    harness.fake.on_get(
        "/compare/head1...head2",
        json_response(
            r#"{"status":"ahead","files":[
                {"filename":"src/deleted.rs","status":"removed","patch":"@@ -71 +0,0 @@\n-a"},
                {"filename":"src/new.rs","previous_filename":"src/b.rs","status":"renamed","patch":"@@ -80 +80 @@\n-old\n+new"}
            ]}"#,
        ),
    );
    let view = navigate_detail(&root, cx);
    cx.run_until_parked();
    click(cx, "centre-files");
    // Normal Files can advance the stored checkpoint without changing the prior visit's base.
    assert_eq!(resume_checkpoint(&harness).unwrap()["head"], "head2");
    click(cx, "tree-file-1");
    click(cx, "code-1-new-24");
    cx.simulate_input("Keep this draft");
    cx.simulate_keystrokes("shift-enter");
    let full = cx.update(|_, cx| view.read(cx).diff_pane().clone());
    cx.update(|_, cx| {
        full.update(cx, |pane, cx| {
            pane.toggle_viewed("src/a.rs", cx);
            pane.toggle_file("src/b.rs", cx);
        })
    });
    assert_eq!(cx.update(|_, cx| view.read(cx).drafts(cx).len()), 1);

    click(cx, "resume-review");
    assert!(cx.debug_bounds("resume-comparison-status").is_some());
    let comparison = cx.update(|_, cx| view.read(cx).resume_diff_pane().unwrap().clone());
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).shown_paths(),
            ["src/deleted.rs", "src/new.rs"]
        );
        assert_eq!(comparison.read(cx).selected_path(), Some("src/new.rs"));
    });
    assert_eq!(resume_checkpoint(&harness).unwrap()["path"], "src/new.rs");
    assert!(
        harness
            .fake
            .get_calls()
            .iter()
            .any(|(url, _)| url.contains("/compare/head1...head2"))
    );

    click(cx, "code-1-new-80");
    cx.update(|_, cx| comparison.update(cx, |pane, cx| pane.toggle_viewed("src/new.rs", cx)));
    cx.update(|_, cx| {
        assert!(view.read(cx).composer().is_none());
        assert!(comparison.read(cx).selection().is_none());
        assert!(!comparison.read(cx).is_viewed("src/new.rs"));
    });

    click(cx, "resume-full-pr");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.resume_diff_pane().is_none());
        assert_eq!(view.shown_paths(), ["src/a.rs", "src/b.rs"]);
        assert_eq!(view.drafts(cx).len(), 1);
        assert!(full.read(cx).is_viewed("src/a.rs"));
        assert!(!full.read(cx).is_expanded("src/b.rs"));
    });
}

#[gpui::test]
fn resume_falls_back_when_checkpoint_history_and_last_file_are_unavailable(
    cx: &mut TestAppContext,
) {
    let harness = harness();
    resume_full_files(&harness);
    let (root, _, cx) = open_detail(&harness, cx);
    click(cx, "centre-files");
    click(cx, "tree-file-1");
    cx.simulate_keystrokes("escape");

    set_pr(&harness.fake, "Fresh title", "head2");
    harness.fake.on_get(
        "/compare/head1...head2",
        review_deck_core::github::fake::response(404, r#"{"message":"Not Found"}"#),
    );
    harness.fake.on_get(
        "/pulls/7/files",
        json_response(r#"[{"filename":"src/a.rs","status":"modified"}]"#),
    );
    let view = navigate_detail(&root, cx);
    cx.run_until_parked();
    click(cx, "resume-review");
    assert!(cx.debug_bounds("resume-comparison-status").is_some());
    assert!(cx.debug_bounds("resume-file-missing").is_some());
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.resume_diff_pane().is_none());
        assert_eq!(view.shown_paths(), ["src/a.rs"]);
        assert_eq!(view.diff_pane().read(cx).selected_path(), Some("src/a.rs"));
    });
}

#[gpui::test]
fn resume_does_not_publish_a_comparison_after_leaving_files(cx: &mut TestAppContext) {
    let harness = harness();
    let (root, _, cx) = open_detail(&harness, cx);
    click(cx, "centre-files");
    cx.simulate_keystrokes("escape");

    set_pr(&harness.fake, "Fresh title", "head2");
    harness.fake.on_get(
        "/compare/head1...head2",
        json_response(r#"{"status":"ahead","files":[{"filename":"stale.rs"}]}"#),
    );
    let view = navigate_detail(&root, cx);
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.resume_review(window, cx);
            view.focus_section(Section::Conversation, window, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(resume_checkpoint(&harness).unwrap()["head"], "head1");
    assert!(
        harness
            .fake
            .get_calls()
            .iter()
            .any(|(url, _)| url.contains("/compare/head1...head2"))
    );
    click(cx, "centre-files");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.resume_diff_pane().is_none());
        assert_eq!(view.shown_paths(), ["src/a.rs"]);
    });
}

#[gpui::test]
fn a_stale_list_copy_keeps_the_marks_of_the_fetched_head(cx: &mut TestAppContext) {
    let harness = harness();
    // The lists hold the PR at an older head than GitHub now has.
    let mut listed = pr_node("Listed title", "head0");
    listed["commits"] = json!({"totalCount": 1, "nodes": []});
    harness.fake.on_graphql(
        "search(",
        &json!({"data": {"search": {
            "issueCount": 1,
            "pageInfo": {"hasNextPage": false, "endCursor": ""},
            "nodes": [listed],
        }}})
        .to_string(),
    );
    let key = super::viewed::setting_key(NODE);
    let stored =
        json!({"head": "head1", "paths": ["src/a.rs"], "savedAt": chrono::Utc::now().timestamp()});
    harness
        .core
        .settings()
        .set_setting(&key, &stored.to_string())
        .unwrap();

    let (root, cx) = open(&harness, cx);
    let view = navigate_detail(&root, cx);
    assert_eq!(
        cx.update(|_, cx| view.read(cx).pull_request().unwrap().head_ref_oid.clone()),
        "head0"
    );
    cx.run_until_parked();

    let pane = cx.update(|_, cx| view.read(cx).diff_pane().clone());
    assert!(cx.update(|_, cx| pane.read(cx).is_viewed("src/a.rs")));
    let row = harness.core.settings().get_setting(&key).unwrap().unwrap();
    assert!(row.contains("head1") && row.contains("src/a.rs"), "{row}");
}

#[gpui::test]
fn the_file_tree_fits_its_names_and_drags_to_a_saved_width(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, point, px};
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);
    cx.simulate_keystrokes("2");
    cx.run_until_parked();
    let width = |cx: &mut VisualTestContext| {
        f32::from(cx.debug_bounds("files-tree-pane").unwrap().size.width)
    };
    // One short name: the narrowest width.
    assert_eq!(width(cx), 180.);

    let handle = cx.debug_bounds("files-tree-resize").unwrap().center();
    cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::none());
    // The first move starts the drag, the next ones move the edge.
    let to = point(handle.x + px(150.), handle.y);
    for x in [10., 150.] {
        let at = point(handle.x + px(x), handle.y);
        cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let dragged = width(cx);
    assert!((dragged - 330.).abs() <= 4., "{dragged}");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    let saved = harness
        .core
        .settings()
        .get_setting("detail_file_tree_width")
        .unwrap()
        .unwrap();
    assert_eq!(saved, format!("{}", dragged.round()));
    assert_eq!(
        super::layout::saved_tree_width(&harness.core),
        Some(dragged.round())
    );

    // A double-click on the edge goes back to fitting the names.
    let handle = cx.debug_bounds("files-tree-resize").unwrap().center();
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: handle,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: handle,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    cx.run_until_parked();
    assert_eq!(width(cx), 180.);
    assert!(cx.update(|_, cx| view.read(cx).tree_width.is_none()));
}

#[gpui::test]
fn keys_3_and_7_are_comments_and_activity(cx: &mut TestAppContext) {
    use super::threads::ConversationView;
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);
    let at = |view: &Entity<PrDetail>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let v = view.read(cx);
            (v.section(), v.conversation_view())
        })
    };

    cx.simulate_keystrokes("7");
    assert_eq!(
        at(&view, cx),
        (Section::Conversation, ConversationView::Activity)
    );
    cx.simulate_keystrokes("3");
    assert_eq!(
        at(&view, cx),
        (Section::Conversation, ConversationView::Comments)
    );
}

#[gpui::test]
fn mark_ready_from_the_palette_reports_failure_inline_once(cx: &mut TestAppContext) {
    let harness = harness();
    let mut node = pr_node("Draft", "head1");
    node["isDraft"] = json!(true);
    node["author"]["login"] = json!("octocat");
    set_pr_node(&harness.fake, node);
    harness.fake.on_graphql_response(
        "markPullRequestReadyForReview(",
        200,
        r#"{"errors":[{"message":"forbidden"}]}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);
    cx.simulate_keystrokes("cmd-k");
    cx.simulate_input("mark ready for review");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    assert_eq!(calls(&harness, "markPullRequestReadyForReview(").len(), 1);
    assert!(
        cx.update(|_, cx| view.read(cx).action_state().ready_error.clone())
            .is_some_and(|e| e.contains("forbidden"))
    );
    assert!(cx.debug_bounds("detail-ready-error").is_some());
    assert!(toasts(&root, cx).is_empty());
}

const ATTACHMENT: &str = "a1044263-6e9e-48c8-baa3-a8819847cd2c";

#[gpui::test]
fn a_pasted_picture_asks_for_its_signed_url_and_never_stacks_its_alt_text(cx: &mut TestAppContext) {
    let harness = harness();
    let mut node = pr_node("Pictures", "head1");
    node["body"] = json!(format!(
        "Adds a layout picker.\n\n- One\n- Two\n\n<img width=\"1240\" height=\"800\" alt=\"image\" src=\"https://github.com/user-attachments/assets/{ATTACHMENT}\" />\n"
    ));
    set_pr_node(&harness.fake, node);
    let signed =
        format!("https://private-user-images.githubusercontent.com/1/2-{ATTACHMENT}.png?jwt=t");
    harness.fake.on_graphql(
        "bodyHTML",
        &json!({"data": {"node": {
            "bodyHTML": format!("<p><img src=\"{}\" alt=\"image\"></p>", signed.replace('&', "&amp;")),
            "comments": {"nodes": []}, "reviews": {"nodes": []}, "reviewThreads": {"nodes": []},
        }}})
        .to_string(),
    );
    let (_root, _view, cx) = open_detail(&harness, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();

    let asked: Vec<_> = harness
        .fake
        .graphql_calls()
        .into_iter()
        .filter(|q| q.query.contains("bodyHTML"))
        .collect();
    assert_eq!(asked.len(), 1, "asked once for the signed URLs");
    assert!(crate::image_client::has_signed_attachment(ATTACHMENT));

    // The test app cannot load it: the alt text sits on one line.
    let placeholder = cx
        .debug_bounds("md-image-fallback")
        .or_else(|| cx.debug_bounds("md-image-loading"))
        .expect("the placeholder renders");
    assert!(
        placeholder.size.width >= gpui::px(60.) && placeholder.size.height < gpui::px(30.),
        "{:?}",
        placeholder.size
    );
}

#[gpui::test]
fn close_needs_a_second_click_then_closes_the_pr(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "closePullRequest(",
        r#"{"data":{"closePullRequest":{"pullRequest":{"id":"PR_1"}}}}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);

    click(cx, "detail-close");
    assert!(
        calls(&harness, "closePullRequest(").is_empty(),
        "the first click only arms"
    );
    assert!(cx.update(|_, cx| view.read(cx).actions.close_armed));

    // The refresh after closing fetches the PR as GitHub now has it.
    let mut node = pr_node("Feature", "head1");
    node["state"] = json!("CLOSED");
    set_pr_node(&harness.fake, node);
    click(cx, "detail-close");
    let sent = calls(&harness, "closePullRequest(");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["input"]["pullRequestId"], NODE);
    assert_eq!(
        cx.update(|_, cx| view.read(cx).pull_request().unwrap().state.clone()),
        "CLOSED"
    );
    // (Debug bounds outlive a frame, so check the state the button is gated on.)
    assert!(!cx.update(|_, cx| view.read(cx).actions.close_armed));
    assert!(toasts(&root, cx).is_empty());
}

#[gpui::test]
fn close_from_the_palette_toasts_the_outcome(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql_response(
        "closePullRequest(",
        200,
        r#"{"errors":[{"message":"forbidden"}]}"#,
    );
    let (root, view, cx) = open_detail(&harness, cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.close_pr_from_palette(cx)));
    cx.run_until_parked();
    assert_eq!(calls(&harness, "closePullRequest(").len(), 1);
    assert!(
        toasts(&root, cx)
            .iter()
            .any(|(t, kind)| t.contains("forbidden") && *kind == ToastKind::Error),
        "{:?}",
        toasts(&root, cx)
    );
}

#[gpui::test]
fn diff_focus_keeps_the_selected_file_and_restores_the_layout(cx: &mut TestAppContext) {
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);
    cx.simulate_keystrokes("2");
    cx.update(|_, cx| view.update(cx, |view, cx| view.set_tree_width(Some(240.), cx)));
    cx.run_until_parked();
    let pane = cx.update(|_, cx| view.read(cx).diff_pane().clone());
    cx.update(|_, cx| pane.update(cx, |pane, cx| pane.select_file("src/a.rs", cx)));
    cx.run_until_parked();

    let initial = cx.debug_bounds("diff-pane").unwrap().size.width;
    let tree = cx.debug_bounds("files-tree-pane").unwrap().size.width;
    let rail = cx.debug_bounds("detail-rail").unwrap().size.width;
    click(cx, "diff-focus-mode");
    assert!(cx.debug_bounds("diff-pane").unwrap().size.width > initial + tree);
    assert!(cx.update(|_, cx| pane.read(cx).selected_path() == Some("src/a.rs")));

    cx.simulate_keystrokes("shift-f");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("diff-pane").unwrap().size.width, initial);
    assert_eq!(cx.debug_bounds("files-tree-pane").unwrap().size.width, tree);
    assert_eq!(cx.debug_bounds("detail-rail").unwrap().size.width, rail);

    cx.simulate_keystrokes("shift-f h");
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("diff-pane").unwrap().size.width, initial);
}

#[gpui::test]
fn approving_shows_a_spinner_without_changing_the_button_bounds(cx: &mut TestAppContext) {
    let harness = harness();
    let (_root, view, cx) = open_detail(&harness, cx);
    let before = cx.debug_bounds("detail-approve").unwrap();
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.actions.approving = true;
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("detail-approve").unwrap(), before);
    assert!(
        before.contains(&cx.debug_bounds("activity-indicator").unwrap().center()),
        "the spinner replaces the approval button's glyph"
    );
}
