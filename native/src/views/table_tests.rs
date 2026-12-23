//! The PR list screens driven through the window, with a core whose GitHub searches are
//! answered by query and cursor.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use review_deck_core::Result;
use review_deck_core::github::fake::json_response;
use review_deck_core::github::{GraphQlRequest, HttpResponse, Transport};
use review_deck_core::services::clipboard::{CopyGrouping, format_prs};
use review_deck_core::services::{Core, NewFlagRule, PrSizeThresholds, SizeOp};
use review_deck_core::storage::Db;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::app::{Root, Screen};
use crate::route::Route;
use crate::state::AppState;
use crate::views::table::{Column, PrTable};

const VIEWER: &str = r#"{"data":{"viewer":{"login":"octocat","name":"Mona","avatarUrl":""}}}"#;

/// One canned search page: answered when the search string contains `query` and the
/// cursor matches.
struct Page {
    query: &'static str,
    cursor: &'static str,
    body: String,
}

#[derive(Clone, Default)]
struct SearchTransport {
    pages: Arc<Mutex<Vec<Page>>>,
    searches: Arc<Mutex<Vec<(String, String)>>>,
    /// The `first` variable of every search, in order.
    sizes: Arc<Mutex<Vec<i64>>>,
    /// Node IDs passed to `mergePullRequest`.
    merges: Arc<Mutex<Vec<String>>>,
    /// When set, `mergePullRequest` fails with this message.
    merge_error: Arc<Mutex<Option<&'static str>>>,
    /// PR returned by a read that reconciles an ambiguous merge.
    reconciled_pr: Arc<Mutex<Option<Value>>>,
    /// Node IDs passed to `markPullRequestReadyForReview`.
    readied: Arc<Mutex<Vec<String>>>,
}

impl SearchTransport {
    fn page(
        &self,
        query: &'static str,
        cursor: &'static str,
        nodes: Vec<Value>,
        next: Option<&str>,
        total: usize,
    ) {
        let body = json!({"data": {"search": {
            "issueCount": total,
            "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next.unwrap_or("")},
            "nodes": nodes,
        }}})
        .to_string();
        self.pages.lock().unwrap().push(Page {
            query,
            cursor,
            body,
        });
    }

    /// Make the search for `query` at `cursor` fail.
    fn fail(&self, query: &'static str, cursor: &'static str) {
        self.pages.lock().unwrap().push(Page {
            query,
            cursor,
            body: r#"{"errors":[{"message":"search exploded"}]}"#.into(),
        });
    }

    /// Drop the canned failures.
    fn clear_failures(&self) {
        self.pages
            .lock()
            .unwrap()
            .retain(|p| !p.body.starts_with(r#"{"errors""#));
    }

    fn searches_at(&self, cursor: &str) -> usize {
        self.searches().iter().filter(|(_, c)| c == cursor).count()
    }

    fn searches(&self) -> Vec<(String, String)> {
        self.searches.lock().unwrap().clone()
    }
}

impl Transport for SearchTransport {
    fn graphql(&self, request: &GraphQlRequest) -> Result<HttpResponse> {
        if request.query.contains("{viewer{") {
            return Ok(json_response(VIEWER));
        }
        let vars = request.variables.clone().unwrap_or_default();
        if request.query.contains("mergePullRequest") {
            let id = vars["input"]["pullRequestId"].as_str().unwrap_or_default();
            self.merges.lock().unwrap().push(id.to_string());
            return Ok(json_response(&match *self.merge_error.lock().unwrap() {
                Some(message) => json!({"errors": [{"message": message}]}).to_string(),
                None => json!({"data": {"mergePullRequest": {"pullRequest": {"state": "MERGED", "merged": true}}}}).to_string(),
            }));
        }
        if request.query.contains("markPullRequestReadyForReview") {
            let id = vars["input"]["pullRequestId"].as_str().unwrap_or_default();
            self.readied.lock().unwrap().push(id.to_string());
            return Ok(json_response(
                &json!({"data": {"markPullRequestReadyForReview": {"pullRequest": {"id": id}}}})
                    .to_string(),
            ));
        }
        if request
            .query
            .contains("node(id: $id){... on PullRequest{id,number")
        {
            return Ok(json_response(
                &json!({"data": {"node": *self.reconciled_pr.lock().unwrap()}}).to_string(),
            ));
        }
        if !request.query.contains("search(") {
            return Ok(json_response(r#"{"data":{}}"#));
        }
        self.sizes
            .lock()
            .unwrap()
            .push(vars["first"].as_i64().unwrap_or_default());
        let query = vars["query"].as_str().unwrap_or_default().to_string();
        let cursor = vars["cursor"].as_str().unwrap_or_default().to_string();
        self.searches
            .lock()
            .unwrap()
            .push((query.clone(), cursor.clone()));
        let pages = self.pages.lock().unwrap();
        let body = pages
            .iter()
            .find(|p| query.contains(p.query) && p.cursor == cursor)
            .map(|p| p.body.clone())
            .unwrap_or_else(|| {
                json!({"data": {"search": {"issueCount": 0, "pageInfo": {"hasNextPage": false, "endCursor": ""}, "nodes": []}}})
                    .to_string()
            });
        Ok(json_response(&body))
    }

    fn get(&self, _: &str, _: Option<&str>) -> Result<HttpResponse> {
        Ok(json_response("{}"))
    }
}

/// A search node in `acme/<repo>`; `day` is its creation date, which orders the rows.
fn node(id: &str, number: i64, repo: &str, day: u32, extra: Value) -> Value {
    let mut node = json!({
        "id": id,
        "number": number,
        "title": format!("PR {id}"),
        "url": format!("https://github.com/acme/{repo}/pull/{number}"),
        "state": "OPEN",
        "baseRefName": "main",
        "headRefName": format!("feat-{id}"),
        "additions": number * 10,
        "deletions": 1,
        "author": {"login": "bob"},
        "repository": {"name": repo, "owner": {"login": "acme"}},
        "createdAt": format!("2026-11-{day:02}T00:00:00Z"),
        "updatedAt": "2026-11-20T00:00:00Z",
    });
    if let (Some(base), Value::Object(extra)) = (node.as_object_mut(), extra) {
        base.extend(extra);
    }
    node
}

struct Harness {
    _dir: TempDir,
    core: Arc<Core>,
    search: SearchTransport,
}

fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let search = SearchTransport::default();
    let transport = search.clone();
    let db = Db::open(dir.path().join("reviewdeck.db")).unwrap();
    let core = Core::open_with(db, move |_: &str| {
        Ok(Arc::new(transport.clone()) as Arc<dyn Transport>)
    })
    .unwrap();
    core.auth().login("tok").unwrap();
    Harness {
        _dir: dir,
        core: Arc::new(core),
        search,
    }
}

fn open<'a>(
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

fn state(root: &Entity<Root>, cx: &mut VisualTestContext) -> Entity<AppState> {
    cx.update(|_, cx| root.read(cx).state().clone())
}

fn navigate(root: &Entity<Root>, route: Route, cx: &mut VisualTestContext) {
    let state = state(root, cx);
    cx.update(|_, cx| state.update(cx, |state, cx| state.navigate(route, cx)));
    cx.run_until_parked();
}

fn table(root: &Entity<Root>, cx: &mut VisualTestContext) -> Entity<PrTable> {
    cx.update(|_, cx| match root.read(cx).screen() {
        Some(Screen::MyPrs(view)) => view.read(cx).table().clone(),
        Some(Screen::Reviews(view)) => view.read(cx).table().clone(),
        Some(Screen::Flagged(view)) => view.read(cx).table().clone(),
        _ => panic!("no list screen is open"),
    })
}

fn visible(root: &Entity<Root>, cx: &mut VisualTestContext) -> Vec<String> {
    let table = table(root, cx);
    cx.update(|_, cx| table.read(cx).visible_ids())
}

fn keys(cx: &mut VisualTestContext, keystrokes: &str) {
    cx.simulate_keystrokes(keystrokes);
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

/// My PRs: a plain PR, a draft and a stacked PR, in one repo.
fn my_prs(search: &SearchTransport) {
    search.page(
        "author:octocat is:open",
        "",
        vec![
            node("plain", 1, "api", 3, json!({})),
            node("draft", 2, "api", 2, json!({"isDraft": true})),
            node("stacked", 3, "api", 1, json!({"baseRefName": "feat-plain"})),
        ],
        None,
        3,
    );
}

#[gpui::test]
fn filter_toggles_change_visible_rows(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    let (root, cx) = open(&harness, cx);
    assert_eq!(visible(&root, cx), ["plain", "draft", "stacked"]);

    keys(cx, "t");
    assert_eq!(visible(&root, cx), ["plain", "stacked"]);
    keys(cx, "s");
    assert_eq!(visible(&root, cx), ["plain"]);
    click(cx, "toggle-drafts");
    assert_eq!(visible(&root, cx), ["plain", "draft"]);

    // Sidebar badge: the list's total.
    let state = state(&root, cx);
    cx.update(|_, cx| assert_eq!(state.read(cx).badges.my_prs, 3));

    // The search box filters; Enter returns to the list keys.
    keys(cx, "/");
    cx.simulate_input("draft");
    cx.run_until_parked();
    assert_eq!(visible(&root, cx), ["draft"]);
    keys(cx, "enter j");
    let table = table(&root, cx);
    cx.update(|_, cx| assert_eq!(table.read(cx).selected(), Some(0)));
}

#[gpui::test]
fn visual_range_and_picks_copy_grouped_by_repo(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    let (root, cx) = open(&harness, cx);
    let table = table(&root, cx);

    // j selects the first row; v anchors; j extends; Space on a third row picks it.
    keys(cx, "j v j");
    cx.update(|_, cx| assert_eq!(table.read(cx).selected_indices(), [0, 1]));
    assert!(cx.debug_bounds("selection-bar").is_some());
    keys(cx, "c");
    let rows: Vec<_> = cx.update(|_, cx| {
        table
            .read(cx)
            .computed()
            .rows
            .iter()
            .map(|r| r.pr.clone())
            .collect()
    });
    let data = cx.update(|_, cx| table.read(cx).computed().data.clone());
    let want = format_prs(
        &rows[..2],
        CopyGrouping::Repo,
        &PrSizeThresholds::default(),
        Some(&data),
    );
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some(want.as_str()));
    assert!(want.starts_with(":PR:\n\n*acme/api*\n[PR plain]"), "{want}");
    // Copying leaves visual mode.
    cx.update(|_, cx| assert!(table.read(cx).selected_indices().is_empty()));

    // Picks are independent of the cursor; Escape clears them.
    keys(cx, "space j space");
    cx.update(|_, cx| assert_eq!(table.read(cx).selected_indices(), [1, 2]));
    keys(cx, "escape");
    cx.update(|_, cx| assert!(table.read(cx).selected_indices().is_empty()));

    // o opens the cursor row on GitHub.
    keys(cx, "o");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/acme/api/pull/3")
    );

    // The Copy menu copies every filtered row, here grouped by size.
    click(cx, "copy-menu");
    click(cx, "copy-size");
    let copied = cx
        .update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
        .unwrap();
    assert!(
        copied.contains("*Small*") && copied.contains("[Stack 2/2]"),
        "{copied}"
    );
}

#[gpui::test]
fn n_and_shift_n_refetch_pages_from_the_server(cx: &mut TestAppContext) {
    let harness = harness();
    harness.search.page(
        "author:octocat is:open",
        "",
        vec![
            node("p1", 1, "api", 1, json!({})),
            node("p2", 2, "api", 2, json!({})),
        ],
        Some("c1"),
        30,
    );
    harness.search.page(
        "author:octocat is:open",
        "c1",
        vec![node("p3", 3, "api", 3, json!({}))],
        None,
        30,
    );
    let (root, cx) = open(&harness, cx);
    assert_eq!(visible(&root, cx), ["p2", "p1"]);
    let table = table(&root, cx);

    keys(cx, "n");
    assert_eq!(visible(&root, cx), ["p3"]);
    cx.update(|_, cx| {
        let page = table.read(cx).computed().page;
        assert_eq!(
            (page.current_page, page.total_count, page.has_next),
            (2, 30, false)
        );
    });
    // No page 3.
    keys(cx, "n");
    assert_eq!(visible(&root, cx), ["p3"]);

    // Going back refetches, as the web pages did, instead of using the page cache.
    keys(cx, "shift-n");
    assert_eq!(visible(&root, cx), ["p2", "p1"]);
    // No page 0.
    keys(cx, "shift-n");
    cx.update(|_, cx| assert_eq!(table.read(cx).computed().page.current_page, 1));
    let cursors: Vec<String> = harness
        .search
        .searches()
        .into_iter()
        .map(|(_, c)| c)
        .collect();
    assert_eq!(cursors, ["", "c1", ""]);
}

/// Reviews: two requests and a reviewed PR, one by the viewer (skipped).
fn reviews(search: &SearchTransport) {
    search.page(
        "review-requested:octocat",
        "",
        vec![
            node("r1", 1, "api", 1, json!({})),
            node("r2", 2, "api", 2, json!({})),
        ],
        None,
        2,
    );
    search.page(
        "reviewed-by:octocat",
        "",
        vec![
            node("seen", 3, "web", 1, json!({"reviews": {"nodes": [{"author": {"login": "octocat"}, "state": "APPROVED"}]}})),
            node("mine", 4, "web", 2, json!({"author": {"login": "octocat"}})),
        ],
        None,
        2,
    );
}

#[gpui::test]
fn x_hides_a_review_and_f_hides_approved(cx: &mut TestAppContext) {
    let harness = harness();
    reviews(&harness.search);
    let (root, cx) = open(&harness, cx);
    navigate(&root, Route::Reviews, cx);
    assert_eq!(visible(&root, cx), ["r1", "r2", "seen"]);
    let state = state(&root, cx);
    cx.update(|_, cx| assert_eq!(state.read(cx).badges.reviews, 3));

    keys(cx, "j x");
    assert_eq!(visible(&root, cx), ["r2", "seen"]);
    assert_eq!(harness.core.settings().hidden_prs(), ["r1"]);

    keys(cx, "f");
    assert_eq!(visible(&root, cx), ["r2"]);
    keys(cx, "f");
    assert_eq!(visible(&root, cx), ["r2", "seen"]);

    // "Just me" switches to the direct list, stored in settings.
    click(cx, "just-me");
    assert!(harness.core.settings().reviews_just_me());
    assert!(
        harness
            .search
            .searches()
            .iter()
            .any(|(q, _)| q.contains("user-review-requested:@me"))
    );
    assert!(visible(&root, cx).is_empty());
}

#[gpui::test]
fn headers_sort_and_flagged_rows_show_reasons(cx: &mut TestAppContext) {
    let harness = harness();
    reviews(&harness.search);
    harness
        .core
        .flags()
        .add_rule("", NewFlagRule::size(SizeOp::Gt, 15))
        .unwrap();
    let (root, cx) = open(&harness, cx);
    // Flagged shows what the review lists loaded.
    navigate(&root, Route::Reviews, cx);
    navigate(&root, Route::Flagged, cx);
    // Sizes: r1 11, r2 21, seen 31, mine 41. Unlike the Reviews list, Flagged keeps the
    // viewer's own reviewed PRs, as the web page did.
    assert_eq!(visible(&root, cx), ["r2", "seen", "mine"]);
    let table = table(&root, cx);
    cx.update(|_, cx| {
        let rows = &table.read(cx).computed().rows;
        assert!(rows.iter().all(|r| r.flagged));
        assert_eq!(rows[0].reasons, ["size > 15"]);
    });
    let state = state(&root, cx);
    cx.update(|_, cx| assert_eq!(state.read(cx).badges.flagged, 3));

    // Numbers sort descending first, then ascending, then not at all.
    click(cx, "sort-number");
    assert_eq!(visible(&root, cx), ["mine", "seen", "r2"]);
    cx.update(|_, cx| assert_eq!(table.read(cx).sorting(), Some((Column::Number, true))));
    click(cx, "sort-number");
    assert_eq!(visible(&root, cx), ["r2", "seen", "mine"]);
    click(cx, "sort-number");
    cx.update(|_, cx| assert_eq!(table.read(cx).sorting(), None));
    assert_eq!(visible(&root, cx), ["r2", "seen", "mine"]);
    // Text sorts ascending first.
    click(cx, "sort-title");
    assert_eq!(visible(&root, cx), ["mine", "r2", "seen"]);
    click(cx, "sort-title");
    assert_eq!(visible(&root, cx), ["seen", "r2", "mine"]);
}

#[gpui::test]
fn enter_and_clicks_open_the_detail_route(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    let (root, cx) = open(&harness, cx);
    keys(cx, "j j enter");
    let route = cx.update(|_, cx| root.read(cx).state().read(cx).route().clone());
    assert_eq!(
        route,
        Route::Detail {
            node_id: "draft".into()
        }
    );

    navigate(&root, Route::MyPrs, cx);
    // Remounting resets the cursor; G jumps to the last row, l opens it.
    keys(cx, "shift-g l");
    let route = cx.update(|_, cx| root.read(cx).state().read(cx).route().clone());
    assert_eq!(
        route,
        Route::Detail {
            node_id: "stacked".into()
        }
    );

    navigate(&root, Route::MyPrs, cx);
    click(cx, "row-0");
    let route = cx.update(|_, cx| root.read(cx).state().read(cx).route().clone());
    assert_eq!(
        route,
        Route::Detail {
            node_id: "plain".into()
        }
    );
    let state = state(&root, cx);
    cx.update(|_, cx| assert_eq!(state.read(cx).find_pr("plain").unwrap().number, 1));
}

#[gpui::test]
fn number_keys_switch_tabs_and_store_the_choice(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    harness.search.page(
        "is:merged",
        "",
        vec![node(
            "m1",
            9,
            "api",
            1,
            json!({"state": "MERGED", "mergedAt": "2026-11-25T00:00:00Z"}),
        )],
        None,
        1,
    );
    let (root, cx) = open(&harness, cx);
    keys(cx, "2");
    assert_eq!(visible(&root, cx), ["m1"]);
    assert_eq!(harness.core.settings().my_prs_active_tab(), "merged");
    keys(cx, "1");
    assert_eq!(visible(&root, cx), ["plain", "draft", "stacked"]);
    assert_eq!(harness.core.settings().my_prs_active_tab(), "open");
}

#[gpui::test]
fn filters_backfill_short_pages(cx: &mut TestAppContext) {
    let harness = harness();
    harness.core.settings().set_hide_draft_prs(true).unwrap();
    harness.core.settings().set_pr_page_size(5.).unwrap();
    harness.search.page(
        "author:octocat is:open",
        "",
        vec![
            node("d1", 1, "api", 1, json!({"isDraft": true})),
            node("a", 2, "api", 2, json!({})),
        ],
        Some("c1"),
        4,
    );
    harness.search.page(
        "author:octocat is:open",
        "c1",
        vec![
            node("b", 3, "api", 3, json!({})),
            node("d2", 4, "api", 4, json!({"isDraft": true})),
        ],
        None,
        4,
    );
    let (root, cx) = open(&harness, cx);
    // One visible row on a page of five, so the next page is appended.
    assert_eq!(visible(&root, cx), ["b", "a"]);
    let table = table(&root, cx);
    cx.update(|_, cx| assert_eq!(table.read(cx).computed().page.current_page, 1));
}

#[gpui::test]
fn copy_menu_button_toggles_and_outside_clicks_close(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    let (root, cx) = open(&harness, cx);
    let table = table(&root, cx);
    let open_now = |cx: &mut VisualTestContext| cx.update(|_, cx| table.read(cx).copy_menu_open());

    click(cx, "copy-menu");
    assert!(open_now(cx));
    // A second press on the button closes it rather than closing and reopening.
    click(cx, "copy-menu");
    assert!(!open_now(cx));

    click(cx, "copy-menu");
    click(cx, "page-indicator");
    assert!(!open_now(cx), "a press outside closes the menu");

    // An option still copies and closes the menu.
    click(cx, "copy-menu");
    click(cx, "copy-none");
    assert!(!open_now(cx));
    let copied = cx
        .update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
        .unwrap();
    assert!(copied.contains("[PR plain]"), "{copied}");
}

/// A page of a draft and an open PR, whose next page fails; drafts hidden at page size 5.
fn failing_second_page(harness: &Harness) {
    harness.core.settings().set_hide_draft_prs(true).unwrap();
    harness.core.settings().set_pr_page_size(5.).unwrap();
    harness.search.fail("author:octocat is:open", "c1");
    harness.search.page(
        "author:octocat is:open",
        "",
        vec![
            node("d1", 1, "api", 1, json!({"isDraft": true})),
            node("a", 2, "api", 2, json!({})),
        ],
        Some("c1"),
        3,
    );
    harness.search.page(
        "author:octocat is:open",
        "c1",
        vec![node("b", 3, "api", 3, json!({}))],
        None,
        3,
    );
}

#[gpui::test]
fn list_errors_show_a_banner_and_pause_auto_fill(cx: &mut TestAppContext) {
    let harness = harness();
    failing_second_page(&harness);
    let (root, cx) = open(&harness, cx);
    assert_eq!(visible(&root, cx), ["a"]);
    let state = state(&root, cx);
    let error = cx.update(|_, cx| state.read(cx).prs.error.clone());
    assert!(error.is_some_and(|e| e.contains("search exploded")));
    assert!(cx.debug_bounds("auth-error").is_some(), "error banner");
    assert_eq!(harness.search.searches_at("c1"), 1);

    // Re-filtering does not retry the failed auto-fill while the error stands.
    keys(cx, "s s");
    assert_eq!(harness.search.searches_at("c1"), 1);

    // A page-size change clears the error, so auto-fill runs again.
    harness.search.clear_failures();
    click(cx, "page-size-10");
    assert_eq!(visible(&root, cx), ["b", "a"]);
    cx.update(|_, cx| assert!(state.read(cx).prs.error.is_none()));
    assert_eq!(harness.search.searches_at("c1"), 2);
}

#[gpui::test]
fn page_changes_clear_the_error(cx: &mut TestAppContext) {
    let harness = harness();
    failing_second_page(&harness);
    let (root, cx) = open(&harness, cx);
    let state = state(&root, cx);
    cx.update(|_, cx| assert!(state.read(cx).prs.error.is_some()));

    harness.search.clear_failures();
    keys(cx, "n");
    cx.update(|_, cx| assert!(state.read(cx).prs.error.is_none()));
    assert_eq!(visible(&root, cx), ["b"]);
}

#[gpui::test]
fn page_size_buttons_reload_from_page_one(cx: &mut TestAppContext) {
    let harness = harness();
    harness.search.page(
        "author:octocat is:open",
        "",
        vec![node("p1", 1, "api", 1, json!({}))],
        Some("c1"),
        2,
    );
    harness.search.page(
        "author:octocat is:open",
        "c1",
        vec![node("p2", 2, "api", 2, json!({}))],
        None,
        2,
    );
    let (root, cx) = open(&harness, cx);
    keys(cx, "n");
    assert_eq!(visible(&root, cx), ["p2"]);
    let table = table(&root, cx);

    click(cx, "page-size-50");
    assert_eq!(visible(&root, cx), ["p1"]);
    cx.update(|_, cx| {
        let page = table.read(cx).computed().page;
        assert_eq!((page.current_page, page.page_size), (1, 50));
    });
    assert_eq!(harness.search.searches().last().unwrap().1, "");
    // Searches ask for at most 10 per page.
    assert_eq!(*harness.search.sizes.lock().unwrap().last().unwrap(), 10);
}

/// One mergeable, approved PR.
fn mergeable(search: &SearchTransport) {
    search.page(
        "author:octocat is:open",
        "",
        vec![node(
            "ok",
            1,
            "api",
            1,
            json!({"mergeable": "MERGEABLE", "reviewDecision": "APPROVED"}),
        )],
        None,
        1,
    );
}

#[gpui::test]
fn merge_button_merges_and_refreshes(cx: &mut TestAppContext) {
    let harness = harness();
    mergeable(&harness.search);
    let (root, cx) = open(&harness, cx);
    let before = harness.search.searches_at("");

    click(cx, "merge-0");
    assert_eq!(*harness.search.merges.lock().unwrap(), ["ok"]);
    assert_eq!(
        harness.search.searches_at(""),
        before + 1,
        "the list reloads"
    );
    let state = state(&root, cx);
    cx.update(|_, cx| assert!(state.read(cx).prs.error.is_none()));
    // The route did not change: the click did not open the row.
    assert_eq!(
        cx.update(|_, cx| state.read(cx).route().clone()),
        Route::MyPrs
    );
}

#[gpui::test]
fn merge_failures_show_the_error(cx: &mut TestAppContext) {
    let harness = harness();
    mergeable(&harness.search);
    *harness.search.merge_error.lock().unwrap() = Some("Pull request is not mergeable");
    let (root, cx) = open(&harness, cx);
    let before = harness.search.searches_at("");

    click(cx, "merge-0");
    let state = state(&root, cx);
    let error = cx.update(|_, cx| state.read(cx).prs.error.clone());
    assert!(
        error
            .as_deref()
            .is_some_and(|e| e.contains("not mergeable")),
        "{error:?}"
    );
    assert!(cx.debug_bounds("auth-error").is_some());
    assert_eq!(harness.search.searches_at(""), before, "no reload");
    // The button is usable again.
    *harness.search.merge_error.lock().unwrap() = None;
    click(cx, "merge-0");
    assert_eq!(harness.search.merges.lock().unwrap().len(), 2);
}

#[gpui::test]
fn merge_row_reconciles_an_ambiguous_success_without_resubmitting(cx: &mut TestAppContext) {
    let harness = harness();
    mergeable(&harness.search);
    *harness.search.merge_error.lock().unwrap() =
        Some("Something went wrong while executing your query");
    *harness.search.reconciled_pr.lock().unwrap() =
        Some(node("ok", 1, "api", 1, json!({"state": "MERGED"})));
    let (root, cx) = open(&harness, cx);
    let before = harness.search.searches_at("");

    click(cx, "merge-0");

    let state = state(&root, cx);
    cx.update(|_, cx| assert!(state.read(cx).prs.error.is_none()));
    assert_eq!(*harness.search.merges.lock().unwrap(), ["ok"]);
    assert_eq!(harness.search.searches_at(""), before + 1);
}

#[gpui::test]
fn just_me_toggle_switches_lists(cx: &mut TestAppContext) {
    let harness = harness();
    reviews(&harness.search);
    harness.search.page(
        "user-review-requested:@me",
        "",
        vec![node(
            "direct",
            7,
            "api",
            1,
            json!({"reviewRequests": {"nodes": [{"requestedReviewer": {"login": "octocat"}}]}}),
        )],
        None,
        1,
    );
    let (root, cx) = open(&harness, cx);
    navigate(&root, Route::Reviews, cx);
    assert_eq!(visible(&root, cx), ["r1", "r2", "seen"]);

    click(cx, "just-me");
    assert!(harness.core.settings().reviews_just_me());
    assert_eq!(visible(&root, cx), ["direct"]);
    let direct = |h: &Harness| {
        h.search
            .searches()
            .iter()
            .filter(|(q, _)| q.contains("user-review-requested:@me"))
            .count()
    };
    assert_eq!(direct(&harness), 1);

    // Back off: the merged lists are still fresh, so nothing is refetched.
    let before = harness.search.searches().len();
    click(cx, "just-me");
    assert!(!harness.core.settings().reviews_just_me());
    assert_eq!(visible(&root, cx), ["r1", "r2", "seen"]);
    assert_eq!(harness.search.searches().len(), before);
    let state = state(&root, cx);
    cx.update(|_, cx| assert_eq!(state.read(cx).badges.reviews, 3));
}

#[gpui::test]
fn escape_leaves_the_search_box(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    let (root, cx) = open(&harness, cx);
    let table = table(&root, cx);

    keys(cx, "/");
    cx.simulate_input("pla");
    cx.run_until_parked();
    assert_eq!(visible(&root, cx), ["plain"]);
    // While typing, list keys are text.
    keys(cx, "j");
    cx.update(|_, cx| {
        assert_eq!(table.read(cx).selected(), None);
        assert_eq!(table.read(cx).search_input().read(cx).value(), "plaj");
    });
    keys(cx, "backspace");

    keys(cx, "escape");
    let search_focused = cx.update(|window, cx| {
        let input = table.read(cx).search_input().clone();
        input.read(cx).focus_handle(cx).is_focused(window)
    });
    assert!(!search_focused);
    // The filter stays; list keys work again.
    keys(cx, "j");
    cx.update(|_, cx| assert_eq!(table.read(cx).selected(), Some(0)));
    assert_eq!(visible(&root, cx), ["plain"]);
}

/// Focus set before macOS makes the window key can be lost; activation gives the list
/// focus again so the first `j` reaches it without a click.
#[gpui::test]
fn activating_the_window_focuses_the_list(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    let (root, cx) = open(&harness, cx);
    let table = table(&root, cx);
    cx.deactivate_window();
    cx.update(|window, _| window.blur());
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    // (The test window takes no keystrokes after a deactivation, so check the focus.)
    assert!(cx.update(|window, cx| table.read(cx).focus_handle(cx).is_focused(window)));
}

#[gpui::test]
fn rows_with_a_cached_ai_review_show_the_sparkles(cx: &mut TestAppContext) {
    let harness = harness();
    my_prs(&harness.search);
    reviews(&harness.search);
    let db = harness.core.db();
    db.save_ai_review("plain", "acme", "api", 1, "review", 0., 1)
        .unwrap();
    let (root, cx) = open(&harness, cx);
    let table = table(&root, cx);
    let reviewed = |table: &Entity<PrTable>, cx: &mut VisualTestContext, id: &str| {
        cx.update(|_, cx| table.read(cx).ai_reviewed_at(id).is_some())
    };
    assert_eq!(visible(&root, cx), ["plain", "draft", "stacked"]);
    assert!(reviewed(&table, cx, "plain"));
    assert!(!reviewed(&table, cx, "draft"));
    assert!(cx.debug_bounds("ai-reviewed-0").is_some(), "plain is row 0");

    // A PR page generating or deleting a review refreshes the lists.
    let state = state(&root, cx);
    db.delete_ai_review("plain").unwrap();
    db.save_ai_review("draft", "acme", "api", 2, "review", 0., 1)
        .unwrap();
    cx.update(|_, cx| state.update(cx, |state, cx| state.ai_reviews_changed(cx)));
    cx.run_until_parked();
    assert!(!reviewed(&table, cx, "plain"));
    assert!(reviewed(&table, cx, "draft"));

    // The other lists read it too.
    db.save_ai_review("r2", "acme", "api", 2, "review", 0., 1)
        .unwrap();
    navigate(&root, Route::Reviews, cx);
    let table = self::table(&root, cx);
    assert!(reviewed(&table, cx, "r2"));
    assert!(!reviewed(&table, cx, "r1"));
}

#[gpui::test]
fn cmd_k_marks_the_selected_drafts_ready_for_review(cx: &mut TestAppContext) {
    let harness = harness();
    let mine = |extra: Value| {
        let mut extra = extra;
        extra["author"] = json!({"login": "octocat"});
        extra
    };
    harness.search.page(
        "author:octocat is:open",
        "",
        vec![
            node("d1", 1, "api", 4, mine(json!({"isDraft": true}))),
            node("plain", 2, "api", 3, mine(json!({}))),
            node("d2", 3, "api", 2, mine(json!({"isDraft": true}))),
            node("theirs", 4, "api", 1, json!({"isDraft": true})),
        ],
        None,
        4,
    );
    let (root, cx) = open(&harness, cx);
    assert_eq!(visible(&root, cx), ["d1", "plain", "d2", "theirs"]);
    let before = harness.search.searches_at("");

    // Every row selected: only the viewer's two open drafts are offered.
    keys(cx, "j v shift-g");
    keys(cx, "cmd-k");
    cx.simulate_input("mark 2 drafts");
    cx.run_until_parked();
    keys(cx, "enter");
    assert_eq!(*harness.search.readied.lock().unwrap(), ["d1", "d2"]);
    let state = state(&root, cx);
    let toasts: Vec<_> = cx.update(|_, cx| {
        state
            .read(cx)
            .toasts
            .items()
            .iter()
            .map(|t| t.message.to_string())
            .collect()
    });
    assert_eq!(toasts, ["Marked 2 PRs ready for review"]);
    assert!(harness.search.searches_at("") > before, "the list reloads");
    let table = table(&root, cx);
    cx.update(|_, cx| assert!(table.read(cx).selected_indices().is_empty()));
}

#[gpui::test]
fn cmd_k_merges_the_selected_mergeable_prs(cx: &mut TestAppContext) {
    let harness = harness();
    let ok = json!({"mergeable": "MERGEABLE", "reviewDecision": "APPROVED"});
    harness.search.page(
        "author:octocat is:open",
        "",
        vec![
            node("a", 1, "api", 4, ok.clone()),
            node("blocked", 2, "api", 3, json!({"mergeable": "CONFLICTING"})),
            node("b", 3, "api", 2, ok.clone()),
            node(
                "draft",
                4,
                "api",
                1,
                json!({"isDraft": true, "mergeable": "MERGEABLE"}),
            ),
        ],
        None,
        4,
    );
    let (root, cx) = open(&harness, cx);
    assert_eq!(visible(&root, cx), ["a", "blocked", "b", "draft"]);

    // Only the two rows the merge button would merge are offered, and merged in turn.
    keys(cx, "j v shift-g");
    keys(cx, "cmd-k");
    cx.simulate_input("squash and merge 2");
    cx.run_until_parked();
    keys(cx, "enter");
    assert_eq!(*harness.search.merges.lock().unwrap(), ["a", "b"]);
    let state = state(&root, cx);
    let toasts = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.update(|_, cx| {
            state
                .read(cx)
                .toasts
                .items()
                .iter()
                .map(|t| t.message.to_string())
                .collect()
        })
    };
    assert_eq!(toasts(cx), ["Merged 2 PRs"]);

    // A failure is reported, with the PR it was for.
    *harness.search.merge_error.lock().unwrap() = Some("Base branch was modified");
    keys(cx, "g g");
    keys(cx, "cmd-k");
    cx.simulate_input("squash and merge 1");
    cx.run_until_parked();
    keys(cx, "enter");
    assert_eq!(
        toasts(cx).last().map(String::as_str),
        Some("Could not merge: #1: merge pull request: Base branch was modified")
    );

    // GitHub can apply a merge even when the mutation's response fails.
    *harness.search.merge_error.lock().unwrap() =
        Some("Something went wrong while executing your query");
    *harness.search.reconciled_pr.lock().unwrap() =
        Some(node("a", 1, "api", 4, json!({"state": "MERGED"})));
    keys(cx, "g g");
    keys(cx, "cmd-k");
    cx.simulate_input("squash and merge 1");
    cx.run_until_parked();
    keys(cx, "enter");
    assert_eq!(*harness.search.merges.lock().unwrap(), ["a", "b", "a", "a"]);
    assert_eq!(toasts(cx).last().map(String::as_str), Some("Merged 1 PR"));
}
