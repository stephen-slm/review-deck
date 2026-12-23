use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};

use anyhow::Result;
use chrono::{TimeDelta, Utc};
use futures::channel::oneshot;
use review_deck_core::github::fake::{FakeTransport, json_response};
use review_deck_core::github::{GraphQlRequest, HttpResponse, Transport};
use review_deck_core::services::Core;
use review_deck_core::storage::Db;
use serde_json::{Value, json};

pub(super) const LARGE_ID: &str = "PR_FIXTURE_7";
pub(super) const PALETTE_IDS: [&str; 2] = [LARGE_ID, "PR_FIXTURE_8"];
pub(super) const FIRST_FILE: &str = "src/diff/render_00.rs";
pub(super) const REVIEW_ID: &str = "PR_FIXTURE_REVIEW";
pub(super) const REVIEW_FILE: &str = "src/diff/render_01.rs";
pub(super) const REVIEW_BEFORE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(super) const REVIEW_AFTER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(super) const FILE_COUNT: usize = 24;
pub(super) const SHOWCASE_PRS: usize = 11;
pub(super) const QUERY: &str = "render";
const REVIEW_MUTATION: &str = "addPullRequestReview(input:";
const REPLACEMENTS: usize = 32;

pub(super) fn rejected_login(db: &Path) -> Result<Arc<Core>> {
    let fake = FakeTransport::new();
    fake.on_graphql_response("{viewer{", 401, r#"{"message":"Bad credentials"}"#);
    open(db, Arc::new(fake), false)
}

fn viewer() -> FakeTransport {
    let fake = FakeTransport::new();
    fake.on_graphql(
        "{viewer{",
        r#"{"data":{"viewer":{"login":"morgan","name":"Morgan Lee","avatarUrl":""}}}"#,
    );
    fake
}

fn pull_request(id: &str, number: i64, title: &str, author: &str) -> Value {
    // Give relative dates a 12-hour margin so snapshots of the same fixture show the same ages.
    let reference = Utc::now() - TimeDelta::hours(12);
    let files = if id == LARGE_ID { FILE_COUNT } else { 2 };
    json!({
        "id": id,
        "number": number,
        "title": title,
        "url": format!("https://github.com/example/review-tools/pull/{number}"),
        "state": "OPEN",
        "body": "Keep rendering predictable when a pull request changes hundreds of lines.",
        "mergeable": "MERGEABLE",
        "baseRefName": "main",
        "headRefName": if number == 9 { "keyboard-navigation" } else { "diff-rendering" },
        "headRefOid": "ccccccc0123456789",
        "additions": files * REPLACEMENTS,
        "deletions": files * REPLACEMENTS,
        "changedFiles": files,
        "author": {"login": author, "avatarUrl": ""},
        "repository": {"name": "review-tools", "owner": {"login": "example"}},
        "createdAt": (reference - TimeDelta::days(5)).to_rfc3339(),
        "updatedAt": (reference - TimeDelta::days(number - 6)).to_rfc3339(),
        "commits": {"totalCount": 1, "nodes": []},
        "labels": {"nodes": [{"id": "LABEL_1", "name": "performance", "color": "5e81ac"}]},
    })
}

pub(super) fn palette(db: &Path) -> Result<Arc<Core>> {
    let fake = viewer();
    let nodes = [
        pull_request(LARGE_ID, 7, "Render large pull request diffs", "morgan"),
        pull_request(
            PALETTE_IDS[1],
            8,
            "Render the selected file heading",
            "morgan",
        ),
        pull_request("PR_FIXTURE_9", 9, "Improve keyboard navigation", "morgan"),
    ];
    fake.on_graphql(
        "search(",
        &json!({"data": {"search": {
            "issueCount": nodes.len(),
            "pageInfo": {"hasNextPage": false, "endCursor": ""},
            "nodes": nodes,
        }}})
        .to_string(),
    );
    open(db, Arc::new(fake), true)
}

pub(super) fn large_diff(db: &Path) -> Result<(Arc<Core>, ReviewGate)> {
    let fake = viewer();
    let large = pull_request(LARGE_ID, 7, "Render large pull request diffs", "lin");
    fake.on_graphql(
        "node(id: $id){... on PullRequest{id,number",
        &json!({"data": {"node": large}}).to_string(),
    );
    fake.on_graphql(
        "pullRequest(number: $number)",
        &json!({"data": {"repository": {"pullRequest": large}}}).to_string(),
    );
    fake.on_graphql(
        "checkSuites",
        r#"{"data":{"node":{"commits":{"nodes":[]}}}}"#,
    );
    fake.on_graphql(
        "commits(first: 250)",
        r#"{"data":{"node":{"commits":{"nodes":[]}}}}"#,
    );
    fake.on_graphql(
        "reviewThreads(first: 100)",
        r#"{"data":{"node":{"comments":{"nodes":[]},"reviewThreads":{"nodes":[]}}}}"#,
    );
    fake.on_graphql(
        REVIEW_MUTATION,
        r#"{"data":{"addPullRequestReview":{"pullRequestReview":{"id":"RV_FIXTURE"}}}}"#,
    );
    fake.on_get("/pulls/7/files", json_response(&diff_files().to_string()));
    let (started_tx, started) = oneshot::channel();
    let (resume, resume_rx) = mpsc::channel();
    let transport = ReviewTransport {
        fake,
        review: Mutex::new(Some(PendingReview {
            started: started_tx,
            resume: resume_rx,
        })),
    };
    let core = open(db, Arc::new(transport), true)?;
    Ok((core, ReviewGate { started, resume }))
}

pub(super) fn showcase(db: &Path) -> Result<Arc<Core>> {
    let fake = viewer();
    let mut featured = pull_request(LARGE_ID, 7, "Render large pull request diffs", "morgan");
    featured["body"] =
        json!("Keep the first diff interactive while the rest of the changed files are prepared.");
    featured["reviewDecision"] = json!("APPROVED");
    featured["reviewRequests"] = json!({"nodes": [{"requestedReviewer": {"login": "lin"}}]});
    featured["reviews"] = json!({"nodes": [{
        "author": {"login": "sam", "avatarUrl": ""},
        "state": "APPROVED",
        "submittedAt": (Utc::now() - TimeDelta::hours(9)).to_rfc3339(),
    }]});
    featured["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]);

    let samples = [
        (
            18,
            "web-app",
            "Make navigation keyboard accessible",
            [92, 24, 6],
            "APPROVED",
            "SUCCESS",
        ),
        (
            41,
            "edge-api",
            "Handle delayed webhook deliveries",
            [184, 36, 7],
            "REVIEW_REQUIRED",
            "PENDING",
        ),
        (
            21,
            "web-app",
            "Preserve filters when returning from settings",
            [44, 15, 3],
            "REVIEW_REQUIRED",
            "SUCCESS",
        ),
        (
            12,
            "design-system",
            "Improve contrast on selected rows",
            [26, 12, 4],
            "APPROVED",
            "SUCCESS",
        ),
        (
            10,
            "review-tools",
            "Keep comment drafts when switching files",
            [103, 42, 5],
            "REVIEW_REQUIRED",
            "PENDING",
        ),
        (
            42,
            "edge-api",
            "Add request IDs to integration logs",
            [61, 8, 4],
            "REVIEW_REQUIRED",
            "SUCCESS",
        ),
        (
            15,
            "design-system",
            "Add focus rings to segmented controls",
            [85, 21, 6],
            "CHANGES_REQUESTED",
            "FAILURE",
        ),
        (
            25,
            "web-app",
            "Show retry actions on empty states",
            [30, 9, 2],
            "APPROVED",
            "SUCCESS",
        ),
        (
            47,
            "edge-api",
            "Document pagination boundaries",
            [12, 5, 1],
            "REVIEW_REQUIRED",
            "SUCCESS",
        ),
        (
            19,
            "design-system",
            "Unify button spacing tokens",
            [251, 112, 14],
            "REVIEW_REQUIRED",
            "PENDING",
        ),
    ];
    let now = Utc::now();
    let mut prs = vec![featured.clone()];
    for (position, (number, repo, title, [added, deleted, files], review, checks)) in
        samples.into_iter().enumerate()
    {
        let mut pr = pull_request(&format!("PR_SHOWCASE_{number}"), number, title, "morgan");
        pr["url"] = json!(format!("https://github.com/example/{repo}/pull/{number}"));
        pr["repository"]["name"] = json!(repo);
        pr["createdAt"] = json!((now - TimeDelta::days(3 + position as i64 / 2)).to_rfc3339());
        pr["updatedAt"] = json!((now - TimeDelta::hours(2 + position as i64 * 3)).to_rfc3339());
        pr["isDraft"] = json!(number == 19);
        pr["additions"] = json!(added);
        pr["deletions"] = json!(deleted);
        pr["changedFiles"] = json!(files);
        pr["reviewDecision"] = json!(review);
        pr["commits"]["nodes"] = json!([{"commit": {"statusCheckRollup": {"state": checks}}}]);
        prs.push(pr);
    }
    fake.on_graphql(
        "search(",
        &json!({"data": {"search": {
            "issueCount": prs.len(), "pageInfo": {"hasNextPage": false, "endCursor": null},
            "nodes": prs,
        }}})
        .to_string(),
    );
    fake.on_graphql(
        "node(id: $id){... on PullRequest{id,number",
        &json!({"data": {"node": featured}}).to_string(),
    );
    fake.on_graphql(
        "pullRequest(number: $number)",
        &json!({"data": {"repository": {"pullRequest": featured}}}).to_string(),
    );
    fake.on_graphql(
        "checkSuites",
        r#"{"data":{"node":{"commits":{"nodes":[{"commit":{"checkSuites":{"nodes":[{"checkRuns":{"nodes":[
          {"name":"Build (macOS)","status":"COMPLETED","conclusion":"SUCCESS"},
          {"name":"Native regression tests","status":"COMPLETED","conclusion":"SUCCESS"},
          {"name":"Format and lint","status":"COMPLETED","conclusion":"SUCCESS"}
        ]}}]}}}]}}}}"#,
    );
    fake.on_graphql(
        "commits(first: 250)",
        &json!({"data":{"node":{"commits":{"nodes":[{"commit":{
            "oid": "c213c098dd6b829c213c098dd6b829c213c098d",
            "messageHeadline": "Prepare visible diff rows first",
            "author": {"name": "Morgan Lee", "user": {"login": "morgan"}},
            "committedDate": (now - TimeDelta::hours(18)).to_rfc3339(),
        }}]}}}})
        .to_string(),
    );
    fake.on_graphql(
        "reviewThreads(first: 100)",
        r#"{"data":{"node":{"comments":{"nodes":[]},"reviewThreads":{"nodes":[]}}}}"#,
    );
    fake.on_get("/pulls/7/files", json_response(&diff_files().to_string()));
    open(db, Arc::new(fake), true)
}

pub(super) fn review_progress(db: &Path) -> Result<(Arc<Core>, FakeTransport)> {
    let fake = viewer();
    set_review_head(&fake, REVIEW_BEFORE);
    let files: Vec<_> = (0..3).map(diff_file).collect();
    fake.on_get("/pulls/7/files", json_response(&json!(files).to_string()));
    fake.on_graphql(
        "checkSuites",
        r#"{"data":{"node":{"commits":{"nodes":[]}}}}"#,
    );
    fake.on_graphql(
        "commits(first: 250)",
        r#"{"data":{"node":{"commits":{"nodes":[]}}}}"#,
    );
    fake.on_graphql(
        "reviewThreads(first: 100)",
        r#"{"data":{"node":{"comments":{"nodes":[]},"reviewThreads":{"nodes":[]}}}}"#,
    );
    let core = open(db, Arc::new(StackTransport(fake.clone())), true)?;
    Ok((core, fake))
}

pub(super) fn push_review_commit(fake: &FakeTransport) {
    set_review_head(fake, REVIEW_AFTER);
    let mut file = diff_file(1);
    file["additions"] = json!(1);
    file["deletions"] = json!(1);
    file["changes"] = json!(2);
    file["patch"] = json!(
        "@@ -1,3 +1,3 @@\n pub fn render_file() {\n-    paint_diff();\n+    paint_reviewed_diff();\n }"
    );
    fake.on_get(
        &format!("/compare/{REVIEW_BEFORE}...{REVIEW_AFTER}"),
        json_response(
            &json!({
                "status": "ahead",
                "ahead_by": 1,
                "behind_by": 0,
                "merge_base_commit": {"sha": REVIEW_BEFORE},
                "files": [diff_file(0), file],
            })
            .to_string(),
        ),
    );
}

fn set_review_head(fake: &FakeTransport, head: &str) {
    let mut pr = pull_request(REVIEW_ID, 7, "Review changes between visits", "lin");
    pr["baseRefName"] = json!("review-foundation");
    pr["headRefName"] = json!("review-progress");
    pr["headRefOid"] = json!(head);
    pr["changedFiles"] = json!(3);
    fake.on_graphql(
        "node(id: $id){... on PullRequest{id,number",
        &json!({"data": {"node": pr}}).to_string(),
    );
    fake.on_graphql(
        "pullRequest(number: $number)",
        &json!({"data": {"repository": {"pullRequest": pr}}}).to_string(),
    );
}

const STACK_REPO: &str = "REPO_FIXTURE";
const STACK_PRS: &[(&str, i64, &str, &str, &str)] = &[
    (
        "PR_FIXTURE_FOUNDATION",
        6,
        "Prepare diff rendering",
        "review-foundation",
        "main",
    ),
    (
        REVIEW_ID,
        7,
        "Review changes between visits",
        "review-progress",
        "review-foundation",
    ),
    (
        "PR_FIXTURE_DEPENDENT",
        8,
        "Polish review summaries",
        "review-summary",
        "review-progress",
    ),
    (
        "PR_FIXTURE_SIBLING",
        9,
        "Export review checkpoints",
        "review-export",
        "review-progress",
    ),
];

fn stack_pr((id, number, title, head, base): (&str, i64, &str, &str, &str)) -> Value {
    let repo = json!({
        "id": STACK_REPO,
        "nameWithOwner": "example/review-tools",
        "defaultBranchRef": {"name": "main"},
    });
    json!({
        "id": id,
        "number": number,
        "title": title,
        "state": "OPEN",
        "headRefName": head,
        "baseRefName": base,
        "headRepository": repo,
        "baseRepository": repo,
    })
}

struct StackTransport(FakeTransport);

impl Transport for StackTransport {
    fn graphql(&self, request: &GraphQlRequest) -> review_deck_core::Result<HttpResponse> {
        if request.query.contains("query ReviewStackCurrent") {
            let id = request
                .variables
                .as_ref()
                .and_then(|vars| vars["id"].as_str());
            let pr = STACK_PRS.iter().copied().find(|pr| Some(pr.0) == id);
            return Ok(json_response(
                &json!({"data": {"node": pr.map(stack_pr)}}).to_string(),
            ));
        }

        let parents = request.query.contains("query ReviewStackParents");
        if parents || request.query.contains("query ReviewStackChildren") {
            let variables = request.variables.as_ref();
            let branch = variables.and_then(|vars| vars["ref"].as_str());
            let repo = variables.and_then(|vars| vars["repo"].as_str());
            let matching: Vec<_> = STACK_PRS
                .iter()
                .copied()
                .filter(|pr| {
                    repo == Some(STACK_REPO) && branch == Some(if parents { pr.3 } else { pr.4 })
                })
                .map(stack_pr)
                .collect();
            return Ok(json_response(
                &json!({"data": {"node": {
                    "id": STACK_REPO,
                    "parent": null,
                    "pullRequests": {
                        "nodes": matching,
                        "pageInfo": {"hasNextPage": false, "endCursor": null},
                    },
                }}})
                .to_string(),
            ));
        }

        self.0.graphql(request)
    }

    fn get(&self, url: &str, accept: Option<&str>) -> review_deck_core::Result<HttpResponse> {
        self.0.get(url, accept)
    }
}

fn open(db: &Path, transport: Arc<dyn Transport>, signed_in: bool) -> Result<Arc<Core>> {
    let core = Core::open_with(Db::open(db)?, move |_| Ok(transport.clone()))?;
    core.settings().set_setting("theme", "dark")?;
    if signed_in {
        core.auth().login("fixture-token")?;
    }
    Ok(Arc::new(core))
}

fn diff_files() -> Value {
    Value::Array((0..FILE_COUNT).map(diff_file).collect())
}

fn diff_file(index: usize) -> Value {
    let hunk_lines = 2 + 2 * REPLACEMENTS;
    let mut patch = format!(
        "@@ -1,{hunk_lines} +1,{hunk_lines} @@\n pub fn render_file(items: &[DiffLine]) {{\n"
    );
    for line in 0..REPLACEMENTS {
        writeln!(
            patch,
            "     // Paint review row {line} using the selected theme.\n\
             -    paint_line(items[{line}], Theme::Default);\n\
             +    paint_line(items[{line}], Theme::current());"
        )
        .expect("writing to a String");
    }
    patch.push_str(" }");
    json!({
        "filename": format!("src/diff/render_{index:02}.rs"),
        "status": "modified",
        "additions": REPLACEMENTS,
        "deletions": REPLACEMENTS,
        "changes": 2 * REPLACEMENTS,
        "patch": patch,
    })
}

pub(super) struct ReviewGate {
    pub(super) started: oneshot::Receiver<()>,
    // Dropping the sender unblocks the request, even if a screenshot fails.
    pub(super) resume: mpsc::Sender<()>,
}

struct PendingReview {
    started: oneshot::Sender<()>,
    resume: mpsc::Receiver<()>,
}

struct ReviewTransport {
    fake: FakeTransport,
    review: Mutex<Option<PendingReview>>,
}

impl Transport for ReviewTransport {
    fn graphql(&self, request: &GraphQlRequest) -> review_deck_core::Result<HttpResponse> {
        if request.query.contains(REVIEW_MUTATION) {
            let review = self.review.lock().expect("fixture review lock").take();
            if let Some(review) = review {
                review.started.send(()).ok();
                let _ = review.resume.recv();
            }
        }
        self.fake.graphql(request)
    }

    fn get(&self, url: &str, accept: Option<&str>) -> review_deck_core::Result<HttpResponse> {
        self.fake.get(url, accept)
    }
}
