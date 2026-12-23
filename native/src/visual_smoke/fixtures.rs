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
pub(super) const FILE_COUNT: usize = 24;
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

fn open(db: &Path, transport: Arc<dyn Transport>, signed_in: bool) -> Result<Arc<Core>> {
    let core = Core::open_with(Db::open(db)?, move |_| Ok(transport.clone()))?;
    core.settings().set_setting("theme", "dark")?;
    if signed_in {
        core.auth().login("fixture-token")?;
    }
    Ok(Arc::new(core))
}

fn diff_files() -> Value {
    let files: Vec<_> = (0..FILE_COUNT).map(|index| {
        let hunk_lines = 2 + 2 * REPLACEMENTS;
        let mut patch = format!("@@ -1,{hunk_lines} +1,{hunk_lines} @@\n pub fn render_file(items: &[DiffLine]) {{\n");
        for line in 0..REPLACEMENTS {
            writeln!(patch, "     // Paint review row {line} using the selected theme.\n\
                -    paint_line(items[{line}], Theme::Default);\n\
                +    paint_line(items[{line}], Theme::current());").expect("writing to a String");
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
    }).collect();
    Value::Array(files)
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
