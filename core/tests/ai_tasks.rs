//! End-to-end AI task flows against fake `gh` and `codex` scripts on PATH.
//!
//! The only test in this binary, because it changes PATH for the process.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use review_deck_core::ai::{AiEvent, AiReview, Severity, WorkspaceService};
use review_deck_core::storage::Db;

const FAKE_GH: &str = r#"#!/bin/sh
log="$FAKE_DIR/gh.log"
echo "GH_TOKEN=$GH_TOKEN $*" >> "$log"
case "$1 $2" in
  "pr diff") printf 'diff --git a/src/lib.rs b/src/lib.rs\n+fn added() {}\n' ;;
  "pr view") printf '{"body":"Intro text"}' ;;
  "pr edit") printf '%s' "$5" > "$FAKE_DIR/edited" ;;
esac
"#;

const FAKE_CODEX: &str = r#"#!/bin/sh
out=""; schema=""
while [ $# -gt 0 ]; do
  case "$1" in
    --output-last-message) out="$2"; shift ;;
    --output-schema) schema="$2"; shift ;;
  esac
  shift
done
input=$(cat)
printf '%s' "$input" > "$FAKE_DIR/stdin"
if [ -n "$schema" ]; then cp "$schema" "$FAKE_DIR/schema.json"; fi
if [ -f "$FAKE_DIR/slow" ]; then exec sleep 30; fi
case "$input" in
  *"Review this pull request diff:"*)
    printf '%s' '{"summary":"Adds a function.","cohorts":[{"name":"Lib","files":["src/lib.rs"],"summary":"New fn."}],"findings":[{"severity":"refactor","path":"src/lib.rs","start_line":1,"end_line":1,"title":"Empty fn","body":"It does nothing.","suggestion":null}]}' > "$out" ;;
  *"Generate a short concise title"*) printf '"Add helper"\n' > "$out" ;;
  *"guided code tour"*) printf 'Here you go:\n{"title":"T","summary":"S","steps":[]}\n' > "$out" ;;
  *"TL;DR"*) printf 'It adds a function.' > "$out" ;;
  *) printf 'A description.' > "$out" ;;
esac
"#;

fn write_script(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn channel() -> (impl Fn(AiEvent) + Send + 'static, Receiver<AiEvent>) {
    let (tx, rx) = mpsc::channel();
    (move |e| tx.send(e).unwrap(), rx)
}

fn next(rx: &Receiver<AiEvent>) -> AiEvent {
    rx.recv_timeout(Duration::from_secs(20)).expect("event")
}

#[test]
fn ai_tasks_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    write_script(&bin.join("gh"), FAKE_GH);
    write_script(&bin.join("codex"), FAKE_CODEX);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    // SAFETY: the only test in this binary; no other threads read the environment yet.
    unsafe {
        std::env::set_var("PATH", path);
        std::env::set_var("FAKE_DIR", tmp.path());
    }

    let db = Arc::new(Db::open(tmp.path().join("db.sqlite")).unwrap());
    db.migrate().unwrap();
    db.insert_tracked_repo(
        repo.to_str().unwrap(),
        "acme",
        "app",
        "git@github.com:acme/app.git",
    )
    .unwrap();
    db.set_setting("github_token", "tok").unwrap();
    db.set_setting("ai_review_prompt", "Focus on naming.")
        .unwrap();
    let svc = WorkspaceService::new(Arc::clone(&db));

    let tools = svc.check_tool_availability();
    assert!(tools.gh && tools.codex);
    assert_eq!(
        svc.start_ai_review("acme", "missing", 1, "PR_1", |_| {})
            .unwrap_err()
            .to_string(),
        "repository acme/missing is not tracked locally"
    );

    // Structured review: schema passed, prompt composed, result cached.
    let (cb, rx) = channel();
    svc.start_ai_review("acme", "app", 7, "PR_7", cb).unwrap();
    assert_eq!(next(&rx), AiEvent::ReviewStarted { pr_number: 7 });
    let AiEvent::ReviewResult { review, .. } = next(&rx) else {
        panic!("expected review result");
    };
    let AiReview::Structured(r) = AiReview::parse(&review) else {
        panic!("expected structured review: {review}");
    };
    assert_eq!(r.findings[0].severity, Severity::Refactor);
    let stdin = std::fs::read_to_string(tmp.path().join("stdin")).unwrap();
    assert!(stdin.starts_with("Focus on naming.\n\nRespond with a single JSON object"));
    assert!(stdin.contains("Review this pull request diff:\n\nPull request diff:\n\ndiff --git"));
    let schema = std::fs::read_to_string(tmp.path().join("schema.json")).unwrap();
    assert!(schema.contains("\"suggestion\""));
    let gh_log = std::fs::read_to_string(tmp.path().join("gh.log")).unwrap();
    assert!(gh_log.contains("GH_TOKEN=tok pr diff 7 --repo acme/app"));
    let cached = svc.get_ai_review("PR_7").unwrap().unwrap();
    assert_eq!(cached.review, review);
    assert!(matches!(cached.parsed(), AiReview::Structured(_)));

    // Title gets the branch's ticket prefix.
    let (cb, rx) = channel();
    svc.start_generate_title("acme", "app", 7, "ABC-12/helper", cb)
        .unwrap();
    assert_eq!(next(&rx), AiEvent::TitleStarted { pr_number: 7 });
    assert_eq!(
        next(&rx),
        AiEvent::TitleResult {
            title: "ABC-12: Add helper".into()
        }
    );

    // Tour: JSON extracted, cached, comment ID preserved across regeneration.
    let (cb, rx) = channel();
    svc.start_code_tour("acme", "app", 7, "PR_7", cb).unwrap();
    next(&rx);
    let AiEvent::TourResult {
        tour,
        comment_node_id,
        ..
    } = next(&rx)
    else {
        panic!("expected tour result");
    };
    assert_eq!(tour, r#"{"title":"T","summary":"S","steps":[]}"#);
    assert_eq!(comment_node_id, "");
    svc.set_code_tour_comment_id("PR_7", "IC_1").unwrap();
    let (cb, rx) = channel();
    svc.start_code_tour("acme", "app", 7, "PR_7", cb).unwrap();
    next(&rx);
    let AiEvent::TourResult {
        comment_node_id, ..
    } = next(&rx)
    else {
        panic!("expected tour result");
    };
    assert_eq!(comment_node_id, "IC_1");
    assert_eq!(
        svc.get_code_tour("PR_7").unwrap().unwrap().comment_node_id,
        "IC_1"
    );

    // Summary and description.
    let (cb, rx) = channel();
    svc.start_ai_summary("acme", "app", 7, "PR_7", cb).unwrap();
    next(&rx);
    assert!(
        matches!(next(&rx), AiEvent::SummaryResult { summary, .. } if summary == "It adds a function.")
    );
    assert_eq!(
        svc.get_ai_summary("PR_7").unwrap().unwrap().summary,
        "It adds a function."
    );
    let (cb, rx) = channel();
    svc.start_generate_description("acme", "app", 7, cb)
        .unwrap();
    next(&rx);
    assert!(
        matches!(next(&rx), AiEvent::DescriptionResult { description, .. } if description == "A description.")
    );

    // Appending the tour keeps the existing body and adds the tracked block.
    svc.append_code_tour_to_description("acme", "app", 7, "## Tour")
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("edited")).unwrap(),
        "Intro text\n\n<!-- review-deck:code-tour-start -->\n## Tour\n<!-- review-deck:code-tour-end -->"
    );

    // Cancel kills Codex: the summary reports "cancelled", the tour stops silently.
    std::fs::write(tmp.path().join("slow"), "").unwrap();
    let (cb, rx) = channel();
    svc.start_ai_summary("acme", "app", 7, "PR_7", cb).unwrap();
    next(&rx);
    std::thread::sleep(Duration::from_millis(300));
    svc.cancel_ai_summary();
    assert_eq!(
        next(&rx),
        AiEvent::SummaryError {
            error: "cancelled".into()
        }
    );

    let (cb, rx) = channel();
    svc.start_code_tour("acme", "app", 7, "PR_7", cb).unwrap();
    next(&rx);
    std::thread::sleep(Duration::from_millis(300));
    svc.cancel_code_tour();
    assert!(rx.recv_timeout(Duration::from_secs(4)).is_err());

    // Starting a review supersedes the running one.
    let (cb1, rx1) = channel();
    svc.start_ai_review("acme", "app", 7, "PR_7", cb1).unwrap();
    next(&rx1);
    std::thread::sleep(Duration::from_millis(300));
    let (cb2, rx2) = channel();
    svc.start_ai_review("acme", "app", 8, "PR_8", cb2).unwrap();
    assert_eq!(
        next(&rx1),
        AiEvent::ReviewError {
            error: "cancelled".into()
        }
    );
    assert_eq!(next(&rx2), AiEvent::ReviewStarted { pr_number: 8 });
    std::thread::sleep(Duration::from_millis(300));
    svc.cancel_ai_review();
    assert_eq!(
        next(&rx2),
        AiEvent::ReviewError {
            error: "cancelled".into()
        }
    );
}
