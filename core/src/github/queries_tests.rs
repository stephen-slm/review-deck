use std::sync::Arc;
use std::time::Duration;

use chrono::TimeZone;

use super::*;
use crate::github::fake::{FakeTransport, json_response};
use crate::github::models::Review;

const EXECUTION_ERROR: &str = "Something went wrong while executing your query on 2026-11-10T15:37:15Z. Please include `EA6A:29D133:15246AB:202630A:6AF33A26` when reporting this issue.";

fn client(fake: &FakeTransport) -> Client {
    let mut client = Client::with_transport(Arc::new(fake.clone()));
    client.set_retry_delay(Duration::ZERO);
    client
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn utc(s: &str) -> GoTime {
    GoTime(DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc))
}

#[test]
fn search_retry_matches_go() {
    // Port of TestReviewRequestSearchRetry. Go's "cancels during backoff" case has no
    // equivalent: the blocking client takes no context.
    type Fetch = fn(&Client) -> Result<PrPage>;
    let searches: [(&str, Fetch); 2] = [
        ("page", |c| {
            c.get_review_requests_multi_repo_page(
                &[],
                "reviewer",
                None,
                10,
                "previous-page",
                false,
                false,
                &[],
            )
        }),
        ("poller", |c| {
            c.get_review_requests_for_user("", "reviewer", None, false, &[])
                .map(|prs| PrPage {
                    pull_requests: prs,
                    ..Default::default()
                })
        }),
    ];
    // (name, message, persistent, want_calls)
    let cases = [
        ("recovers from execution error", EXECUTION_ERROR, false, 2),
        ("does not retry validation error", "invalid query", true, 1),
        ("stops after one retry", EXECUTION_ERROR, true, 2),
    ];
    let ok = r#"{"data":{"search":{"issueCount":1,"pageInfo":{"hasNextPage":false,"endCursor":"last-page"},"nodes":[{"id":"PR_ok","number":42,"title":"ready"}]}}}"#;

    for (search, fetch) in searches {
        for (name, message, persistent, want_calls) in cases {
            let label = format!("{search}/{name}");
            // GraphQL can return partial data together with an error.
            let failure = json!({
                "data": {"search": {"nodes": [{"id": "PR_partial", "author": {"login": "stale-author"}}]}},
                "errors": [{"message": message}],
            })
            .to_string();
            let fake = FakeTransport::new();
            if persistent {
                fake.on_graphql("search(", &failure);
            } else {
                fake.on_graphql("search(", ok);
                fake.queue_graphql("search(", &failure);
            }

            let result = fetch(&client(&fake));
            let calls = fake.graphql_calls();
            assert_eq!(calls.len(), want_calls, "{label}: request count");
            for call in &calls[1..] {
                assert_eq!(
                    call, &calls[0],
                    "{label}: retry changed query or pagination"
                );
            }

            if persistent {
                let err = result.expect_err(&label);
                assert!(
                    err.to_string().contains(message),
                    "{label}: error {err} should contain the GitHub error"
                );
                assert!(matches!(err.github(), Some(GithubError::GraphQl(_))));
            } else {
                let page = result.unwrap_or_else(|e| panic!("{label}: {e}"));
                assert_eq!(page.pull_requests.len(), 1, "{label}");
                assert_eq!(page.pull_requests[0].node_id, "PR_ok", "{label}");
                assert_eq!(
                    page.pull_requests[0].author, "",
                    "{label}: leaked partial data"
                );
                if search == "page" {
                    assert_eq!(
                        page.page_info,
                        PageInfo {
                            has_next_page: false,
                            end_cursor: "last-page".into(),
                            total_count: 1
                        },
                        "{label}"
                    );
                }
            }
        }
    }
}

#[test]
fn search_retry_waits_three_seconds_by_default() {
    let fake = FakeTransport::new();
    let client = Client::with_transport(Arc::new(fake));
    assert_eq!(client.retry_delay(), Duration::from_secs(3));
}

#[test]
fn search_retry_logs_like_go() {
    let fake = FakeTransport::new();
    fake.on_graphql("search(", r#"{"data":{"search":{}}}"#);
    fake.queue_graphql(
        "search(",
        &json!({"errors": [{"message": EXECUTION_ERROR}]}).to_string(),
    );
    let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    let mut client = client(&fake);
    client.set_log_func(Arc::new(move |tag, detail| {
        sink.lock().unwrap().push(format!("{tag}: {detail}"))
    }));
    client
        .get_my_open_prs_page("", "me", 5, "abcdefghijklmnop", false, &[])
        .unwrap();
    let lines = lines.lock().unwrap();
    assert_eq!(
        lines[0],
        r#"gql:searchPage: query="is:pr author:me is:open sort:updated-desc" pageSize=5 cursor=abcdefghijkl..."#
    );
    assert_eq!(
        lines[1],
        format!("gql:searchPage: transient error, retrying in 0s: {EXECUTION_ERROR}")
    );
    assert!(lines[2].starts_with("gql:searchPage: OK 0 PRs (total=0 hasNext=false) in "));
}

#[test]
fn get_review_requests_multi_repo_page_matches_go() {
    // Port of TestGetReviewRequestsMultiRepoPage.
    let cases = [
        (
            "includes team requests",
            false,
            format!(
                "is:pr review-requested:reviewer is:open sort:updated-desc repo:owner/repo updated:>=2026-11-01{BOT_EXCLUSIONS}"
            ),
        ),
        (
            "direct requests only",
            true,
            format!(
                "is:pr user-review-requested:@me is:open sort:updated-desc repo:owner/repo updated:>=2026-11-01{BOT_EXCLUSIONS}"
            ),
        ),
    ];
    for (name, direct_only, want_query) in cases {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "search(",
            r#"{"data":{"search":{"issueCount":1,"pageInfo":{"hasNextPage":true,"endCursor":"end-page"},"nodes":[{"id":"PR_direct"}]}}}"#,
        );
        let page = client(&fake)
            .get_review_requests_multi_repo_page(
                &["owner/repo".to_string()],
                "reviewer",
                NaiveDate::from_ymd_opt(2026, 11, 1),
                5,
                "next-page",
                true,
                direct_only,
                &[],
            )
            .unwrap();
        let variables = fake.graphql_calls()[0].variables.clone().unwrap();
        assert_eq!(variables["query"], want_query, "{name}");
        assert_eq!(variables["first"], 5, "{name}");
        assert_eq!(variables["cursor"], "next-page", "{name}");
        assert_eq!(page.pull_requests.len(), 1, "{name}");
        assert_eq!(page.pull_requests[0].node_id, "PR_direct", "{name}");
        assert_eq!(
            page.page_info,
            PageInfo {
                has_next_page: true,
                end_cursor: "end-page".into(),
                total_count: 1
            },
            "{name}"
        );
    }
}

#[test]
fn search_page_size_is_clamped_to_ten() {
    for (requested, sent) in [(0, 10), (-1, 10), (11, 10), (1, 1), (10, 10)] {
        let fake = FakeTransport::new();
        fake.on_graphql("search(", r#"{"data":{}}"#);
        client(&fake)
            .get_my_open_prs_page("", "me", requested, "", false, &[])
            .unwrap();
        let variables = fake.graphql_calls()[0].variables.clone().unwrap();
        assert_eq!(variables["first"], sent, "pageSize {requested}");
        assert_eq!(variables["cursor"], Value::Null);
    }
}

#[test]
fn search_all_follows_cursors() {
    let fake = FakeTransport::new();
    fake.queue_graphql(
        "search(",
        r#"{"data":{"search":{"pageInfo":{"hasNextPage":true,"endCursor":"c1"},"nodes":[{"id":"PR_1"}]}}}"#,
    );
    fake.queue_graphql(
        "search(",
        r#"{"data":{"search":{"pageInfo":{"hasNextPage":false,"endCursor":"c2"},"nodes":[{"id":"PR_2"},{}]}}}"#,
    );
    let prs = client(&fake)
        .get_reviewed_by_user("", "me", None, false, &[])
        .unwrap();
    let ids: Vec<&str> = prs.iter().map(|p| p.node_id.as_str()).collect();
    // Go converts non-PR search nodes into empty pull requests too.
    assert_eq!(ids, ["PR_1", "PR_2", ""]);
    let calls = fake.graphql_calls();
    assert_eq!(calls[0].variables.as_ref().unwrap()["cursor"], Value::Null);
    assert_eq!(calls[1].variables.as_ref().unwrap()["cursor"], "c1");
    assert_eq!(calls[1].variables.as_ref().unwrap()["first"], 10);
}

#[test]
fn build_query_filters_bots_and_excluded_repos() {
    let base = "is:pr author:me is:open";
    assert_eq!(build_query(base, false, &[]), base);
    assert_eq!(
        build_query(base, true, &[]),
        "is:pr author:me is:open -author:app/dependabot -author:dependabot[bot] -author:app/renovate -author:renovate[bot] -author:app/github-actions -author:github-actions[bot] -author:app/snyk-bot -author:snyk-bot"
    );
    assert_eq!(
        build_query(base, true, &["acme/legacy".into(), "acme/infra".into()]),
        format!("{base}{BOT_EXCLUSIONS} -repo:acme/legacy -repo:acme/infra")
    );
    assert_eq!(
        build_query(base, false, &["acme/legacy".into()]),
        format!("{base} -repo:acme/legacy")
    );
    assert_eq!(build_repo_scope(&[]), "");
    assert_eq!(
        build_repo_scope(&["a/b".into(), "c/d".into()]),
        " repo:a/b repo:c/d"
    );
}

#[test]
fn parse_repo_from_url_matches_go() {
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        parse_repo_from_url("https://github.com/acme/payments/pull/12"),
        s("acme", "payments")
    );
    assert_eq!(parse_repo_from_url("https://github.com/acme"), s("", ""));
    assert_eq!(parse_repo_from_url("acme/x"), s("acme", "x"));
}

#[test]
fn convert_pr_fields_maps_review_decision_checks_and_size() {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "node(id: $id)",
        &fixture("single_pr_by_node_id_response.json"),
    );
    let pr = client(&fake)
        .get_single_pr_by_node_id("PR_kwDOAbc123")
        .unwrap();

    let expected = PullRequest {
        node_id: "PR_kwDOAbc123".into(),
        number: 4821,
        url: "https://github.com/acme/payments/pull/4821".into(),
        repo_owner: "acme".into(),
        repo_name: "payments".into(),
        title: "Add retry to the payments poller".into(),
        body: "Retries transient failures.\n\n- [x] tests".into(),
        head_ref: "feat/poller-retry".into(),
        head_ref_oid: "9f1c2e3d4b5a69788796a5b4c3d2e1f0a9b8c7d6".into(),
        base_ref: "main".into(),
        state: "OPEN".into(),
        is_draft: false,
        is_in_merge_queue: true,
        mergeable: "MERGEABLE".into(),
        review_decision: "CHANGES_REQUESTED".into(),
        author: "octocat".into(),
        author_avatar: "https://avatars.githubusercontent.com/u/583231?s=64&v=4".into(),
        additions: 342,
        deletions: 57,
        changed_files: 12,
        commit_count: 7,
        assignees: vec![User {
            login: "hubot".into(),
            avatar_url: "https://avatars.githubusercontent.com/u/480938?s=32&v=4".into(),
            ..Default::default()
        }],
        review_requests: vec![
            ReviewRequest {
                reviewer: "monalisa".into(),
                reviewer_type: "user".into(),
            },
            ReviewRequest {
                reviewer: "payments-core".into(),
                reviewer_type: "team".into(),
            },
        ],
        reviews: vec![
            Review {
                id: "PRR_kwDOAbc9".into(),
                author: "monalisa".into(),
                author_avatar: "https://avatars.githubusercontent.com/u/2?s=32&v=4".into(),
                state: "CHANGES_REQUESTED".into(),
                body: "Please add a backoff cap.".into(),
                submitted_at: utc("2026-12-01T11:20:00Z"),
                commit_oid: "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d".into(),
            },
            Review {
                id: "PRR_kwDOAbc10".into(),
                state: "COMMENTED".into(),
                submitted_at: utc("2026-12-01T12:00:00.5Z"),
                ..Default::default()
            },
        ],
        labels: vec![
            Label {
                id: "LA_kwDOAbc1".into(),
                name: "bug".into(),
                color: "d73a4a".into(),
            },
            Label {
                id: "LA_kwDOAbc2".into(),
                name: "size/L".into(),
                color: "ededed".into(),
            },
        ],
        checks_status: "FAILURE".into(),
        created_at: utc("2026-11-28T09:15:42Z"),
        updated_at: utc("2026-12-02T17:03:11Z"),
        merged_at: None,
        closed_at: None,
        merged_by: String::new(),
    };
    assert_eq!(pr, expected);
}

#[test]
fn convert_pr_fields_handles_nulls_and_merged_prs() {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "pullRequest(number: $number)",
        r#"{"data":{"repository":{"pullRequest":{"id":"PR_9","state":"MERGED","reviewDecision":null,
        "mergedAt":"2026-12-01T08:00:00Z","closedAt":"2026-12-01T08:00:00Z","mergedBy":{"login":"ship-it"},
        "author":null,"commits":{"totalCount":1,"nodes":[{"commit":{"statusCheckRollup":null}}]},
        "assignees":{"nodes":null},"labels":null}}}}"#,
    );
    let pr = client(&fake).get_single_pr("acme", "payments", 9).unwrap();
    assert_eq!(pr.review_decision, "");
    assert_eq!(pr.checks_status, "");
    assert_eq!(pr.merged_by, "ship-it");
    assert_eq!(pr.merged_at, Some(utc("2026-12-01T08:00:00Z")));
    assert!(pr.assignees.is_empty() && pr.labels.is_empty());
    assert_eq!(
        fake.graphql_calls()[0].variables,
        Some(json!({"owner": "acme", "name": "payments", "number": 9}))
    );
}

#[test]
fn check_runs_flatten_suites() {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "checkSuites",
        r#"{"data":{"node":{"commits":{"nodes":[{"commit":{"checkSuites":{"nodes":[
            {"checkRuns":{"nodes":[{"name":"build","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://ci/1"}]}},
            {"checkRuns":{"nodes":[{"name":"lint","status":"IN_PROGRESS","conclusion":null,"detailsUrl":null}]}}
        ]}}}]}}}}"#,
    );
    let runs = client(&fake).get_pr_check_runs("PR_1").unwrap();
    assert_eq!(
        runs,
        vec![
            CheckRun {
                name: "build".into(),
                status: "COMPLETED".into(),
                conclusion: "SUCCESS".into(),
                details_url: "https://ci/1".into(),
            },
            CheckRun {
                name: "lint".into(),
                status: "IN_PROGRESS".into(),
                ..Default::default()
            },
        ]
    );
}

#[test]
fn comments_map_threads_and_permalinks() {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "reviewThreads",
        r#"{"data":{"node":{
            "comments":{"nodes":[{"id":"IC_1","url":"https://github.com/a/b/pull/1#issuecomment-1",
                "author":{"login":"alice","avatarUrl":"a.png"},"body":"hi","createdAt":"2026-12-01T10:00:00Z"}]},
            "reviewThreads":{"nodes":[
                {"id":"RT_1","isResolved":true,"path":"src/lib.rs","line":null,"comments":{"nodes":[
                    {"id":"RC_1","url":"https://github.com/a/b/pull/1#discussion_r1","author":null,"body":"nit",
                     "path":"src/lib.rs","originalLine":12,"diffHunk":"@@ -1 +1 @@","createdAt":"2026-12-01T11:00:00Z"}]}},
                {"id":"RT_2","isResolved":false,"path":"x","line":3,"comments":{"nodes":[]}}]}}}}"#,
    );
    let comments = client(&fake).get_pr_comments("PR_1").unwrap();
    assert_eq!(
        comments.issue_comments,
        vec![IssueComment {
            id: "IC_1".into(),
            url: "https://github.com/a/b/pull/1#issuecomment-1".into(),
            author: "alice".into(),
            author_avatar: "a.png".into(),
            body: "hi".into(),
            created_at: utc("2026-12-01T10:00:00Z"),
        }]
    );
    assert_eq!(
        comments.review_threads,
        vec![
            ReviewThread {
                id: "RT_1".into(),
                url: "https://github.com/a/b/pull/1#discussion_r1".into(),
                is_resolved: true,
                path: "src/lib.rs".into(),
                line: 0,
                comments: vec![ReviewComment {
                    id: "RC_1".into(),
                    body: "nit".into(),
                    path: "src/lib.rs".into(),
                    line: 12,
                    diff_hunk: "@@ -1 +1 @@".into(),
                    created_at: utc("2026-12-01T11:00:00Z"),
                    ..Default::default()
                }],
            },
            ReviewThread {
                id: "RT_2".into(),
                path: "x".into(),
                line: 3,
                ..Default::default()
            },
        ]
    );
}

#[test]
fn commits_map_author_user() {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "commits(first: 250)",
        r#"{"data":{"node":{"commits":{"nodes":[
            {"commit":{"oid":"abc","messageHeadline":"Fix","message":"Fix\n\nbody","additions":2,"deletions":1,
             "author":{"name":"Alice","user":{"login":"alice","avatarUrl":"a.png"}},"committedDate":"2026-12-01T09:00:00Z"}},
            {"commit":{"oid":"def","author":{"name":"Bot","user":null}}}]}}}}"#,
    );
    let commits = client(&fake).get_pr_commits("PR_1").unwrap();
    assert_eq!(
        commits[0],
        PrCommit {
            oid: "abc".into(),
            message_headline: "Fix".into(),
            message: "Fix\n\nbody".into(),
            author_name: "Alice".into(),
            author_login: "alice".into(),
            author_avatar: "a.png".into(),
            committed_date: utc("2026-12-01T09:00:00Z"),
            additions: 2,
            deletions: 1,
        }
    );
    assert_eq!(commits[1].author_name, "Bot");
    assert_eq!(commits[1].author_login, "");
}

#[test]
fn repo_labels_paginate() {
    let fake = FakeTransport::new();
    fake.queue_graphql(
        "labels(first: 100",
        r#"{"data":{"repository":{"labels":{"nodes":[{"id":"L1","name":"a","color":"fff"}],"pageInfo":{"hasNextPage":true,"endCursor":"n1"}}}}}"#,
    );
    fake.queue_graphql(
        "labels(first: 100",
        r#"{"data":{"repository":{"labels":{"nodes":[{"id":"L2","name":"b","color":"000"}],"pageInfo":{"hasNextPage":false,"endCursor":"n2"}}}}}"#,
    );
    let labels = client(&fake).get_repo_labels("o", "r").unwrap();
    assert_eq!(labels.len(), 2);
    assert_eq!(
        fake.graphql_calls()[1].variables,
        Some(json!({"owner": "o", "repo": "r", "cursor": "n1"}))
    );
}

#[test]
fn fetch_repo_prs_filters_author_and_stops_at_max_pages() {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "pullRequests(states: $states",
        r#"{"data":{"repository":{"pullRequests":{"totalCount":3,"pageInfo":{"hasNextPage":true,"endCursor":"more"},
        "nodes":[{"id":"PR_1","author":{"login":"Alice"},"repository":{"name":"r","owner":{"login":"o"}}},
                 {"id":"PR_2","author":{"login":"bob"}}]}}}}"#,
    );
    let prs = client(&fake)
        .fetch_repo_prs("o", "r", &[PullRequestState::Open], "alice", 2)
        .unwrap();
    assert_eq!(prs.len(), 2, "one match per page, two pages");
    assert_eq!(prs[0].node_id, "PR_1");
    assert_eq!(prs[0].repo_owner, "o");
    let calls = fake.graphql_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].variables.as_ref().unwrap()["cursor"], "more");
}

#[test]
fn viewer_open_prs_use_rest_search() {
    let fake = FakeTransport::new();
    fake.on_graphql("{viewer{", r#"{"data":{"viewer":{"login":"octocat"}}}"#);
    fake.on_get(
        "/search/issues",
        json_response(
            r#"{"total_count":1,"items":[{"number":5,"title":"T","html_url":"https://github.com/acme/web/pull/5",
            "state":"open","draft":true,"node_id":"PR_5","created_at":"2026-11-01T00:00:00Z",
            "updated_at":"bad","user":{"login":"octocat"}}]}"#,
        ),
    );
    let page = client(&fake)
        .get_my_open_prs_for_repo_page("", "", "", 0, "", false)
        .unwrap();
    assert_eq!(page.page_info.total_count, 1);
    let pr = &page.pull_requests[0];
    assert_eq!(
        (
            pr.repo_owner.as_str(),
            pr.repo_name.as_str(),
            pr.state.as_str()
        ),
        ("acme", "web", "OPEN")
    );
    assert!(pr.is_draft);
    assert_eq!(
        *pr.created_at,
        Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap()
    );
    assert!(crate::time::is_go_zero(&pr.updated_at));
    assert_eq!(
        fake.get_calls(),
        vec![(
            "https://api.github.com/search/issues?q=is:pr+author:octocat+is:open&sort=updated&order=desc&per_page=30".to_string(),
            Some("application/vnd.github+json".to_string())
        )]
    );

    fake.on_get(
        "/search/issues",
        crate::github::fake::response(
            422,
            r#"{"message":"Validation Failed","errors":[{"message":"The listed users cannot be searched"}]}"#,
        ),
    );
    let err = client(&fake).get_viewer_open_prs().unwrap_err();
    let message = err.to_string();
    assert!(message.contains("Validation Failed"), "{message}");
    assert!(
        message.contains("The listed users cannot be searched"),
        "{message}"
    );
}

#[test]
fn query_documents_are_balanced() {
    let documents = [
        SEARCH_QUERY,
        REPO_PRS_QUERY,
        CHECK_RUNS_QUERY,
        SINGLE_PR_QUERY,
        SINGLE_PR_BY_NODE_ID_QUERY,
        PR_COMMENTS_QUERY,
        PR_COMMITS_QUERY,
        REPO_LABELS_QUERY,
    ];
    for doc in documents {
        crate::github::parity_tests::assert_balanced(doc);
    }
}
