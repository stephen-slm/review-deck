//! The detail page's actions: approve, request changes, merge, ready for review, checkout,
//! terminal, copy and open (`Detail*Button.tsx` and `PRDetailPage.tsx`'s handlers).
//!
//! Buttons disable while their request runs. As on the web page, approve, request changes,
//! ready for review and merge show their errors under the button and never toast; checkout
//! and terminal toast (`handleCheckout`, `handleOpenTerminal`), except from the palette,
//! which swallowed their errors. A success updates the PR in place at once (the approve
//! button turns "Approved", a label appears) and then refreshes.

use gpui::{ClipboardItem, Context, Window};
use review_deck_core::github::models::{PullRequest, Review};
use review_deck_core::services::clipboard::format_single_pr;
use review_deck_core::time::GoTime;

use super::view::{PrDetail, Section, merge_blocker, viewer_approved};
use crate::prs::ListKey;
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
                        this.refresh(cx);
                    }
                    Err(error) => this.actions.approve_error = Some(error),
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
                        this.refresh(cx);
                    }
                    Err(error) => this.actions.request_error = Some(error),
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
                        this.actions.merge_result = Some(outcome);
                        this.state.update(cx, |state, cx| state.go_back(cx));
                    }
                    Err(error) => this.actions.merge_error = Some(error),
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `DetailReadyForReviewButton`: `MarkReadyForReview(prNodeId)`, its error under the
    /// button.
    pub fn mark_ready(&mut self, cx: &mut Context<Self>) {
        self.run_mark_ready(true, cx);
    }

    /// The palette's "Mark Ready for Review": `.catch(() => {})`, so a failure shows nowhere.
    pub fn mark_ready_from_palette(&mut self, cx: &mut Context<Self>) {
        self.run_mark_ready(false, cx);
    }

    fn run_mark_ready(&mut self, show_error: bool, cx: &mut Context<Self>) {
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
                        this.refresh(cx);
                    }
                    Err(error) => {
                        if show_error {
                            this.actions.ready_error = Some(error);
                        }
                    }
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
        self.actions.close_armed = false;
        self.actions.close_error = None;
        let node_id = pr.node_id.clone();
        let number = pr.number;
        self.spawn_action(
            move |core| {
                core.pull_requests()
                    .close_pr(&node_id)
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.actions.closing = false;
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
                            this.toast(error, ToastKind::Error, cx);
                        } else {
                            this.actions.close_error = Some(error);
                        }
                    }
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `handleCheckout`: `CheckoutPR(owner, repo, number)` in the tracked clone, toasting
    /// "Checked out <branch>" or the error.
    pub fn checkout(&mut self, cx: &mut Context<Self>) {
        self.run_checkout(true, cx);
    }

    /// The palette's "Checkout Branch": no toast either way (`.catch(() => {})`).
    pub fn checkout_from_palette(&mut self, cx: &mut Context<Self>) {
        self.run_checkout(false, cx);
    }

    fn run_checkout(&mut self, toast: bool, cx: &mut Context<Self>) {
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
            move |this, result, cx| {
                this.checking_out = false;
                match result {
                    // Only the page's own checkout refreshes the branch shown; the palette's,
                    // like React's, does not.
                    Ok(branch) if toast => {
                        this.toast(format!("Checked out {branch}"), ToastKind::Success, cx);
                        this.current_branch = Some(branch);
                    }
                    Ok(_) => {}
                    Err(error) if toast => this.toast(error, ToastKind::Error, cx),
                    Err(_) => {}
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `handleOpenTerminal`: `OpenTerminal(owner, repo)` at the tracked clone; an error
    /// toasts.
    pub fn open_terminal(&mut self, cx: &mut Context<Self>) {
        self.run_open_terminal(true, cx);
    }

    /// The palette's "Open Terminal in Repo": errors are swallowed.
    pub fn open_terminal_from_palette(&mut self, cx: &mut Context<Self>) {
        self.run_open_terminal(false, cx);
    }

    fn run_open_terminal(&mut self, toast: bool, cx: &mut Context<Self>) {
        let (Some(workspace), Some(pr)) = (self.workspace.clone(), self.pr.clone()) else {
            return;
        };
        self.spawn_action(
            move |_| {
                workspace
                    .open_terminal(&pr.repo_owner, &pr.repo_name)
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                if let Err(error) = result
                    && toast
                {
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
