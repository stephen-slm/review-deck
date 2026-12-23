//! Review threads, the comment composer, the pending review and the conversation, driven
//! through the window with a core on `FakeTransport`.

use gpui::{Entity, Focusable, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use review_deck_core::services::ReviewTemplate;
use serde_json::{Value, json};

use super::detail_tests::{Harness, NODE, calls, click, harness, open_detail};
use super::diff_model::Side;
use super::diff_pane::BlockAnchor;
use super::threads::{BlockKey, ConversationView, ReplyOrigin};
use super::view::{CentreTab, PrDetail, Section};

const COMMENTS: &str = "reviewThreads(first: 100)";

fn comment(id: &str, author: &str, body: &str, at: &str) -> Value {
    json!({
        "id": id,
        "url": format!("https://github.com/acme/app/pull/7#discussion_{id}"),
        "author": {"login": author, "avatarUrl": ""},
        "body": body,
        "path": "src/a.rs",
        "originalLine": 12,
        "diffHunk": "@@ -11,2 +11,3 @@\n a\n+b",
        "createdAt": at,
    })
}

fn thread(id: &str, line: Option<i64>, resolved: bool, comments: Vec<Value>) -> Value {
    json!({
        "id": id,
        "isResolved": resolved,
        "path": "src/a.rs",
        "line": line,
        "comments": {"nodes": comments},
    })
}

/// T1 on head line 12, T2 outdated and resolved, T3 by a filtered bot; IC1 by a person and
/// IC2 by a filtered bot.
fn threads(t1_resolved: bool, t1_replies: Vec<Value>) -> Value {
    let mut t1 = vec![comment(
        "C1",
        "alice",
        "Looks **off**",
        "2026-11-06T00:00:00Z",
    )];
    t1.extend(t1_replies);
    json!({"data": {"node": {
        "comments": {"nodes": [
            {"id": "IC1", "url": "https://github.com/acme/app/pull/7#issuecomment-1",
             "author": {"login": "carol", "avatarUrl": ""}, "body": "Nice work",
             "createdAt": "2026-11-05T00:00:00Z"},
            {"id": "IC2", "url": "https://github.com/acme/app/pull/7#issuecomment-2",
             "author": {"login": "copilot-pull-request-reviewer[bot]", "avatarUrl": ""},
             "body": "Summary", "createdAt": "2026-11-05T01:00:00Z"}
        ]},
        "reviewThreads": {"nodes": [
            thread("T1", Some(12), t1_resolved, t1),
            thread("T2", None, true, vec![comment("C2", "bob", "Old", "2026-11-04T00:00:00Z")]),
            thread("T3", Some(11), false,
                   vec![comment("C3", "github-actions[bot]", "Lint", "2026-11-07T00:00:00Z")]),
        ]},
    }}})
}

pub(super) fn with_threads(harness: &Harness) {
    harness
        .fake
        .on_graphql(COMMENTS, &threads(false, vec![]).to_string());
}

fn open<'a>(
    harness: &Harness,
    cx: &'a mut TestAppContext,
) -> (Entity<PrDetail>, &'a mut VisualTestContext) {
    with_threads(harness);
    let (_, view, cx) = open_detail(harness, cx);
    show_files(&view, cx);
    (view, cx)
}

/// The Files tab, keeping the focused section.
pub(super) fn show_files(view: &Entity<PrDetail>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, |view, cx| view.toggle_walkthrough(cx)));
    cx.run_until_parked();
}

fn focus_page(view: &Entity<PrDetail>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| view.read(cx).focus_handle(cx).focus(window));
}

fn click_line(cx: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not rendered"))
        .center();
    cx.simulate_mouse_down(at, MouseButton::Left, modifiers);
    cx.simulate_mouse_up(at, MouseButton::Left, modifiers);
    cx.run_until_parked();
}

fn input_value(
    view: &Entity<PrDetail>,
    cx: &mut VisualTestContext,
    pick: impl Fn(&PrDetail) -> Entity<gpui_component::input::InputState>,
) -> String {
    cx.update(|_, cx| pick(view.read(cx)).read(cx).value().to_string())
}

#[gpui::test]
fn threads_render_at_their_line_and_outdated_ones_under_the_file_header(cx: &mut TestAppContext) {
    let harness = harness();
    let (view, cx) = open(&harness, cx);
    let layout = cx.update(|_, cx| view.read(cx).block_layout());
    assert_eq!(
        layout,
        [
            (
                BlockKey::Thread("T1".into()),
                BlockAnchor::Line {
                    path: "src/a.rs".into(),
                    side: Side::New,
                    line: 12
                }
            ),
            (
                BlockKey::Thread("T2".into()),
                BlockAnchor::File {
                    path: "src/a.rs".into()
                }
            ),
            (
                BlockKey::Thread("T3".into()),
                BlockAnchor::Line {
                    path: "src/a.rs".into(),
                    side: Side::New,
                    line: 11
                }
            ),
        ],
        "the diff shows every thread, filtered users' too, as DiffView"
    );
    assert!(cx.debug_bounds("inline-thread-T3").is_some());
    let t1 = cx.debug_bounds("inline-thread-T1").expect("T1 renders");
    let t2 = cx.debug_bounds("inline-thread-T2").expect("T2 renders");
    let line11 = cx.debug_bounds("code-0-new-11").unwrap();
    let line12 = cx.debug_bounds("code-0-new-12").unwrap();
    let line13 = cx.debug_bounds("code-0-new-13").unwrap();
    assert!(t1.top() >= line12.bottom() && t1.bottom() <= line13.top());
    assert!(t2.bottom() <= line11.top(), "outdated: above the code");
    // Resolved starts folded behind its toggle; the outdated chip says why it moved.
    assert!(cx.debug_bounds("thread-outdated").is_some());
    assert!(cx.update(|_, cx| view.read(cx).is_inline_collapsed("T2")));
    assert!(cx.debug_bounds("inline-thread-reply-T2").is_none());
    click(cx, "inline-thread-fold-T2");
    assert!(cx.debug_bounds("inline-thread-reply-T2").is_some());
    assert!(cx.debug_bounds("inline-thread-reply-T1").is_some());
}

#[gpui::test]
fn replying_posts_and_the_reply_appears_after_the_refresh(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "addPullRequestReviewThreadReply(",
        r#"{"data":{"addPullRequestReviewThreadReply":{"comment":{"id":"C9"}}}}"#,
    );
    let (view, cx) = open(&harness, cx);

    // Escape hides the inline box and keeps its text.
    click(cx, "inline-thread-reply-T1");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).reply_target()),
        Some(("T1".into(), ReplyOrigin::Inline))
    );
    cx.simulate_input("Thanks");
    cx.simulate_keystrokes("escape");
    assert_eq!(cx.update(|_, cx| view.read(cx).reply_target()), None);
    click(cx, "inline-thread-reply-T1");
    assert_eq!(
        input_value(&view, cx, |v| v.review.reply_input.clone()),
        "Thanks"
    );

    let before = calls(&harness, COMMENTS).len();
    harness.fake.on_graphql(
        COMMENTS,
        &threads(
            false,
            vec![comment("C9", "octocat", "Thanks", "2026-11-08T00:00:00Z")],
        )
        .to_string(),
    );
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    let sent = calls(&harness, "addPullRequestReviewThreadReply(");
    assert_eq!(
        sent,
        [json!({"input": {"pullRequestReviewThreadId": "T1", "body": "Thanks"}})]
    );
    assert_eq!(calls(&harness, COMMENTS).len(), before + 1, "refreshed");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.reply_target(), None);
        assert_eq!(view.thread("T1").unwrap().comments.len(), 2);
    });
    assert!(cx.debug_bounds("inline-thread-T1").is_some());
}

#[gpui::test]
fn r_and_u_resolve_and_unresolve_the_selected_thread(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "ResolveReviewThreadInput!",
        r#"{"data":{"resolveReviewThread":{"thread":{"id":"T1","isResolved":true}}}}"#,
    );
    harness.fake.on_graphql(
        "UnresolveReviewThreadInput!",
        r#"{"data":{"unresolveReviewThread":{"thread":{"id":"T1","isResolved":false}}}}"#,
    );
    let (view, cx) = open(&harness, cx);

    // In the diff: the thread last clicked.
    click(cx, "inline-thread-T1");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).selected_thread().map(str::to_owned)),
        Some("T1".into())
    );
    focus_page(&view, cx);
    harness
        .fake
        .on_graphql(COMMENTS, &threads(true, vec![]).to_string());
    cx.simulate_keystrokes("r");
    assert!(
        cx.update(|_, cx| view.read(cx).thread("T1").unwrap().is_resolved),
        "shown at once"
    );
    cx.run_until_parked();
    assert_eq!(
        calls(&harness, "ResolveReviewThreadInput!"),
        [json!({"input": {"threadId": "T1"}})]
    );
    // Already resolved: `r` again does nothing.
    cx.simulate_keystrokes("r");
    cx.run_until_parked();
    assert_eq!(calls(&harness, "ResolveReviewThreadInput!").len(), 1);

    // In the conversation: the selected item. IC1 first, then the threads by file.
    harness
        .fake
        .on_graphql(COMMENTS, &threads(false, vec![]).to_string());
    cx.simulate_keystrokes("3");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).section()),
        Section::Conversation
    );
    cx.simulate_keystrokes("j u");
    cx.run_until_parked();
    assert!(
        calls(&harness, "UnresolveReviewThreadInput!").is_empty(),
        "a comment is not a thread"
    );
    cx.simulate_keystrokes("j u");
    cx.run_until_parked();
    assert_eq!(
        calls(&harness, "UnresolveReviewThreadInput!"),
        [json!({"input": {"threadId": "T1"}})]
    );
    assert!(!cx.update(|_, cx| view.read(cx).thread("T1").unwrap().is_resolved));
}

#[gpui::test]
fn a_failed_resolve_puts_the_thread_back(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql_response(
        "ResolveReviewThreadInput!",
        200,
        r#"{"errors":[{"message":"no permission"}]}"#,
    );
    let (view, cx) = open(&harness, cx);
    click(cx, "inline-thread-resolve-T1");
    assert_eq!(calls(&harness, "ResolveReviewThreadInput!").len(), 1);
    assert!(!cx.update(|_, cx| view.read(cx).thread("T1").unwrap().is_resolved));
}

#[gpui::test]
fn the_composer_posts_a_single_comment_on_the_selected_range(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "addPullRequestReview(",
        r#"{"data":{"addPullRequestReview":{"pullRequestReview":{"id":"R1"}}}}"#,
    );
    let (view, cx) = open(&harness, cx);
    click_line(cx, "code-0-new-11", Modifiers::none());
    click_line(cx, "code-0-new-12", Modifiers::shift());
    cx.update(|_, cx| {
        let target = view.read(cx).composer().cloned().unwrap();
        assert_eq!((target.start_line, target.end_line), (11, 12));
    });
    assert!(cx.debug_bounds("comment-composer").is_some());
    // Empty: nothing is sent.
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    assert!(calls(&harness, "addPullRequestReview(").is_empty());

    cx.simulate_input("Nit: rename");
    let before = calls(&harness, COMMENTS).len();
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    assert_eq!(
        calls(&harness, "addPullRequestReview("),
        [
            json!({"input": {"pullRequestId": NODE, "event": "COMMENT", "threads": [{
                "body": "Nit: rename", "path": "src/a.rs", "line": 12, "side": "RIGHT",
                "startLine": 11, "startSide": "RIGHT"
            }]}})
        ]
    );
    assert!(cx.update(|_, cx| view.read(cx).composer().is_none()));
    assert!(
        !cx.update(|_, cx| view.read(cx).block_layout())
            .iter()
            .any(|(key, _)| *key == BlockKey::Composer)
    );
    assert_eq!(calls(&harness, COMMENTS).len(), before + 1);

    // Escape closes the form without sending.
    click_line(cx, "code-0-new-13", Modifiers::none());
    cx.simulate_input("never mind");
    cx.simulate_keystrokes("escape");
    assert!(cx.update(|_, cx| view.read(cx).composer().is_none()));
    assert_eq!(calls(&harness, "addPullRequestReview(").len(), 1);
}

#[gpui::test]
fn staged_comments_build_a_pending_review_that_submits_together(cx: &mut TestAppContext) {
    let harness = harness();
    harness
        .core
        .settings()
        .set_review_templates(&[ReviewTemplate {
            name: "LGTM".into(),
            body: "Looks good to me".into(),
        }])
        .unwrap();
    harness.fake.on_graphql(
        "addPullRequestReview(",
        r#"{"data":{"addPullRequestReview":{"pullRequestReview":{"id":"R1"}}}}"#,
    );
    let (view, cx) = open(&harness, cx);
    let drafts = |view: &Entity<PrDetail>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).drafts(cx).len())
    };

    // Shift+Enter stages.
    click_line(cx, "code-0-new-12", Modifiers::none());
    cx.simulate_input("First");
    cx.simulate_keystrokes("shift-enter");
    assert_eq!(drafts(&view, cx), 1);
    assert!(cx.update(|_, cx| view.read(cx).composer().is_none()));
    assert!(cx.debug_bounds("pending-review-bar").is_some());
    assert!(
        cx.debug_bounds("inline-draft-1").is_some(),
        "shown at its line"
    );

    // A template appends on a new line; "Add to review" stages.
    click_line(cx, "code-0-new-11", Modifiers::none());
    cx.simulate_input("Second");
    click(cx, "composer-templates");
    click(cx, "composer-template-0");
    assert_eq!(
        input_value(&view, cx, |v| v.review.composer_input.clone()),
        "Second\nLooks good to me"
    );
    click(cx, "composer-stage");
    assert_eq!(drafts(&view, cx), 2);
    assert!(cx.debug_bounds("inline-draft-2").is_some());

    // The bar lists them; approving submits both with the summary.
    click(cx, "pending-review-toggle");
    assert!(cx.update(|_, cx| view.read(cx).pending_expanded()));
    cx.update(|window, cx| {
        let input = view.read(cx).review.review_body_input.clone();
        input.update(cx, |input, cx| input.set_value("Summary", window, cx));
    });
    click(cx, "pending-submit-APPROVE");
    assert_eq!(
        calls(&harness, "addPullRequestReview("),
        [
            json!({"input": {"pullRequestId": NODE, "event": "APPROVE", "body": "Summary",
            "threads": [
                {"body": "First", "path": "src/a.rs", "line": 12, "side": "RIGHT"},
                {"body": "Second\nLooks good to me", "path": "src/a.rs", "line": 11,
                 "side": "RIGHT"}
            ]}})
        ]
    );
    assert_eq!(drafts(&view, cx), 0);
    assert!(!cx.update(|_, cx| view.read(cx).pending_expanded()));
    assert!(
        !cx.update(|_, cx| view.read(cx).block_layout())
            .iter()
            .any(|(key, _)| matches!(key, BlockKey::Draft(_)))
    );
}

#[gpui::test]
fn ambiguous_batch_review_refreshes_and_keeps_drafts(cx: &mut TestAppContext) {
    let harness = harness();
    harness
        .fake
        .on_graphql_response("addPullRequestReview(", 504, "<html>proxy timed out</html>");
    let (view, cx) = open(&harness, cx);
    click_line(cx, "code-0-new-12", Modifiers::none());
    cx.simulate_input("Keep this draft");
    cx.simulate_keystrokes("shift-enter");
    click(cx, "pending-review-toggle");
    cx.update(|window, cx| {
        let input = view.read(cx).review.review_body_input.clone();
        input.update(cx, |input, cx| input.set_value("Summary", window, cx));
    });

    let before = calls(&harness, "pullRequest(number: $number)").len();
    let comments_before = calls(&harness, COMMENTS).len();
    click(cx, "pending-submit-COMMENT");

    assert_eq!(calls(&harness, "addPullRequestReview(").len(), 1);
    assert_eq!(
        calls(&harness, "pullRequest(number: $number)").len(),
        before + 1
    );
    assert!(calls(&harness, COMMENTS).len() > comments_before);
    assert_eq!(
        input_value(&view, cx, |v| v.review.review_body_input.clone()),
        "Summary"
    );
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.drafts(cx)[0].body, "Keep this draft");
        let error = view.review.pending_error.as_deref().unwrap();
        assert!(error.contains("before submitting again"), "{error}");
        assert!(!error.contains("<html>"), "{error}");
    });
}

#[gpui::test]
fn discarding_drops_every_draft(cx: &mut TestAppContext) {
    let harness = harness();
    let (view, cx) = open(&harness, cx);
    click_line(cx, "code-0-new-12", Modifiers::none());
    cx.simulate_input("Draft");
    cx.simulate_keystrokes("shift-enter");
    click(cx, "pending-review-toggle");
    click(cx, "pending-discard");
    assert!(cx.update(|_, cx| view.read(cx).drafts(cx).is_empty()));
    assert!(calls(&harness, "addPullRequestReview(").is_empty());
}

#[gpui::test]
fn the_comments_list_hides_filtered_users_and_activity_is_raw_and_newest_first(
    cx: &mut TestAppContext,
) {
    let harness = harness();
    let (view, cx) = open(&harness, cx);
    assert_eq!(
        cx.update(|_, cx| view.read(cx).conversation_count()),
        Some(3)
    );
    cx.simulate_keystrokes("3");
    assert!(cx.debug_bounds("conversation-comment-IC1").is_some());
    assert!(cx.debug_bounds("conversation-comment-IC2").is_none());
    assert!(cx.debug_bounds("conversation-thread-T1").is_some());
    assert!(cx.debug_bounds("conversation-thread-T3").is_none());
    // Resolved threads start folded in the list too.
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.is_list_collapsed("T2") && !view.is_list_collapsed("T1"));
    });

    click(cx, "conversation-activity");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).conversation_view()),
        ConversationView::Activity
    );
    let order: Vec<String> = cx.update(|_, cx| {
        view.read(cx)
            .timeline()
            .into_iter()
            .map(|event| event.id)
            .collect()
    });
    assert_eq!(
        order,
        [
            "review-RV_1",
            "thread-T3",
            "thread-T1",
            "comment-IC2",
            "comment-IC1",
            "thread-T2",
            "commit-bbbbbbb2",
            "commit-aaaaaaa1"
        ]
    );
    assert!(cx.debug_bounds("activity-review-RV_1").is_some());
}

#[gpui::test]
fn a_general_comment_posts_and_go_to_thread_opens_the_diff(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "addComment(",
        r#"{"data":{"addComment":{"commentEdge":{"node":{"id":"IC9"}}}}}"#,
    );
    let (view, cx) = open(&harness, cx);
    cx.simulate_keystrokes("3");
    cx.update(|window, cx| {
        let input = view.read(cx).review.comment_input.clone();
        input.update(cx, |input, cx| input.focus(window, cx));
    });
    cx.simulate_input("Ship it");
    let before = calls(&harness, COMMENTS).len();
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    assert_eq!(
        calls(&harness, "addComment("),
        [json!({"input": {"subjectId": NODE, "body": "Ship it"}})]
    );
    assert_eq!(calls(&harness, COMMENTS).len(), before + 1);
    assert_eq!(
        input_value(&view, cx, |v| v.review.comment_input.clone()),
        ""
    );

    click(cx, "thread-goto-T1");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.centre, CentreTab::Files);
        assert_eq!(view.selected_thread(), Some("T1"));
    });
    assert!(cx.debug_bounds("inline-thread-T1").is_some());
}

#[gpui::test]
fn r_and_u_typed_into_a_text_box_only_type(cx: &mut TestAppContext) {
    let harness = harness();
    let (view, cx) = open(&harness, cx);
    click(cx, "inline-thread-T1");
    click(cx, "inline-thread-reply-T1");
    cx.simulate_input("ru");
    cx.run_until_parked();
    assert_eq!(
        input_value(&view, cx, |v| v.review.reply_input.clone()),
        "ru"
    );
    assert!(calls(&harness, "ResolveReviewThreadInput!").is_empty());
    assert!(calls(&harness, "UnresolveReviewThreadInput!").is_empty());
    assert!(!cx.update(|_, cx| view.read(cx).thread("T1").unwrap().is_resolved));
}

#[gpui::test]
fn base_side_lines_do_not_open_the_composer(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_get(
        "/pulls/7/files",
        review_deck_core::github::fake::json_response(
            &json!([{
                "filename": "src/a.rs", "status": "modified", "additions": 1, "deletions": 1,
                "changes": 2, "patch": "@@ -11,3 +11,3 @@\n a\n-x\n+b\n c"
            }])
            .to_string(),
        ),
    );
    let (view, cx) = open(&harness, cx);
    click_line(cx, "code-0-old-12", Modifiers::none());
    assert!(cx.update(|_, cx| view.read(cx).composer().is_none()));
    click_line(cx, "code-0-new-12", Modifiers::none());
    assert!(cx.update(|_, cx| view.read(cx).composer().is_some()));
}

#[gpui::test]
fn a_failed_unresolve_folds_the_thread_again(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql_response(
        "UnresolveReviewThreadInput!",
        200,
        r#"{"errors":[{"message":"no permission"}]}"#,
    );
    let (view, cx) = open(&harness, cx);
    assert!(cx.update(|_, cx| view.read(cx).is_inline_collapsed("T2")));
    cx.update(|_, cx| view.update(cx, |view, cx| view.set_thread_resolved("T2", false, cx)));
    cx.run_until_parked();
    assert_eq!(calls(&harness, "UnresolveReviewThreadInput!").len(), 1);
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.thread("T2").unwrap().is_resolved);
        assert!(view.is_inline_collapsed("T2"), "folded as before");
    });
}

#[gpui::test]
fn resolve_all_reloads_the_comments_once(cx: &mut TestAppContext) {
    let harness = harness();
    harness.fake.on_graphql(
        "ResolveReviewThreadInput!",
        r#"{"data":{"resolveReviewThread":{"thread":{"id":"T","isResolved":true}}}}"#,
    );
    // T3 is by a filtered user, so the list's Resolve all covers T1 only; add T4.
    let mut body = threads(false, vec![]);
    body["data"]["node"]["reviewThreads"]["nodes"]
        .as_array_mut()
        .unwrap()
        .push(thread(
            "T4",
            Some(13),
            false,
            vec![comment("C4", "dave", "Also", "2026-11-09T00:00:00Z")],
        ));
    harness.fake.on_graphql(COMMENTS, &body.to_string());
    let (_, _view, cx) = open_detail(&harness, cx);
    let before = calls(&harness, COMMENTS).len();
    cx.simulate_keystrokes("3");
    click(cx, "threads-resolve-all");
    let mut resolved: Vec<String> = calls(&harness, "ResolveReviewThreadInput!")
        .iter()
        .map(|v| v["input"]["threadId"].as_str().unwrap().to_owned())
        .collect();
    resolved.sort();
    assert_eq!(resolved, ["T1", "T4"]);
    assert_eq!(calls(&harness, COMMENTS).len(), before + 1, "one reload");
}
