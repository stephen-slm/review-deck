//! AI features driven through the window, with a core on `FakeTransport` and a fake
//! workspace standing in for `gh` and `codex`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui::{Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use review_deck_core::ai::{
    AiEvent, AiReviewResult, AiSummaryResult, CodeTourResult, ToolAvailability,
};

use super::ai_panels::{AiBackend, AiCallback, AiKind, AiMessage, StartRequest, WalkthroughView};
use super::detail_tests::{Harness, NODE, harness, open_detail, toasts};
use super::diff_model::Side;
use super::diff_pane::BlockAnchor;
use super::findings::{dismiss_key, review_digest};
use super::threads::{BlockKey, ReplyOrigin};
use super::view::{PrDetail, Section};
use crate::app::Root;
use crate::ui::toast::ToastKind;

#[derive(Default)]
struct FakeAi {
    review: Mutex<Option<String>>,
    tour: Mutex<Option<String>>,
    calls: Mutex<Vec<String>>,
    callbacks: Mutex<HashMap<AiKind, AiCallback>>,
}

impl FakeAi {
    fn with_review(text: &str) -> Arc<Self> {
        let fake = Self::default();
        *fake.review.lock().unwrap() = Some(text.to_owned());
        Arc::new(fake)
    }

    fn with_tour(self: Arc<Self>, tour: &str) -> Arc<Self> {
        *self.tour.lock().unwrap() = Some(tour.to_owned());
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// Fires an event through the callback the last start of `kind` gave.
    fn emit(&self, kind: AiKind, event: AiEvent) {
        (self.callbacks.lock().unwrap()[&kind])(event);
    }
}

impl AiBackend for FakeAi {
    fn cached_review(&self, _: &str) -> Option<AiReviewResult> {
        self.review
            .lock()
            .unwrap()
            .clone()
            .map(|review| AiReviewResult {
                review,
                cost: 0.,
                duration: 75.,
                created_at: "2026-12-01T10:00:00Z".into(),
            })
    }
    fn cached_summary(&self, _: &str) -> Option<AiSummaryResult> {
        None
    }
    fn cached_tour(&self, _: &str) -> Option<CodeTourResult> {
        self.tour
            .lock()
            .unwrap()
            .clone()
            .map(|tour| CodeTourResult {
                tour,
                cost: 0.,
                duration: 30.,
                comment_node_id: String::new(),
                created_at: "2026-12-01T10:00:00Z".into(),
            })
    }
    fn delete_review(&self, node: &str) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("delete_review {node}"));
        Ok(())
    }
    fn start(&self, kind: AiKind, r: &StartRequest, cb: AiCallback) -> Result<(), String> {
        self.calls.lock().unwrap().push(format!(
            "start {kind:?} {}/{}#{} {} {}",
            r.owner, r.repo, r.number, r.node_id, r.branch
        ));
        self.callbacks.lock().unwrap().insert(kind, cb);
        Ok(())
    }
    fn cancel(&self, kind: AiKind) {
        self.calls.lock().unwrap().push(format!("cancel {kind:?}"));
    }
    fn apply_title(&self, o: &str, r: &str, n: i64, title: &str) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("apply_title {o}/{r}#{n} {title}"));
        Ok(())
    }
    fn apply_description(&self, o: &str, r: &str, n: i64, body: &str) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("apply_description {o}/{r}#{n} {body}"));
        Ok(())
    }
    fn append_tour(&self, _: &str, _: &str, _: i64, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_tour_comment_id(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Line 12 is in the diff (`@@ -11,2 +11,3 @@`); line 40 is not.
const STRUCTURED: &str = r#"{
    "summary": "Adds **b** after a.",
    "cohorts": [{"name": "Core", "files": ["src/a.rs"], "summary": "The new line."}],
    "findings": [
        {"severity": "issue", "path": "src/a.rs", "start_line": 11, "end_line": 12,
         "title": "Off by one", "body": "Should be `c`.", "suggestion": "a\nc"},
        {"severity": "nitpick", "path": "src/a.rs", "start_line": 40, "end_line": 40,
         "title": "Naming", "body": "Rename it.", "suggestion": null}
    ]
}"#;

fn open<'a>(
    harness: &Harness,
    fake: Arc<FakeAi>,
    cx: &'a mut TestAppContext,
) -> (Entity<Root>, Entity<PrDetail>, &'a mut VisualTestContext) {
    let (root, view, cx) = open_detail(harness, cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_ai_environment(
                ToolAvailability {
                    gh: true,
                    codex: true,
                },
                Some("/tmp/app".into()),
                cx,
            );
            view.set_ai_backend(fake, cx);
        });
        view.read(cx).focus_handle(cx).focus(window);
    });
    cx.run_until_parked();
    (root, view, cx)
}

/// Switches between the Walkthrough (or AI) tab and Files, keeping the section.
fn fold_walkthrough(view: &Entity<PrDetail>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, |view, cx| view.toggle_walkthrough(cx)));
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let bounds = cx
        .debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
        .unwrap_or_else(|| panic!("{selector} is not rendered"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

/// Whether `selector` was ever drawn: GPUI keeps debug bounds across frames, so absence
/// is checked on the page's state instead.
fn rendered(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
fn findings_sit_at_their_line_or_under_the_file_header(cx: &mut TestAppContext) {
    let harness = harness();
    let (_, view, cx) = open(&harness, FakeAi::with_review(STRUCTURED), cx);
    fold_walkthrough(&view, cx);

    let layout = cx.update(|_, cx| view.read(cx).block_layout());
    let line = |line| BlockAnchor::Line {
        path: "src/a.rs".into(),
        side: Side::New,
        line,
    };
    assert_eq!(
        layout,
        [
            (BlockKey::Finding(0), line(12)),
            (BlockKey::Finding(1), line(40)),
        ]
    );
    let card = cx.debug_bounds("finding-0").expect("the issue renders");
    let line12 = cx.debug_bounds("code-0-new-12").unwrap();
    let line13 = cx.debug_bounds("code-0-new-13").unwrap();
    assert!(card.top() >= line12.bottom() && card.bottom() <= line13.top());
    let fallback = cx.debug_bounds("finding-1").expect("the nitpick renders");
    let line11 = cx.debug_bounds("code-0-new-11").unwrap();
    assert!(
        fallback.bottom() <= line11.top(),
        "not in the diff: under the header"
    );
    assert!(
        rendered(cx, "finding-suggestion-0"),
        "the suggestion as a mini diff"
    );

    // The AI filter, on the AI review tab, hides them.
    cx.simulate_keystrokes("4");
    click(cx, "findings-toggle");
    assert!(cx.update(|_, cx| view.read(cx).block_layout()).is_empty());
}

#[gpui::test]
fn add_to_review_stages_a_draft_with_a_suggestion_block(cx: &mut TestAppContext) {
    let harness = harness();
    let (root, view, cx) = open(&harness, FakeAi::with_review(STRUCTURED), cx);
    fold_walkthrough(&view, cx);

    click(cx, "finding-add-0");
    let drafts = cx.update(|_, cx| view.read(cx).drafts(cx));
    assert_eq!(drafts.len(), 1);
    let d = &drafts[0];
    assert_eq!(
        (d.path.as_str(), d.side, d.start_line, d.line),
        ("src/a.rs", Side::New, 11, 12)
    );
    assert_eq!(
        d.body,
        "**Off by one**\n\nShould be `c`.\n\n```suggestion\na\nc\n```"
    );
    assert!(toasts(&root, cx).contains(&("Added to pending review".into(), ToastKind::Success)));
    // The draft shows in the diff and the card says it was added.
    assert!(rendered(cx, "inline-draft-1"));
    // Line 40 is not in the diff, so the nitpick cannot become a comment.
    assert_eq!(
        cx.update(|_, cx| view.read(cx).finding_comment_range(1)),
        None
    );
    click(cx, "finding-add-1");
    assert_eq!(cx.update(|_, cx| view.read(cx).drafts(cx)).len(), 1);
}

#[gpui::test]
fn copy_prompt_puts_the_agent_prompt_on_the_clipboard(cx: &mut TestAppContext) {
    let harness = harness();
    let (_, view, cx) = open(&harness, FakeAi::with_review(STRUCTURED), cx);
    fold_walkthrough(&view, cx);

    click(cx, "finding-copy-0");
    let text = cx
        .update(|_, cx| cx.read_from_clipboard())
        .and_then(|item| item.text())
        .expect("copied");
    assert_eq!(
        text,
        "Verify each finding against the current code and only fix it if needed.\n\n\
         In `src/a.rs` around lines 11 - 12: Off by one\nSeverity: Potential issue\n\n\
         Should be `c`.\n\nSuggested replacement for lines 11 - 12:\n```\na\nc\n```\n"
    );
}

#[gpui::test]
fn dismissing_persists_for_that_review(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = FakeAi::with_review(STRUCTURED);
    let (_, view, cx) = open(&harness, fake.clone(), cx);
    fold_walkthrough(&view, cx);

    click(cx, "finding-dismiss-1");
    assert!(!cx.update(|_, cx| view.read(cx).block_layout()).contains(&(
        BlockKey::Finding(1),
        BlockAnchor::Line {
            path: "src/a.rs".into(),
            side: Side::New,
            line: 40
        }
    )));
    let stored = harness
        .core
        .settings()
        .get_setting(&dismiss_key(NODE))
        .unwrap()
        .expect("saved");
    let v: serde_json::Value = serde_json::from_str(&stored).unwrap();
    // Keyed on the review's text, so a regenerated review starts with none dismissed.
    assert_eq!(v["review"], review_digest(STRUCTURED));
    assert_eq!(v["keys"], serde_json::json!(["src/a.rs:40-40:Naming"]));
    assert!(v["savedAt"].as_i64().is_some());

    // Reloading the cached review (as a reopened page does) keeps it dismissed.
    cx.update(|_, cx| view.update(cx, |view, cx| view.set_ai_backend(fake, cx)));
    cx.run_until_parked();
    let shown: Vec<usize> = cx.update(|_, cx| {
        view.read(cx)
            .visible_findings()
            .into_iter()
            .map(|(i, _)| i)
            .collect()
    });
    assert_eq!(shown, [0]);
    cx.simulate_keystrokes("4");
    click(cx, "findings-restore");
    assert_eq!(cx.update(|_, cx| view.read(cx).visible_findings().len()), 2);
    assert!(
        harness
            .core
            .settings()
            .get_setting(&dismiss_key(NODE))
            .unwrap()
            .is_none()
    );

    // Old dismissals are pruned.
    harness
        .core
        .settings()
        .set_setting(
            "dismissed_findings:OLD",
            r#"{"review":"x","keys":["k"],"savedAt":1}"#,
        )
        .unwrap();
    super::findings::prune(&harness.core, chrono::Utc::now().timestamp(), 30 * 86400);
    assert!(
        harness
            .core
            .settings()
            .get_setting("dismissed_findings:OLD")
            .unwrap()
            .is_none()
    );
}

#[gpui::test]
fn generated_title_is_applied_with_j_k_and_enter(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = Arc::new(FakeAi::default());
    let (root, view, cx) = open(&harness, fake.clone(), cx);
    cx.simulate_keystrokes("shift-h");
    cx.run_until_parked();
    assert_eq!(fake.calls(), ["start Title acme/app#7 PR_1 feat-x"]);
    assert!(cx.update(|_, cx| view.read(cx).ai().title.running));
    fake.emit(AiKind::Title, AiEvent::TitleStarted { pr_number: 7 });
    cx.run_until_parked();
    assert!(rendered(cx, "ai-title-progress"));
    fake.emit(
        AiKind::Title,
        AiEvent::TitleResult {
            title: "PAY-1: Add b".into(),
        },
    );
    cx.run_until_parked();
    assert!(rendered(cx, "ai-title"));
    // j focuses Regenerate, Discard, then Apply; k steps back; Enter applies.
    cx.simulate_keystrokes("j j j j k j");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).ai().focused_action),
        Some(2)
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        fake.calls().last().map(String::as_str),
        Some("apply_title acme/app#7 PAY-1: Add b")
    );
    assert!(toasts(&root, cx).contains(&("PR title updated on GitHub".into(), ToastKind::Success)));
    assert!(cx.update(|_, cx| view.read(cx).ai().title.result.is_none()));
}

#[gpui::test]
fn generation_is_offered_only_with_a_clone_and_tools(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = Arc::new(FakeAi::default());
    let (_, view, cx) = open(&harness, fake.clone(), cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_ai_environment(
                ToolAvailability {
                    gh: true,
                    codex: false,
                },
                Some("/tmp/app".into()),
                cx,
            )
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-h shift-d shift-e");
    cx.run_until_parked();
    assert!(fake.calls().is_empty());
    assert!(!cx.update(|_, cx| view.read(cx).can_generate()));
    cx.simulate_keystrokes("4");
    assert!(rendered(cx, "ai-tool-gate"));
    assert!(rendered(cx, "install-codex"));
}

#[gpui::test]
fn structured_and_legacy_reviews_render_differently(cx: &mut TestAppContext) {
    let harness = harness();
    let (_, view, cx) = open(&harness, FakeAi::with_review(STRUCTURED), cx);
    // The Walkthrough tab has no AI walkthrough: the review lives on the AI review tab.
    assert!(!rendered(cx, "walkthrough-review"));
    assert!(!rendered(cx, "walkthrough-cohorts"));
    cx.simulate_keystrokes("4");
    assert!(rendered(cx, "ai-review-result"));
    assert!(rendered(cx, "findings-summary"));
    assert!(rendered(cx, "walkthrough-cohorts"));
    let counts = cx.debug_bounds("findings-summary").unwrap();
    let cohorts = cx.debug_bounds("walkthrough-cohorts").unwrap();
    let list = cx.debug_bounds("findings-list").unwrap();
    assert!(counts.bottom() <= cohorts.top() && cohorts.bottom() <= list.top());
    // A cohort's file opens the diff at it.
    click(cx, "cohort-file-0-0");
    assert_eq!(cx.update(|_, cx| view.read(cx).section()), Section::Files);
}

#[gpui::test]
fn legacy_markdown_review_renders_as_markdown(cx: &mut TestAppContext) {
    let harness = harness();
    let (_, view, cx) = open(
        &harness,
        FakeAi::with_review("## Summary\nAdds b.\n\n## Issues Found\n- None."),
        cx,
    );
    assert!(!rendered(cx, "walkthrough-markdown"));
    assert!(cx.update(|_, cx| view.read(cx).block_layout()).is_empty());
    cx.simulate_keystrokes("4");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).walkthrough_view()),
        WalkthroughView::Ai
    );
    assert!(rendered(cx, "ai-review-markdown"));
    assert!(rendered(cx, "ai-tour-idle"));
}

#[gpui::test]
fn stale_and_foreign_events_are_dropped(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = Arc::new(FakeAi::default());
    let (_, view, cx) = open(&harness, fake.clone(), cx);
    cx.update(|_, cx| view.update(cx, |view, cx| view.generate_review(cx)));
    cx.run_until_parked();
    assert_eq!(
        fake.calls(),
        ["delete_review PR_1", "start Review acme/app#7 PR_1 feat-x"]
    );
    let generation = cx.update(|_, cx| view.read(cx).ai().generation(AiKind::Review));
    let result = AiEvent::ReviewResult {
        review: STRUCTURED.into(),
        cost: 0.,
        duration_ms: 1000,
        created_at: "2026-12-03T00:00:00Z".into(),
    };
    let message = |node: &str, generation| AiMessage {
        node_id: node.into(),
        kind: AiKind::Review,
        generation,
        event: result.clone(),
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_ai_event(message("PR_OTHER", generation), cx);
            view.apply_ai_event(message(NODE, generation - 1), cx);
        })
    });
    assert!(cx.update(|_, cx| view.read(cx).ai().review.result.is_none()));
    assert!(cx.update(|_, cx| view.read(cx).ai().review.running));

    // Cancelled: the spinner stops, then the run's own "cancelled" error shows as the
    // failure, as the web page showed it.
    cx.update(|_, cx| view.update(cx, |view, cx| view.cancel_ai(AiKind::Review, cx)));
    assert_eq!(
        fake.calls().last().map(String::as_str),
        Some("cancel Review")
    );
    assert!(!cx.update(|_, cx| view.read(cx).ai().review.running));
    fake.emit(
        AiKind::Review,
        AiEvent::ReviewError {
            error: "cancelled".into(),
        },
    );
    cx.run_until_parked();
    let review = cx.update(|_, cx| view.read(cx).ai().review.clone());
    assert!(!review.running && review.result.is_none());
    assert_eq!(review.error.as_deref(), Some("cancelled"));
    cx.simulate_keystrokes("4");
    assert!(rendered(cx, "ai-review-retry"));

    // A start since then drops the old run's late events.
    cx.update(|_, cx| view.update(cx, |view, cx| view.generate_review(cx)));
    cx.run_until_parked();
    let stale = generation;
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.apply_ai_event(
                AiMessage {
                    node_id: NODE.into(),
                    kind: AiKind::Review,
                    generation: stale,
                    event: AiEvent::ReviewError {
                        error: "cancelled".into(),
                    },
                },
                cx,
            )
        })
    });
    let review = cx.update(|_, cx| view.read(cx).ai().review.clone());
    assert!(review.running && review.error.is_none());

    // A current start's result lands, through the real callback.
    fake.emit(AiKind::Review, result);
    cx.run_until_parked();
    assert_eq!(cx.update(|_, cx| view.read(cx).visible_findings().len()), 2);
}

/// A tour of `steps` steps over `src/a.rs` lines `start..=end`.
fn tour_json(steps: usize, start: u32, end: u32) -> String {
    let steps: Vec<_> = (0..steps)
        .map(|i| {
            serde_json::json!({
                "title": format!("Step {i}"),
                "description": "Look here.",
                "file": "src/a.rs",
                "startLine": start,
                "endLine": end,
            })
        })
        .collect();
    serde_json::json!({"title": "Tour", "summary": "Overview.", "steps": steps}).to_string()
}

#[gpui::test]
fn expanding_a_step_in_a_shrunken_file_does_not_panic(cx: &mut TestAppContext) {
    let harness = harness();
    // The head now has 3 lines, fewer than the patch's `+11,3`.
    harness.fake.on_get(
        "/contents/",
        review_deck_core::github::fake::json_response("x\ny\nz\n"),
    );
    let fake = FakeAi::with_review(STRUCTURED).with_tour(&tour_json(1, 11, 13));
    let (_, view, cx) = open(&harness, fake, cx);
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    assert!(rendered(cx, "tour-step-snippet-0"));
    for how in [
        super::tour_snippet::StepExpand::Up,
        super::tour_snippet::StepExpand::Down,
        super::tour_snippet::StepExpand::All,
        super::tour_snippet::StepExpand::Trailing,
    ] {
        cx.update(|_, cx| view.update(cx, |view, cx| view.expand_step(0, how, cx)));
        cx.run_until_parked();
    }
    assert!(cx.update(|_, cx| view.read(cx).ai().step_content.contains_key("src/a.rs")));
    // Reloaded files drop the content, so it is fetched again for the new head.
    cx.update(|_, cx| view.update(cx, |view, _| view.reset_step_snippets()));
    assert!(cx.update(|_, cx| view.read(cx).ai().step_content.is_empty()));
}

#[gpui::test]
fn sidebar_step_scrolls_its_own_row_to_the_top(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = FakeAi::with_review(STRUCTURED).with_tour(&tour_json(8, 11, 13));
    let (_, view, cx) = open(&harness, fake, cx);
    cx.simulate_keystrokes("4");
    cx.run_until_parked();

    for (step, selector) in [(0, "tour-step-0"), (3, "tour-step-3")] {
        let row = cx.update(|_, cx| view.read(cx).tour_step_row(step));
        let item = cx.update(|_, cx| view.read(cx).walkthrough_scroll.bounds_for_item(row));
        assert_eq!(item, cx.debug_bounds(selector), "row {row} is step {step}");
    }
    click(cx, "tour-sidebar-step-3");
    cx.run_until_parked();
    let viewport = cx.update(|_, cx| view.read(cx).walkthrough_scroll.bounds());
    let step = cx.debug_bounds("tour-step-3").unwrap();
    assert!(
        (step.top() - viewport.top()).abs() < gpui::px(1.),
        "step 3 at {:?}, viewport at {:?}",
        step.top(),
        viewport.top()
    );
}

#[gpui::test]
fn ai_keys_do_nothing_while_the_walkthrough_is_folded(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = Arc::new(FakeAi::default());
    let (_, view, cx) = open(&harness, fake.clone(), cx);
    cx.simulate_keystrokes("shift-h");
    cx.run_until_parked();
    fake.emit(
        AiKind::Title,
        AiEvent::TitleResult {
            title: "PAY-1: Add b".into(),
        },
    );
    cx.run_until_parked();
    fold_walkthrough(&view, cx);
    cx.simulate_keystrokes("j j j enter");
    cx.run_until_parked();
    assert!(
        !fake.calls().iter().any(|c| c.starts_with("apply_title")),
        "{:?}",
        fake.calls()
    );
    assert_eq!(cx.update(|_, cx| view.read(cx).ai().focused_action), None);
    assert!(cx.update(|_, cx| view.read(cx).ai().title.result.is_some()));
}

#[gpui::test]
fn removing_a_findings_draft_lets_it_be_added_again(cx: &mut TestAppContext) {
    let harness = harness();
    let (_, view, cx) = open(&harness, FakeAi::with_review(STRUCTURED), cx);
    fold_walkthrough(&view, cx);

    click(cx, "finding-add-0");
    assert!(cx.update(|_, cx| view.read(cx).finding_added(0, cx)));
    click(cx, "finding-add-0");
    assert_eq!(
        cx.update(|_, cx| view.read(cx).drafts(cx)).len(),
        1,
        "added once"
    );
    let id = cx.update(|_, cx| view.read(cx).drafts(cx)[0].id);
    cx.update(|_, cx| view.update(cx, |view, cx| view.remove_draft(id, cx)));
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| view.read(cx).finding_added(0, cx)));
    click(cx, "finding-add-0");
    assert_eq!(cx.update(|_, cx| view.read(cx).drafts(cx)).len(), 1);
    assert!(cx.update(|_, cx| view.read(cx).finding_added(0, cx)));
}

#[gpui::test]
fn enter_on_the_ai_tab_starts_the_tour_once_the_review_is_done(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = FakeAi::with_review(STRUCTURED);
    let (_, view, cx) = open(&harness, fake.clone(), cx);
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| view.read(cx).ai_enter_target()),
        Some(AiKind::Tour)
    );
    assert!(rendered(cx, "ai-enter-tour"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(fake.calls(), ["start Tour acme/app#7 PR_1 feat-x"]);
    assert!(cx.update(|_, cx| view.read(cx).ai().tour.running));
}

#[gpui::test]
fn a_diff_comment_after_a_tour_comment_opens_in_the_diff(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = FakeAi::with_review(STRUCTURED).with_tour(&tour_json(1, 11, 13));
    let (_, view, cx) = open(&harness, fake, cx);
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    let in_diff = |view: &Entity<PrDetail>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| view.read(cx).block_layout())
            .iter()
            .any(|(key, _)| *key == BlockKey::Composer)
    };

    click(cx, "tour-step-comment-0-12");
    assert!(cx.update(|_, cx| view.read(cx).composer_in_tour()));
    assert!(!in_diff(&view, cx), "the tour shows the form, not the diff");

    // Cancelled, then opened from the diff on the same line: it is the diff's.
    cx.update(|window, cx| view.update(cx, |view, cx| view.close_composer(window, cx)));
    assert!(cx.update(|_, cx| view.read(cx).ai().tour_composer.is_none()));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_composer("src/a.rs".into(), Side::New, 12, 12, window, cx)
        })
    });
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| view.read(cx).composer_in_tour()));
    assert!(in_diff(&view, cx));

    // Opened from the tour while the diff's form is open: it moves to the tour.
    click(cx, "tour-step-comment-0-12");
    assert!(cx.update(|_, cx| view.read(cx).composer_in_tour()));
    assert!(!in_diff(&view, cx));
}

#[gpui::test]
fn a_reply_opened_in_the_tour_stays_in_the_tour(cx: &mut TestAppContext) {
    let harness = harness();
    super::review_tests::with_threads(&harness);
    let fake = FakeAi::with_review(STRUCTURED).with_tour(&tour_json(1, 11, 13));
    let (_, view, cx) = open(&harness, fake, cx);
    cx.simulate_keystrokes("4");
    cx.run_until_parked();
    // The snippet draws T1 (head line 12) from the page's own render.
    assert!(rendered(cx, "tour-step-snippet-0"));
    assert!(rendered(cx, "inline-thread-T1"));

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.toggle_reply("T1", ReplyOrigin::Tour, window, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| view.read(cx).reply_target()),
        Some(("T1".into(), ReplyOrigin::Tour)),
        "open under the tour only: the diff's T1 keeps its box closed"
    );
}

#[gpui::test]
fn key_7_opens_the_code_tour_and_enter_starts_it(cx: &mut TestAppContext) {
    let harness = harness();
    // No review yet: on key 6 Enter would start the review; on key 7 it is the tour.
    let fake = Arc::new(FakeAi::default());
    let (_, view, cx) = open(&harness, fake.clone(), cx);
    cx.simulate_keystrokes("7");
    cx.run_until_parked();
    cx.update(|_, cx| {
        let v = view.read(cx);
        assert_eq!(v.section(), Section::Ai);
        assert_eq!(v.walkthrough_view(), WalkthroughView::Ai);
        assert!(v.ai().tour_focus);
        assert_eq!(v.ai_enter_target(), Some(AiKind::Tour));
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(fake.calls(), ["start Tour acme/app#7 PR_1 feat-x"]);

    // Key 6 is the review again.
    cx.simulate_keystrokes("4");
    assert!(!cx.update(|_, cx| view.read(cx).ai().tour_focus));
    assert_eq!(
        cx.update(|_, cx| view.read(cx).ai_enter_target()),
        Some(AiKind::Review)
    );
}

fn no_overlap(cx: &mut VisualTestContext, selectors: &[&'static str]) {
    let bounds: Vec<_> = selectors
        .iter()
        .map(|s| {
            cx.debug_bounds(s)
                .unwrap_or_else(|| panic!("{s} is not rendered"))
        })
        .collect();
    for (i, a) in bounds.iter().enumerate() {
        for (j, b) in bounds.iter().enumerate().skip(i + 1) {
            assert!(
                !a.intersects(b),
                "{} {a:?} overlaps {} {b:?}",
                selectors[i],
                selectors[j]
            );
        }
    }
}

#[gpui::test]
fn a_narrow_column_wraps_the_ai_buttons_instead_of_overlapping(cx: &mut TestAppContext) {
    let harness = harness();
    let (_, _view, cx) = open(&harness, Arc::new(FakeAi::default()), cx);
    for width in [1400., 760.] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(800.)));
        cx.run_until_parked();
        let tabs = [
            "centre-walkthrough",
            "centre-ai",
            "centre-files",
            "centre-conversation",
        ];
        no_overlap(cx, &tabs);
        let strip = cx.debug_bounds("centre-tabs").unwrap();
        for tab in tabs {
            assert!(
                cx.debug_bounds(tab).unwrap().size.height < gpui::px(40.),
                "{tab} keeps one line at {width}"
            );
        }
        let buttons = [
            "ai-generate-summary",
            "ai-generate-title",
            "ai-generate-description",
        ];
        no_overlap(cx, &buttons);
        for button in buttons {
            let b = cx.debug_bounds(button).unwrap();
            assert!(b.top() >= strip.bottom(), "{button} sits under the tabs");
            assert!(b.size.height < gpui::px(30.), "{button} keeps one line");
        }
    }
    // The review is generated from the AI review tab, not the Walkthrough's row.
    assert!(!rendered(cx, "ai-generate-review"));
    assert!(!rendered(cx, "walkthrough-review-cta"));
}

#[gpui::test]
fn the_centre_tabs_fill_the_column_and_follow_the_number_keys(cx: &mut TestAppContext) {
    use super::view::CentreTab;
    let harness = harness();
    let (_, view, cx) = open(&harness, FakeAi::with_review(STRUCTURED), cx);
    let at = |view: &Entity<PrDetail>, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let v = view.read(cx);
            (v.centre(), v.section())
        })
    };
    assert_eq!(
        at(&view, cx),
        (CentreTab::Walkthrough, Section::Description)
    );
    let viewport = cx.update(|window, _| window.viewport_size());
    let body = cx.debug_bounds("detail-walkthrough").unwrap();
    assert!(
        body.bottom() > viewport.height - gpui::px(40.),
        "the walkthrough fills the column: {body:?} in {viewport:?}"
    );

    // The tabs sit in key order: Walkthrough, Files, Conversation, AI review.
    let lefts: Vec<_> = [
        "centre-walkthrough",
        "centre-files",
        "centre-conversation",
        "centre-ai",
    ]
    .map(|id| cx.debug_bounds(id).unwrap().left())
    .to_vec();
    assert!(lefts.windows(2).all(|w| w[0] < w[1]), "{lefts:?}");
    // l walks them in the same order, then the rail.
    for section in [
        Section::Files,
        Section::Conversation,
        Section::Ai,
        Section::Checks,
        Section::Commits,
        Section::Description,
    ] {
        cx.simulate_keystrokes("l");
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| view.read(cx).section()), section);
    }

    for (key, tab, section) in [
        ("2", CentreTab::Files, Section::Files),
        ("4", CentreTab::Ai, Section::Ai),
        ("3", CentreTab::Conversation, Section::Conversation),
        ("7", CentreTab::Ai, Section::Ai),
        ("8", CentreTab::Conversation, Section::Conversation),
        ("1", CentreTab::Walkthrough, Section::Description),
    ] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_eq!(at(&view, cx), (tab, section), "key {key}");
    }
    // 5 and 6 focus the rail and leave the tab.
    cx.simulate_keystrokes("5");
    assert_eq!(at(&view, cx), (CentreTab::Walkthrough, Section::Checks));
    cx.simulate_keystrokes("6");
    assert_eq!(at(&view, cx), (CentreTab::Walkthrough, Section::Commits));

    click(cx, "centre-files");
    assert_eq!(at(&view, cx), (CentreTab::Files, Section::Files));
    let pane = cx.debug_bounds("code-0-new-12").expect("the diff shows");
    assert!(pane.top() > cx.debug_bounds("centre-tabs").unwrap().bottom());
    click(cx, "centre-conversation");
    assert_eq!(
        at(&view, cx),
        (CentreTab::Conversation, Section::Conversation)
    );
    click(cx, "centre-ai");
    assert_eq!(at(&view, cx), (CentreTab::Ai, Section::Ai));
    assert_eq!(
        cx.update(|_, cx| view.read(cx).walkthrough_view()),
        WalkthroughView::Ai
    );

    // A cohort's file, on the AI review tab, switches to Files at that file; its findings
    // are inline there.
    click(cx, "cohort-file-0-0");
    assert_eq!(at(&view, cx), (CentreTab::Files, Section::Files));
    assert!(
        cx.update(|_, cx| view.read(cx).block_layout())
            .iter()
            .any(|(key, _)| *key == BlockKey::Finding(0))
    );
}

#[gpui::test]
fn generating_or_deleting_a_review_refreshes_the_lists(cx: &mut TestAppContext) {
    let harness = harness();
    let fake = Arc::new(FakeAi::default());
    let (root, view, cx) = open(&harness, fake.clone(), cx);
    let state = cx.update(|_, cx| root.read(cx).state().clone());
    let revision =
        |cx: &mut VisualTestContext| cx.update(|_, cx| state.read(cx).ai_reviews_revision);
    let before = revision(cx);

    // Starting deletes the cached review; the result saves the new one.
    cx.update(|_, cx| view.update(cx, |view, cx| view.generate_review(cx)));
    cx.run_until_parked();
    let started = revision(cx);
    assert!(started > before);
    fake.emit(
        AiKind::Review,
        AiEvent::ReviewResult {
            review: STRUCTURED.into(),
            cost: 0.,
            duration_ms: 1000,
            created_at: "2026-12-03T00:00:00Z".into(),
        },
    );
    cx.run_until_parked();
    let generated = revision(cx);
    assert!(generated > started);

    cx.update(|_, cx| view.update(cx, |view, cx| view.delete_review(cx)));
    cx.run_until_parked();
    assert!(revision(cx) > generated);
}
