//! Temporary, dev-only preview of the files tab until `PrDetail` lands.
//!
//! `REVIEW_DECK_DIFF_DEMO=<JSON array of PrFile>` (camelCase, or GitHub's own snake_case from
//! `gh api repos/{owner}/{repo}/pulls/{n}/files`) opens the Detail placeholder with the file
//! tree and diff. `REVIEW_DECK_DIFF_DEMO_SOURCE=<checkout>` answers context expansion from
//! local files.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{AppContext, Context, Entity, Focusable, Subscription, Window, div, prelude::*, px};
use review_deck_core::github::models::PrFile;

use super::diff_model::Side;
use super::diff_pane::{BlockAnchor, DiffPane, DiffPaneEvent, text_block};
use super::file_tree::{FileTree, FileTreeEvent, TreeFile};
use super::viewed::MemoryViewedStore;
use crate::theme::Palette;

pub const ENV: &str = "REVIEW_DECK_DIFF_DEMO";
const SOURCE_ENV: &str = "REVIEW_DECK_DIFF_DEMO_SOURCE";

pub fn enabled() -> bool {
    std::env::var_os(ENV).is_some()
}

/// Reads PrFile JSON in either field-naming style.
pub fn load(path: &std::path::Path) -> Result<Vec<PrFile>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let values: Vec<serde_json::Value> =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(values
        .into_iter()
        .map(|value| {
            let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
            let number = |key: &str| value[key].as_i64().unwrap_or_default();
            let previous = match text("previousFilename") {
                name if name.is_empty() => text("previous_filename"),
                name => name,
            };
            PrFile {
                filename: text("filename"),
                status: text("status"),
                additions: number("additions"),
                deletions: number("deletions"),
                changes: number("changes"),
                patch: text("patch"),
                previous_filename: previous,
            }
        })
        .collect())
}

pub struct DiffDemo {
    tree: Entity<FileTree>,
    pane: Entity<DiffPane>,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DiffDemo {
    pub fn from_env(window: &mut Window, cx: &mut gpui::App) -> Option<Entity<Self>> {
        let path = PathBuf::from(std::env::var_os(ENV)?);
        Some(cx.new(|cx| Self::new(path, window, cx)))
    }

    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| FileTree::new(window, cx));
        let pane = cx.new(|cx| DiffPane::new(Arc::new(MemoryViewedStore::default()), window, cx));
        let source = std::env::var_os(SOURCE_ENV).map(PathBuf::from);
        let (files, error) = match load(&path) {
            Ok(files) => (files, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        tree.update(cx, |tree, cx| {
            tree.set_files(files.iter().map(TreeFile::from_pr_file).collect(), cx)
        });
        let first = files
            .iter()
            .find(|file| file.patch.contains("@@"))
            .map(|file| file.filename.clone());
        let last = files.last().map(|file| file.filename.clone());
        pane.update(cx, |pane, cx| {
            pane.set_expandable(source.is_some(), cx);
            pane.set_editor_project(Some("review-deck".into()), cx);
            pane.set_since_last_review(Some(false), cx);
            pane.set_error(error.clone(), cx);
            pane.set_files(files, cx);
            if let Some(path) = first {
                let line = 1;
                pane.insert_block(
                    BlockAnchor::Line {
                        path,
                        side: Side::New,
                        line,
                    },
                    text_block("Inline block anchored to new line 1 (comment thread placeholder)"),
                    cx,
                );
            }
            if let Some(path) = last {
                pane.insert_block(
                    BlockAnchor::File { path },
                    text_block("File-level block (unanchored AI finding placeholder)"),
                    cx,
                );
            }
        });
        let subscriptions = vec![
            cx.subscribe_in(&tree, window, |this, _, event, window, cx| match event {
                FileTreeEvent::Selected(path) => this
                    .pane
                    .update(cx, |pane, cx| pane.scroll_to_file(path, cx)),
                FileTreeEvent::Opened(path) => {
                    this.pane.update(cx, |pane, cx| pane.open_file(path, cx));
                    this.pane.read(cx).focus_handle(cx).focus(window);
                }
            }),
            cx.subscribe(&pane, move |this, pane, event, cx| match event {
                DiffPaneEvent::FileSelected { path } => {
                    this.tree.update(cx, |tree, cx| tree.reveal(path, cx))
                }
                DiffPaneEvent::ViewedChanged { path, viewed } => this
                    .tree
                    .update(cx, |tree, cx| tree.set_file_viewed(path, *viewed, cx)),
                DiffPaneEvent::ExpandContext { path, .. } => {
                    let content = source
                        .as_ref()
                        .and_then(|root| std::fs::read_to_string(root.join(path)).ok());
                    pane.update(cx, |pane, cx| match content {
                        Some(text) => pane.set_file_content(path, &text, cx),
                        None => pane.content_failed(path, cx),
                    });
                }
                DiffPaneEvent::LineSelected {
                    path,
                    side,
                    start_line,
                    end_line,
                } => {
                    let label = format!(
                        "Comment on {path} {start_line}–{end_line} ({})",
                        side.github()
                    );
                    pane.update(cx, |pane, cx| {
                        pane.insert_block(
                            BlockAnchor::Line {
                                path: path.clone(),
                                side: *side,
                                line: *end_line,
                            },
                            text_block(label),
                            cx,
                        );
                    });
                }
                DiffPaneEvent::SinceLastReviewToggled(_) => {}
            }),
        ];
        Self {
            tree,
            pane,
            error,
            _subscriptions: subscriptions,
        }
    }
}

impl Render for DiffDemo {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        div()
            .size_full()
            .flex()
            .min_h_0()
            .child(
                div()
                    .w(px(280.))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(p.border_subtle)
                    .child(self.tree.clone()),
            )
            .child(div().flex_1().min_w_0().h_full().child(self.pane.clone()))
            .when_some(self.error.clone(), |el, error| {
                el.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .left_2()
                        .text_color(p.deleted)
                        .child(error),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detail::diff_model::{Body, FileDiff, FileStatus, LineKind};

    #[test]
    fn fixture_covers_every_kind_of_file() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pr_files.json");
        let diffs: Vec<_> = load(&path)
            .unwrap()
            .iter()
            .map(FileDiff::from_pr_file)
            .collect();
        let body = |name: &str| diffs.iter().find(|diff| diff.path == name).unwrap();
        assert_eq!(body("native/src/detail/example.rs").hunks.len(), 2);
        assert_eq!(
            body("native/src/detail/example.rs").hunks[0].section,
            "impl Example {"
        );
        assert_eq!(body("frontend/src/App.tsx").status, FileStatus::Added);
        assert_eq!(body("docs/guide.md").body, Body::Unchanged);
        assert_eq!(
            body("docs/setup.md").renamed_from(),
            Some("docs/install.md")
        );
        assert_eq!(body("assets/logo.png").body, Body::Binary);
        assert_eq!(body("generated/schema.rs").body, Body::TooLarge);
        assert!(
            body("config/settings.json").hunks[0]
                .lines
                .iter()
                .any(|line| line.kind == LineKind::NoNewline)
        );
    }
}
