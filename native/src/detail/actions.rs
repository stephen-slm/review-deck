//! The detail page's actions: approve, request changes, merge, ready for review, checkout,
//! terminal, copy and open (`Detail*Button.tsx` and `PRDetailPage.tsx`'s handlers).
//!
//! Buttons disable while their request runs. As on the web page, approve, request changes,
//! ready for review and merge show their errors inline; checkout and terminal toast.
//! The palette uses the same handlers for the same feedback.

use gpui::{ClipboardItem, Context, Window};
use review_deck_core::github::models::{PullRequest, Review};
use review_deck_core::services::clipboard::format_single_pr;
use review_deck_core::time::GoTime;

use super::view::{PrDetail, Section, merge_blocker, viewer_approved};
use crate::prs::{CHECK_MERGE, ListKey, observed_merge, outcome_unknown, unconfirmed_message};
use crate::ui::toast::ToastKind;

/// How long an armed Close button waits for the confirming click.
const CLOSE_ARM_SECONDS: u64 = 4;

impl PrDetail {
    fn open_pr(&self) -> Option<&PullRequest> {
        self.pr.as_deref().filter(|pr| pr.state == "OPEN")
    }

    /// Whether Approve does anything: open, not the viewer's, not already approved.
    pub fn can_approve(&self, cx: &gpui::App) -> bool {
        let Some(pr) = self.open_pr() else {
            return false;
        };
        !self.is_own_pr(cx)
            && !self.actions.approved
            && !viewer_approved(&pr.reviews, self.viewer_login(cx))
            && !self.actions.approving
    }

    /// `approvePR(prNodeId)`; the detail button sends no body.
    pub fn approve(&mut self, cx: &mut Context<Self>) {
        if !self.can_approve(cx) {
            return;
        }
        let Some(pr) = self.pr.clone() else {
            return;
        };
        self.actions.approving = true;
        self.actions.approve_error = None;
        let viewer = self.viewer_login(cx).to_owned();
        let node_id = pr.node_id.clone();
        self.spawn_action(
            move |core| core.pull_requests().approve_pr(&node_id, ""),
            move |this, result, cx| {
                if let Err(error) = result {
                    if outcome_unknown(&error) {
                        this.reconcile_after_refresh(
                            move |this, refreshed, _| {
                                this.actions.approving = false;
                                let approved = this
                                    .pr
                                    .as_ref()
                                    .is_some_and(|pr| viewer_approved(&pr.reviews, &viewer));
                                if !refreshed || !approved {
                                    this.actions.approve_error = Some(unconfirmed_message(
                                        "approval",
                                        &error,
                                        refreshed,
                                        "Check the reviews on GitHub before approving again.",
                                    ));
                                }
                            },
                            cx,
                        );
                    } else {
                        this.actions.approving = false;
                        this.actions.approve_error = Some(error.to_string());
                    }
                    return;
                }
                this.actions.approving = false;
                this.actions.approved = true;
                this.update_pr(|pr| {
                    pr.reviews.push(Review {
                        author: viewer,
                        state: "APPROVED".into(),
                        submitted_at: GoTime::now(),
                        ..Default::default()
                    })
                });
                this.refresh(cx);
            },
            cx,
        );
        cx.notify();
    }

    /// `requestChangesPR(prNodeId, body.trim())`; an empty body does nothing.
    pub fn submit_request_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.actions.requesting_changes {
            return;
        }
        let body = self.request_input.read(cx).value().trim().to_owned();
        let Some(pr) = self.open_pr().cloned() else {
            return;
        };
        if body.is_empty() || self.is_own_pr(cx) {
            return;
        }
        self.actions.requesting_changes = true;
        self.actions.request_error = None;
        let node_id = pr.node_id.clone();
        self.spawn_action_in(
            move |core| core.pull_requests().request_changes_pr(&node_id, &body),
            move |this, result, window, cx| match result {
                Ok(()) => {
                    this.actions.requesting_changes = false;
                    this.mark_request_input_for_clearing();
                    if this.overlay == Some(super::view::Overlay::RequestChanges) {
                        this.close_overlay(window, cx);
                    }
                    this.refresh(cx);
                }
                Err(error) if outcome_unknown(&error) => {
                    this.reconcile_after_refresh(
                        move |this, refreshed, _| {
                            this.actions.requesting_changes = false;
                            this.actions.request_error = Some(unconfirmed_message(
                                "the review submission",
                                &error,
                                refreshed,
                                "Check the reviews on GitHub before submitting again.",
                            ));
                        },
                        cx,
                    );
                }
                Err(error) => {
                    this.actions.requesting_changes = false;
                    this.actions.request_error = Some(error.to_string());
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Queued already, from GitHub or a merge made here.
    pub fn in_merge_queue(&self) -> bool {
        self.pr.as_ref().is_some_and(|pr| pr.is_in_merge_queue)
            || self.actions.merge_result.as_deref() == Some("enqueued")
    }

    pub fn can_merge(&self) -> bool {
        self.open_pr().is_some_and(|pr| merge_blocker(pr).is_none())
            && !self.actions.merging
            && !self.in_merge_queue()
    }

    /// `mergePR(prNodeId, "SQUASH")`, as `DetailMergeButton` always squashed: merged, or enqueued when the repo uses a merge queue.
    /// Afterwards the page goes back, as `onMerged` did.
    pub fn merge(&mut self, cx: &mut Context<Self>) {
        if !self.can_merge() {
            return;
        }
        let Some(pr) = self.pr.clone() else {
            return;
        };
        self.actions.merging = true;
        self.actions.merge_error = None;
        self.overlay = None;
        let node_id = pr.node_id.clone();
        self.spawn_action(
            move |core| core.pull_requests().merge_pr(&node_id, "SQUASH"),
            move |this, result, cx| match result {
                Ok(outcome) => this.finish_merge(outcome, cx),
                Err(error) if outcome_unknown(&error) => {
                    this.reconcile_after_refresh(
                        move |this, refreshed, cx| {
                            let outcome = this
                                .pr
                                .as_deref()
                                .filter(|_| refreshed)
                                .and_then(observed_merge);
                            if let Some(outcome) = outcome {
                                this.finish_merge(outcome.to_owned(), cx);
                            } else {
                                this.actions.merging = false;
                                this.actions.merge_error = Some(unconfirmed_message(
                                    "the merge",
                                    &error,
                                    refreshed,
                                    CHECK_MERGE,
                                ));
                            }
                        },
                        cx,
                    );
                }
                Err(error) => {
                    this.actions.merging = false;
                    this.actions.merge_error = Some(error.to_string());
                }
            },
            cx,
        );
        cx.notify();
    }

    fn finish_merge(&mut self, outcome: String, cx: &mut Context<Self>) {
        self.actions.merging = false;
        self.actions.merge_result = Some(outcome);
        self.state.update(cx, |state, cx| state.go_back(cx));
    }

    /// Mark Ready for Review; errors appear under the button from either surface.
    pub fn mark_ready(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = self.open_pr().filter(|pr| pr.is_draft).cloned() else {
            return;
        };
        if self.actions.marking_ready {
            return;
        }
        self.actions.marking_ready = true;
        self.actions.ready_error = None;
        let node_id = pr.node_id.clone();
        self.spawn_action(
            move |core| core.pull_requests().mark_ready_for_review(&node_id),
            move |this, result, cx| {
                this.actions.marking_ready = false;
                match result {
                    Ok(()) => {
                        this.update_pr(|pr| pr.is_draft = false);
                        this.refresh(cx);
                    }
                    Err(error) => this.actions.ready_error = Some(error.to_string()),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Close on the rail: the first click arms the button, the second closes the PR. An
    /// armed button disarms by itself after a few seconds.
    pub fn close_pr(&mut self, cx: &mut Context<Self>) {
        if self.open_pr().is_none() || self.actions.closing {
            return;
        }
        if !self.actions.close_armed {
            self.actions.close_armed = true;
            self.actions.close_error = None;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(CLOSE_ARM_SECONDS))
                    .await;
                this.update(cx, |this, cx| {
                    if this.actions.close_armed && !this.actions.closing {
                        this.actions.close_armed = false;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
            cx.notify();
            return;
        }
        self.run_close(false, cx);
    }

    /// The palette's "Close Pull Request": choosing the command is the confirmation, and
    /// the outcome is a toast, as nothing on the page shows it.
    pub fn close_pr_from_palette(&mut self, cx: &mut Context<Self>) {
        self.run_close(true, cx);
    }

    fn run_close(&mut self, toast: bool, cx: &mut Context<Self>) {
        let Some(pr) = self.open_pr().cloned() else {
            return;
        };
        if self.actions.closing {
            return;
        }
        self.actions.closing = true;
        self.actions.close_error = None;
        let node_id = pr.node_id.clone();
        let number = pr.number;
        self.spawn_action(
            move |core| core.pull_requests().close_pr(&node_id),
            move |this, result, cx| {
                this.actions.closing = false;
                this.actions.close_armed = false;
                match result {
                    Ok(()) => {
                        if toast {
                            this.toast(format!("Closed #{number}"), ToastKind::Success, cx);
                        }
                        this.update_pr(|pr| pr.state = "CLOSED".into());
                        this.refresh(cx);
                    }
                    Err(error) => {
                        if toast {
                            this.toast(error.to_string(), ToastKind::Error, cx);
                        } else {
                            this.actions.close_error = Some(error.to_string());
                        }
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Check out the PR in the tracked clone and reload its actual current branch.
    pub fn checkout(&mut self, cx: &mut Context<Self>) {
        let (Some(workspace), Some(pr)) = (self.workspace.clone(), self.pr.clone()) else {
            return;
        };
        if self.checking_out || self.local_path.is_none() {
            return;
        }
        self.checking_out = true;
        let number = pr.number;
        self.spawn_action(
            move |_| workspace.checkout_pr(&pr.repo_owner, &pr.repo_name, number),
            move |this, result, cx| {
                this.checking_out = false;
                match result {
                    Ok(()) => {
                        this.current_branch = None;
                        this.load_current_branch(cx);
                        this.toast(format!("Checked out #{number}"), ToastKind::Success, cx);
                    }
                    Err(error) => this.toast(error.to_string(), ToastKind::Error, cx),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// Open a terminal at the tracked clone; an error toasts.
    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        let (Some(workspace), Some(pr)) = (self.workspace.clone(), self.pr.clone()) else {
            return;
        };
        self.spawn_action(
            move |_| workspace.open_terminal(&pr.repo_owner, &pr.repo_name),
            |this, result, cx| {
                if let Err(error) = result {
                    this.toast(error.to_string(), ToastKind::Error, cx);
                }
            },
            cx,
        );
    }

    /// `o`: the selected check or commit in Checks and Commits, otherwise the PR. In
    /// Conversation `o` still opens the PR and Enter opens the comment, as on the Comments tab.
    pub fn open_in_github(&mut self, cx: &mut Context<Self>) {
        let row_url = (self.section != Section::Conversation)
            .then(|| self.selected_url())
            .flatten();
        if let Some(url) = row_url {
            cx.open_url(&url);
        } else if let Some(pr) = &self.pr {
            cx.open_url(&pr.url);
        }
    }

    /// `c`: `formatSinglePR` with the open lists as stack context.
    pub fn copy_pr(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = &self.pr else {
            return;
        };
        let context: Vec<PullRequest> = {
            let prs = &self.state.read(cx).prs;
            [
                ListKey::MyPrs,
                ListKey::ReviewRequests,
                ListKey::DirectReviewRequests,
                ListKey::ReviewedByMe,
            ]
            .iter()
            .flat_map(|key| prs.items(*key).iter().cloned())
            .collect()
        };
        let text = format_single_pr(pr, &self.settings.thresholds, Some(&context));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.toast("Copied PR to clipboard", ToastKind::Success, cx);
    }

    /// Copies a branch name from the header.
    pub fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.toast(format!("Copied {text}"), ToastKind::Success, cx);
    }
}
