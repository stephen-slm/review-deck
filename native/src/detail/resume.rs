//! Local review progress and the read-only diff from the previous visit's checkpoint.

use std::sync::Arc;

use gpui::{
    AnyWindowHandle, Context, Div, Entity, Focusable, Subscription, Window, div, prelude::*, px,
};
use gpui_component::{
    Selectable, Sizable,
    button::{Button, ButtonVariants},
};
use review_deck_core::{github::models::PrFile, services::Core};
use serde_json::{Value, json};

use super::diff_pane::{DiffPane, DiffPaneEvent};
use super::file_tree::{FileTree, FileTreeEvent, TreeFile};
use super::view::{CentreTab, Load, PrDetail, Section};
use super::viewed::{MAX_AGE_SECS, prune_prefix};
use crate::route::Route;
use crate::theme::Palette;
use crate::views::TEXT_XS;

struct Checkpoint {
    head: String,
    path: String,
}

const KEY_PREFIX: &str = "review_checkpoint:";

fn key_prefix(viewer: &str) -> String {
    format!("{KEY_PREFIX}{}:", viewer.to_ascii_lowercase())
}

pub(super) fn setting_key(viewer: &str, node_id: &str) -> String {
    format!("{}{node_id}", key_prefix(viewer))
}

#[derive(Default)]
pub(super) struct ResumeUi {
    key: Option<String>,
    // Fixed for the lifetime of this visit; moving through files only changes `saved`.
    previous: Option<Checkpoint>,
    saved: Option<Checkpoint>,
    fetched_head: Option<Arc<str>>,
    pending: Option<Navigation>,
    comparison: Option<Comparison>,
    fallback: Option<String>,
    missing: bool,
}

impl ResumeUi {
    pub(super) fn new(core: &Core, viewer: &str, node_id: &str) -> Self {
        if viewer.is_empty() {
            return Self::default();
        }
        prune_prefix(
            core,
            &key_prefix(viewer),
            chrono::Utc::now().timestamp(),
            MAX_AGE_SECS,
        );
        let key = setting_key(viewer, node_id);
        let previous = core
            .settings()
            .get_setting(&key)
            .ok()
            .flatten()
            .and_then(|raw| {
                let row: Value = serde_json::from_str(&raw).ok()?;
                let head = row["head"].as_str().filter(|head| !head.is_empty())?;
                let path = row["path"].as_str().filter(|path| !path.is_empty())?;
                Some(Checkpoint {
                    head: head.to_owned(),
                    path: path.to_owned(),
                })
            });
        Self {
            key: Some(key),
            previous,
            ..Self::default()
        }
    }
}

enum Navigation {
    Current,
    Path(String),
}

struct Comparison {
    tree: Entity<FileTree>,
    pane: Entity<DiffPane>,
    window: AnyWindowHandle,
    /// Unknown while opening with a cached list entry and waiting for fetched PR metadata.
    head: Option<Arc<str>>,
    files: Option<Arc<Vec<PrFile>>>,
    _subscriptions: [Subscription; 2],
}

impl PrDetail {
    /// Open Files at the previous visit's file, comparing with that visit's head if it changed.
    pub fn resume_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(checkpoint) = self.resume.previous.as_ref() else {
            self.focus_section(Section::Files, window, cx);
            return;
        };
        if self.resume.fetched_head.as_deref() == Some(checkpoint.head.as_str()) {
            self.resume.pending = Some(Navigation::Path(checkpoint.path.clone()));
            self.show_full_pr_diff(window, cx);
        } else if self.resume.fetched_head.is_none()
            && (self.last_refreshed.is_some() || self.refresh_error.is_some())
        {
            self.resume.pending = Some(Navigation::Path(checkpoint.path.clone()));
            self.show_full_pr_diff(window, cx);
            self.resume.fallback =
                Some("Could not verify the current PR head. Showing the full PR diff.".into());
        } else {
            self.start_checkpoint_comparison(window, cx);
        }
    }

    pub fn resume_diff_pane(&self) -> Option<&Entity<DiffPane>> {
        self.resume
            .comparison
            .as_ref()
            .map(|comparison| &comparison.pane)
    }

    pub(super) fn active_file_tree(&self) -> &Entity<FileTree> {
        self.resume
            .comparison
            .as_ref()
            .map_or(&self.tree, |comparison| &comparison.tree)
    }

    pub(super) fn active_diff_pane(&self) -> &Entity<DiffPane> {
        self.resume_diff_pane().unwrap_or(&self.pane)
    }

    pub(super) fn active_diff_files(&self) -> Option<&Arc<Vec<PrFile>>> {
        match &self.resume.comparison {
            Some(comparison) => comparison.files.as_ref(),
            None => self.shown_files.as_ref(),
        }
    }

    pub(super) fn resume_tab_changed(&mut self, previous: CentreTab, cx: &mut Context<Self>) {
        if previous == self.centre {
            return;
        }
        if self.centre == CentreTab::Files {
            self.resume.pending.get_or_insert(Navigation::Current);
            self.finish_resume_navigation(cx);
        } else if previous == CentreTab::Files {
            self.resume.comparison = None;
            self.resume.pending = None;
            self.resume.missing = false;
            self.resume.fallback = None;
        }
    }

    pub(super) fn resume_head_fetched(&mut self, head: Option<Arc<str>>, cx: &mut Context<Self>) {
        self.resume.fetched_head = head;
        if self.resume.comparison.is_some() {
            if self.resume.fetched_head.is_some() {
                self.load_checkpoint_comparison(cx);
            } else {
                self.resume_fallback("Could not verify the current PR head.".into(), cx);
            }
        } else {
            self.finish_resume_navigation(cx);
        }
    }

    pub(super) fn resume_head_failed(&mut self, cx: &mut Context<Self>) {
        if self
            .resume
            .comparison
            .as_ref()
            .is_some_and(|comparison| comparison.head.is_none())
        {
            self.resume_fallback("Could not verify the current PR head.".into(), cx);
        }
    }

    fn start_checkpoint_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.resume.comparison.is_some() {
            return;
        }
        let Some(checkpoint) = &self.resume.previous else {
            return;
        };
        let path = checkpoint.path.clone();
        let tree = cx.new(|cx| FileTree::new(window, cx));
        let pane = cx.new(|cx| {
            let mut pane = DiffPane::new_read_only(window, cx);
            pane.set_loading(true, cx);
            pane
        });
        let subscriptions = [
            cx.subscribe_in(&tree, window, |this, _, event, window, cx| {
                this.on_file_tree_event(event, window, cx)
            }),
            cx.subscribe_in(&pane, window, |this, _, event, window, cx| match event {
                DiffPaneEvent::FilesInstalled => this.finish_resume_navigation(cx),
                DiffPaneEvent::FileSelected { path } => this.diff_file_selected(path, cx),
                DiffPaneEvent::FocusTree => {
                    this.active_diff_pane()
                        .update(cx, |pane, cx| pane.set_focus_mode(false, cx));
                    this.active_file_tree()
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window);
                }
                DiffPaneEvent::FocusModeChanged => cx.notify(),
                _ => {}
            }),
        ];
        self.resume.comparison = Some(Comparison {
            tree,
            pane,
            window: window.window_handle(),
            head: None,
            files: None,
            _subscriptions: subscriptions,
        });
        self.resume.pending = Some(Navigation::Path(path));
        self.resume.missing = false;
        self.resume.fallback = None;
        self.focus_section(Section::Files, window, cx);
        self.load_checkpoint_comparison(cx);
    }

    fn load_checkpoint_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.resume.comparison.as_mut() else {
            return;
        };
        let Some(head) = self.resume.fetched_head.clone() else {
            return;
        };
        if let Some(requested) = &comparison.head {
            if requested != &head {
                self.resume_fallback("The PR head changed while comparing.".into(), cx);
            }
            return;
        }
        let (Some(pr), Some(previous)) = (&self.pr, &self.resume.previous) else {
            return;
        };
        if previous.head == head.as_ref() {
            self.leave_checkpoint_comparison(cx);
            if self.since_last_review {
                self.set_since_last_review(false, cx);
            }
            self.finish_resume_navigation(cx);
            return;
        }
        let (owner, repo, base) = (
            pr.repo_owner.clone(),
            pr.repo_name.clone(),
            previous.head.clone(),
        );
        let requested_head = head.clone();
        let pane_id = comparison.pane.entity_id();
        comparison.head = Some(head.clone());
        self.spawn_load(
            Load::CheckpointFiles,
            move |core| {
                core.pull_requests()
                    .get_checkpoint_files(&owner, &repo, &base, &requested_head)
            },
            move |this, result, cx| {
                if !matches!(this.state.read(cx).route(), Route::Detail { node_id } if node_id == &this.node_id)
                {
                    return;
                }
                let Some(comparison) = this.resume.comparison.as_mut().filter(|active| {
                    active.pane.entity_id() == pane_id && active.head.as_ref() == Some(&head)
                }) else {
                    return;
                };
                match result {
                    Ok(files) => {
                        let files = Arc::new(files);
                        comparison.tree.update(cx, |tree, cx| {
                            tree.set_files(files.iter().map(TreeFile::from_pr_file).collect(), cx)
                        });
                        comparison
                            .pane
                            .update(cx, |pane, cx| pane.set_files(head, files.clone(), cx));
                        comparison.files = Some(files);
                    }
                    Err(error) => {
                        let reason = match error {
                            review_deck_core::Error::Other(reason) => reason,
                            _ => format!("GitHub could not compare with your checkpoint: {error}."),
                        };
                        this.resume_fallback(reason, cx);
                    }
                }
            },
            cx,
        );
    }

    fn leave_checkpoint_comparison(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.resume.comparison.take() else {
            return;
        };
        let pane = comparison.pane.read(cx).focus_handle(cx);
        let tree = comparison.tree.read(cx).focus_handle(cx);
        let detail = cx.entity().downgrade();
        cx.defer(move |cx| {
            comparison
                .window
                .update(cx, |_, window, cx| {
                    if let Some(detail) = detail.upgrade() {
                        let detail = detail.read(cx);
                        if detail.centre == CentreTab::Files
                            && detail.resume.comparison.is_none()
                            && (pane.contains_focused(window, cx)
                                || tree.contains_focused(window, cx))
                        {
                            detail.pane.read(cx).focus_handle(cx).focus(window);
                        }
                    }
                })
                .ok();
        });
    }

    fn resume_fallback(&mut self, reason: String, cx: &mut Context<Self>) {
        if self.resume.pending.is_none()
            && let Some(path) = self
                .resume
                .previous
                .as_ref()
                .map(|previous| previous.path.clone())
        {
            self.resume.pending = Some(Navigation::Path(path));
        }
        self.leave_checkpoint_comparison(cx);
        self.resume.fallback = Some(format!("{reason} Showing the full PR diff."));
        self.resume.missing = false;
        if self.since_last_review {
            self.set_since_last_review(false, cx);
        }
        self.finish_resume_navigation(cx);
    }

    fn show_full_pr_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resume.comparison = None;
        self.resume.fallback = None;
        self.resume.missing = false;
        if self.since_last_review {
            self.set_since_last_review(false, cx);
        }
        self.focus_section(Section::Files, window, cx);
        self.finish_resume_navigation(cx);
    }

    pub(super) fn on_file_tree_event(
        &mut self,
        event: &FileTreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FileTreeEvent::Selected(path) | FileTreeEvent::Opened(path) => {
                let opened = matches!(event, FileTreeEvent::Opened(_));
                self.active_diff_pane().update(cx, |pane, cx| {
                    if opened {
                        pane.open_file(path, cx);
                    } else {
                        pane.scroll_to_file(path, cx);
                    }
                });
                if self
                    .active_diff_files()
                    .is_some_and(|files| self.active_diff_pane().read(cx).has_installed(files))
                {
                    self.diff_file_selected(path, cx);
                } else {
                    self.resume.pending = Some(Navigation::Path(path.clone()));
                }
                if opened {
                    self.active_diff_pane()
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window);
                }
            }
            FileTreeEvent::FocusDiff => self
                .active_diff_pane()
                .read(cx)
                .focus_handle(cx)
                .focus(window),
        }
    }

    pub(super) fn diff_file_selected(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.active_diff_pane().read(cx).selected_path() != Some(path) {
            return;
        }
        if self.active_file_tree().read(cx).selected() != Some(path) {
            self.active_file_tree()
                .update(cx, |tree, cx| tree.reveal(path, cx));
        }
        if let Some(files) = self.active_diff_files()
            && self.active_diff_pane().read(cx).has_installed(files)
        {
            self.save_checkpoint(path, cx);
        }
    }

    pub(super) fn finish_resume_navigation(&mut self, cx: &mut Context<Self>) {
        if self.centre != CentreTab::Files || self.resume.fetched_head.is_none() {
            return;
        }
        let Some(files) = self.active_diff_files() else {
            return;
        };
        if !self.active_diff_pane().read(cx).has_installed(files) {
            return;
        }
        let Some(pending) = self.resume.pending.take() else {
            return;
        };
        if let Navigation::Path(path) = pending {
            let files = self.active_diff_files().expect("installed diff");
            let restored = files
                .iter()
                .find(|file| file.filename == path)
                .or_else(|| {
                    files
                        .iter()
                        .find(|file| file.status == "renamed" && file.previous_filename == path)
                })
                .map(|file| file.filename.clone());
            self.resume.missing = restored.is_none();
            if let Some(path) = restored {
                self.active_diff_pane()
                    .update(cx, |pane, cx| pane.open_file(&path, cx));
            }
            cx.notify();
        }
        if let Some(path) = self
            .active_diff_pane()
            .read(cx)
            .selected_path()
            .map(str::to_owned)
        {
            self.diff_file_selected(&path, cx);
        }
    }

    fn save_checkpoint(&mut self, path: &str, cx: &Context<Self>) {
        let (Some(head), Some(key), Some(core)) =
            (&self.resume.fetched_head, &self.resume.key, &self.core)
        else {
            return;
        };
        let state = self.state.read(cx);
        let viewer = key[KEY_PREFIX.len()..]
            .split(':')
            .next()
            .unwrap_or_default();
        if self.centre != CentreTab::Files
            || self
                .pr
                .as_ref()
                .is_none_or(|pr| pr.head_ref_oid != head.as_ref())
            || !matches!(state.route(), Route::Detail { node_id } if node_id == &self.node_id)
            || !viewer.eq_ignore_ascii_case(state.viewer_login())
            || self
                .resume
                .saved
                .as_ref()
                .is_some_and(|saved| saved.head == head.as_ref() && saved.path == path)
        {
            return;
        }
        let row = json!({
            "head": head.as_ref(),
            "path": path,
            "savedAt": chrono::Utc::now().timestamp(),
        });
        match core.settings().set_setting(key, &row.to_string()) {
            Ok(()) => {
                self.resume.saved = Some(Checkpoint {
                    head: head.to_string(),
                    path: path.to_owned(),
                });
            }
            Err(error) => eprintln!("review-deck: could not save review checkpoint: {error}"),
        }
    }

    pub(super) fn render_resume_review(
        &self,
        _p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        self.resume.previous.as_ref()?;
        Some(
            Button::new("resume-review")
                .debug_selector(|| "resume-review".into())
                .small()
                .label("Resume Review")
                .on_click(cx.listener(|this, _, window, cx| this.resume_review(window, cx))),
        )
    }

    pub(super) fn render_resume_diff_bar(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let previous = self.resume.previous.as_ref()?;
        let comparing = self.resume.comparison.is_some();
        let changed = self
            .resume
            .fetched_head
            .as_deref()
            .is_some_and(|head| head != previous.head.as_str());
        if !comparing && !changed && self.resume.fallback.is_none() && !self.resume.missing {
            return None;
        }
        let status = self
            .resume
            .fallback
            .as_deref()
            .unwrap_or(match &self.resume.comparison {
                Some(comparison) if comparison.head.is_none() => "Checking the current PR head…",
                Some(comparison) if comparison.files.is_none() => {
                    "Comparing with your review checkpoint…"
                }
                Some(_) => {
                    "Read-only — comments and viewed marks are available in the full PR diff."
                }
                None => "Your review checkpoint is from an earlier PR head.",
            });
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(p.border_subtle)
                .when(comparing || changed, |bar| {
                    bar.child(
                        Button::new("resume-full-pr")
                            .debug_selector(|| "resume-full-pr".into())
                            .small()
                            .ghost()
                            .selected(!comparing && !self.since_last_review)
                            .label("Full PR diff")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_full_pr_diff(window, cx)
                            })),
                    )
                    .child(
                        Button::new("resume-compare")
                            .debug_selector(|| "resume-compare".into())
                            .small()
                            .ghost()
                            .selected(comparing)
                            .label("Since checkpoint")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_checkpoint_comparison(window, cx)
                            })),
                    )
                })
                .when(
                    comparing || changed || self.resume.fallback.is_some(),
                    |bar| {
                        bar.child(
                            div()
                                .debug_selector(|| "resume-comparison-status".into())
                                .text_size(px(TEXT_XS))
                                .text_color(p.muted)
                                .child(status.to_owned()),
                        )
                    },
                )
                .when(self.resume.missing, |bar| {
                    bar.child(
                        div()
                            .debug_selector(|| "resume-file-missing".into())
                            .text_size(px(TEXT_XS))
                            .text_color(p.muted)
                            .child("Your last file isn’t in this diff."),
                    )
                }),
        )
    }
}
