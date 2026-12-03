//! Every GraphQL request must match what the Go client sends.
//!
//! `core/tests/fixtures/go_graphql_requests.json` was recorded by running each Go
//! `internal/github` function against a capturing `http.RoundTripper` (every response was
//! `{"data":{"viewer":{"login":"me"}}}`). Each entry is the exact query document and
//! variables shurcooL/githubv4 built from the Go structs.

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::Value;

use super::fake::FakeTransport;
use super::{Client, DraftThread, GraphQlRequest, MergeMethod, PullRequestState};

#[derive(Deserialize)]
struct Recorded {
    name: String,
    query: String,
    variables: Value,
}

/// Braces and parentheses balance and never close before they open.
pub(crate) fn assert_balanced(doc: &str) {
    let mut stack = Vec::new();
    for c in doc.chars() {
        match c {
            '{' | '(' | '[' => stack.push(c),
            '}' | ')' | ']' => {
                let open = stack.pop();
                let want = match c {
                    '}' => '{',
                    ')' => '(',
                    _ => '[',
                };
                assert_eq!(open, Some(want), "unbalanced {c:?} in {doc}");
            }
            _ => {}
        }
    }
    assert!(stack.is_empty(), "unclosed {stack:?} in {doc}");
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// Run the Rust port of the Go call recorded under `name`, with the same arguments.
fn run(name: &str, c: &Client) {
    let since = NaiveDate::from_ymd_opt(2026, 11, 1);
    let since_date = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap_or_default();
    let ex = strings(&["x/y", "z/w"]);
    let repos = strings(&["a/b", "c/d"]);
    // The canned response only matters for paging; errors are not under test here.
    let _ = match name {
        "get_viewer" => c.get_viewer().map(drop),
        "repo_exists" => c.repo_exists("o", "r"),
        "search_org_members" => c.search_org_members("org", "ste").map(drop),
        "list_org_members" => c.list_org_members("org").map(drop),
        "get_viewer_teams" => c.get_viewer_teams("org").map(drop),
        "get_rate_limit" => c.get_rate_limit().map(drop),
        "fetch_repo_prs" => c
            .fetch_repo_prs(
                "o",
                "r",
                &[PullRequestState::Open, PullRequestState::Merged],
                "",
                2,
            )
            .map(drop),
        "get_pr_check_runs" => c.get_pr_check_runs("PR_1").map(drop),
        "get_single_pr" => c.get_single_pr("o", "r", 3).map(drop),
        "get_single_pr_by_node_id" => c.get_single_pr_by_node_id("PR_1").map(drop),
        "get_pr_comments" => c.get_pr_comments("PR_1").map(drop),
        "get_pr_commits" => c.get_pr_commits("PR_1").map(drop),
        "get_repo_labels" => c.get_repo_labels("o", "r").map(drop),

        "get_my_open_prs" => c.get_my_open_prs("", "me", true, &ex).map(drop),
        "get_my_recent_merged_prs" => c
            .get_my_recent_merged_prs("", "me", since_date, false, &ex)
            .map(drop),
        "get_review_requests_for_user" => c
            .get_review_requests_for_user("", "me", since, true, &[])
            .map(drop),
        "get_review_requests_for_user_no_since" => c
            .get_review_requests_for_user("", "me", None, false, &ex)
            .map(drop),
        "get_team_review_requests" => c
            .get_team_review_requests("org", "team", since, false, &ex)
            .map(drop),
        "get_reviewed_by_user" => c
            .get_reviewed_by_user("", "me", since, false, &[])
            .map(drop),
        "get_my_open_prs_page" => c
            .get_my_open_prs_page("", "me", 5, "cur", true, &ex)
            .map(drop),
        "get_my_recent_merged_prs_page" => c
            .get_my_recent_merged_prs_page("", "me", since_date, 0, "", false, &ex)
            .map(drop),
        "get_review_requests_page" => c
            .get_review_requests_page("", "me", since, 11, "", false, &[])
            .map(drop),
        "get_team_review_requests_page" => c
            .get_team_review_requests_page("org", "team", None, 3, "c", true, &[])
            .map(drop),
        "get_reviewed_by_user_page" => c
            .get_reviewed_by_user_page("", "me", since, 10, "", false, &ex)
            .map(drop),
        "get_my_recent_merged_prs_for_repo" => c
            .get_my_recent_merged_prs_for_repo("o", "r", "me", since_date, true)
            .map(drop),
        "get_review_requests_for_repo" => c
            .get_review_requests_for_repo("o", "r", "me", since, false)
            .map(drop),
        "get_reviewed_by_user_for_repo" => c
            .get_reviewed_by_user_for_repo("o", "r", "me", None, false)
            .map(drop),
        "get_my_recent_merged_prs_for_repo_page" => c
            .get_my_recent_merged_prs_for_repo_page("o", "r", "me", since_date, 4, "", false)
            .map(drop),
        "get_review_requests_for_repo_page" => c
            .get_review_requests_for_repo_page("o", "r", "me", None, 4, "", true)
            .map(drop),
        "get_reviewed_by_user_for_repo_page" => c
            .get_reviewed_by_user_for_repo_page("o", "r", "me", since, 4, "", false)
            .map(drop),
        "get_my_open_prs_multi_repo_page" => c
            .get_my_open_prs_multi_repo_page(&repos, "me", 10, "", true, &[])
            .map(drop),
        "get_my_open_prs_multi_repo_page_unscoped" => c
            .get_my_open_prs_multi_repo_page(&[], "me", 10, "", false, &[])
            .map(drop),
        "get_my_recent_merged_prs_multi_repo_page" => c
            .get_my_recent_merged_prs_multi_repo_page(&repos, "me", since_date, 10, "", false, &[])
            .map(drop),
        "get_review_requests_multi_repo_page" => c
            .get_review_requests_multi_repo_page(&repos, "me", since, 10, "", false, false, &[])
            .map(drop),
        "get_review_requests_multi_repo_page_direct" => c
            .get_review_requests_multi_repo_page(&repos, "me", None, 10, "", true, true, &[])
            .map(drop),
        "get_reviewed_by_user_multi_repo_page" => c
            .get_reviewed_by_user_multi_repo_page(&repos, "me", since, 10, "", false, &[])
            .map(drop),

        "merge_pr" => c.merge_pr("PR_1", MergeMethod::Squash),
        "enqueue_pr" => c.enqueue_pr("PR_1"),
        "resolve_thread" => c.resolve_thread("T_1"),
        "unresolve_thread" => c.unresolve_thread("T_1"),
        "approve_pr" => c.approve_pr("PR_1", ""),
        "approve_pr_body" => c.approve_pr("PR_1", "lgtm"),
        "request_changes_pr" => c.request_changes_pr("PR_1", "fix"),
        "submit_batch_review" => c.submit_batch_review(
            "PR_1",
            "",
            "REQUEST_CHANGES",
            &[
                DraftThread {
                    path: "a.go".into(),
                    line: 3,
                    body: "x".into(),
                    ..Default::default()
                },
                DraftThread {
                    path: "b.go".into(),
                    line: 9,
                    body: "y".into(),
                    ..Default::default()
                },
            ],
        ),
        "submit_batch_review_approve" => c.submit_batch_review("PR_1", "ok", "APPROVE", &[]),
        "submit_batch_review_comment" => c.submit_batch_review("PR_1", "b", "other", &[]),
        "add_labels" => c.add_labels("PR_1", &strings(&["L1", "L2"])),
        "add_labels_empty" => c.add_labels("PR_1", &[]),
        "remove_labels" => c.remove_labels("PR_1", &strings(&["L1"])),
        "request_reviews" => c.request_reviews("PR_1", &strings(&["U1"]), &[]),
        "request_reviews_teams" => c.request_reviews("PR_1", &[], &strings(&["T1", "T2"])),
        "add_pr_review_thread" => c.add_pr_review_thread("PR_1", "body", "a.go", 7).map(drop),
        "add_comment" => c.add_comment("PR_1", "hi").map(drop),
        "update_comment" => c.update_comment("IC_1", "hi"),
        "reply_to_thread" => c.reply_to_thread("T_1", "hi").map(drop),
        "mark_ready_for_review" => c.mark_ready_for_review("PR_1"),
        other => panic!("no Rust call for recorded Go request {other:?}"),
    };
}

#[test]
fn graphql_requests_match_go() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/go_graphql_requests.json"
    );
    let recorded: Vec<Recorded> =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();

    let mut by_name: BTreeMap<String, Vec<GraphQlRequest>> = BTreeMap::new();
    for r in recorded {
        by_name.entry(r.name).or_default().push(GraphQlRequest {
            query: r.query,
            variables: (!r.variables.is_null()).then_some(r.variables),
        });
    }
    assert!(by_name.len() >= 50, "fixture covers every function");

    for (name, want) in by_name {
        let fake = FakeTransport::new();
        fake.on_graphql("", r#"{"data":{"viewer":{"login":"me"}}}"#);
        run(&name, &Client::with_transport(Arc::new(fake.clone())));
        let got = fake.graphql_calls();
        assert_eq!(got, want, "{name}");
        for request in &got {
            assert_balanced(&request.query);
        }
    }
}

#[test]
fn mutation_documents_are_balanced() {
    for doc in super::mutations::DOCUMENTS {
        assert_balanced(doc);
    }
}
