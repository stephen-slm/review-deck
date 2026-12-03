//! The detail page's actions: approve, request changes, merge, ready for review, checkout,
//! terminal, copy and open (`Detail*Button.tsx` and `PRDetailPage.tsx`'s handlers).
//!
//! Buttons disable while their request runs. Successes and failures toast, and errors also
//! stay under the button, as the web buttons showed them. A success updates the PR in place
//! at once (the approve button turns "Approved", a label appears) and then refreshes.

use gpui::{ClipboardItem, Context, Window};
use review_deck_core::github::models::{PullRequest, Review};
use review_deck_core::services::clipboard::format_single_pr;
use review_deck_core::time::GoTime;

use super::view::{PrDetail, Section, merge_blocker, viewer_approved};
use crate::prs::ListKey;
use crate::ui::toast::ToastKind;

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
            move |core| {
                core.pull_requests()
                    .approve_pr(&node_id, "")
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.actions.approving = false;
                match result {
                    Ok(()) => {
                        this.actions.approved = true;
                        this.update_pr(|pr| {
                            pr.reviews.push(Review {
                                author: viewer,
                                state: "APPROVED".into(),
                                submitted_at: GoTime::now(),
                                ..Default::default()
                            })
                        });
                        this.toast(format!("Approved #{}", pr.number), ToastKind::Success, cx);
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.toast(format!("Approve failed: {error}"), ToastKind::Error, cx);
                        this.actions.approve_error = Some(error);
                    }
                }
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
            move |core| {
                core.pull_requests()
                    .request_changes_pr(&node_id, &body)
                    .map_err(|e| e.to_string())
            },
            move |this, result, window, cx| {
                this.actions.requesting_changes = false;
                match result {
                    Ok(()) => {
                        this.mark_request_input_for_clearing();
                        if this.overlay == Some(super::view::Overlay::RequestChanges) {
                            this.close_overlay(window, cx);
                        }
                        this.toast(
                            format!("Requested changes on #{}", pr.number),
                            ToastKind::Success,
                            cx,
                        );
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.toast(
                            format!("Request changes failed: {error}"),
                            ToastKind::Error,
                            cx,
                        );
                        this.actions.request_error = Some(error);
                    }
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
            move |core| {
                core.pull_requests()
                    .merge_pr(&node_id, "SQUASH")
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.actions.merging = false;
                match result {
                    Ok(outcome) => {
                        let message = if outcome == "enqueued" {
                            format!("#{} added to the merge queue", pr.number)
                        } else {
                            format!("Merged #{}", pr.number)
                        };
                        this.actions.merge_result = Some(outcome);
                        this.toast(message, ToastKind::Success, cx);
                        this.state.update(cx, |state, cx| state.go_back(cx));
                    }
                    Err(error) => {
                        this.toast(format!("Merge failed: {error}"), ToastKind::Error, cx);
                        this.actions.merge_error = Some(error);
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `MarkReadyForReview(prNodeId)`.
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
            move |core| {
                core.pull_requests()
                    .mark_ready_for_review(&node_id)
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.actions.marking_ready = false;
                match result {
                    Ok(()) => {
                        this.update_pr(|pr| pr.is_draft = false);
                        this.toast(
                            format!("#{} is ready for review", pr.number),
                            ToastKind::Success,
                            cx,
                        );
                        this.refresh(cx);
                    }
                    Err(error) => {
                        this.toast(
                            format!("Ready for review failed: {error}"),
                            ToastKind::Error,
                            cx,
                        );
                        this.actions.ready_error = Some(error);
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `CheckoutPR(owner, repo, number)` in the tracked clone.
    pub fn checkout(&mut self, cx: &mut Context<Self>) {
        let (Some(workspace), Some(pr)) = (self.workspace.clone(), self.pr.clone()) else {
            return;
        };
        if self.checking_out || self.local_path.is_none() {
            return;
        }
        self.checking_out = true;
        self.spawn_action(
            move |_| {
                workspace
                    .checkout_pr(&pr.repo_owner, &pr.repo_name, pr.number)
                    .map(|()| pr.head_ref.clone())
                    .map_err(|e| e.to_string())
            },
            |this, result, cx| {
                this.checking_out = false;
                match result {
                    Ok(branch) => {
                        this.toast(format!("Checked out {branch}"), ToastKind::Success, cx);
                        this.current_branch = Some(branch);
                    }
                    Err(error) => this.toast(error, ToastKind::Error, cx),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `OpenTerminal(owner, repo)` at the tracked clone.
    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        let (Some(workspace), Some(pr)) = (self.workspace.clone(), self.pr.clone()) else {
            return;
        };
        self.spawn_action(
            move |_| {
                workspace
                    .open_terminal(&pr.repo_owner, &pr.repo_name)
                    .map_err(|e| e.to_string())
            },
            |this, result, cx| {
                if let Err(error) = result {
                    this.toast(error, ToastKind::Error, cx);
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
