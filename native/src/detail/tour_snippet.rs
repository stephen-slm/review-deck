//! A code tour step's diff snippet (`StepDiffSnippet` in `CodeTourPanel.tsx`): the patch
//! lines in the step's range under their hunk, the hidden lines above it ("Show N hidden
//! lines", or "Expand 20 lines" / "Show all N" when there are more than 40), "Show N more
//! lines" below once the head content is loaded, the review threads on its lines, and an
//! add-comment button on head lines that opens the comment form inline.
//!
//! Unlike the web snippet, a comment can start only on lines that are in the patch: GitHub
//! rejects review comments elsewhere.

use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, Window, div, prelude::*, px};
use gpui_component::{IconName, IconNamed};

use super::diff_model::{Hunk, LineKind, Side, parse_patch};
use super::header::icon;
use super::view::PrDetail;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::views::TEXT_XS;

/// `EXPAND_COUNT` in `CodeTourPanel.tsx`.
pub const EXPAND_COUNT: u32 = 20;

/// Lines revealed around a step's snippet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StepExpansion {
    /// Hidden lines revealed directly above the snippet ("Expand" up).
    pub near: u32,
    /// Hidden lines revealed from the top of the file ("Expand" down).
    pub top: u32,
    /// Lines revealed below the snippet.
    pub below: u32,
}

/// Which way an expand button reveals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepExpand {
    Up,
    Down,
    All,
    Trailing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetRow {
    /// Hidden lines above the snippet.
    Gap { hidden: u32 },
    Line {
        old: Option<u32>,
        new: Option<u32>,
        kind: LineKind,
        text: String,
        /// The line is in the patch, so a review comment may start on it.
        in_patch: bool,
    },
    /// Lines left below, once the content is known.
    Trailing { remaining: u32 },
}

/// The head line a patch line sits at: its own number, or for a deletion the next head line.
fn new_position(hunk: &Hunk, index: usize) -> u32 {
    let before = hunk.lines[..index]
        .iter()
        .filter(|l| l.kind != LineKind::Deletion && l.kind != LineKind::NoNewline)
        .count() as u32;
    hunk.lines[index]
        .new_line
        .unwrap_or(hunk.new_start + before)
}

/// The snippet's rows. `content` is the head file once loaded; every content access is
/// bounds-checked, as an AI-chosen range may lie past the end of the file.
pub fn snippet_rows(
    hunks: &[Hunk],
    start: u32,
    end: u32,
    expansion: StepExpansion,
    content: Option<&[String]>,
) -> Vec<SnippetRow> {
    let in_range = |n: u32| n >= start && n <= end;
    // As the web snippet: in-range lines from the first hunk with one, through later hunks,
    // stopping once past the range.
    let mut base: Vec<(u32, SnippetRow)> = Vec::new();
    let mut started = false;
    'hunks: for hunk in hunks {
        for (index, line) in hunk.lines.iter().enumerate() {
            if line.kind == LineKind::NoNewline {
                continue;
            }
            let number = line.new_line.or(line.old_line).unwrap_or(0);
            if in_range(number) {
                started = true;
                base.push((
                    new_position(hunk, index),
                    SnippetRow::Line {
                        old: line.old_line,
                        new: line.new_line,
                        kind: line.kind,
                        text: line.content.clone(),
                        in_patch: true,
                    },
                ));
            } else if started && number > end {
                break 'hunks;
            }
        }
    }
    let Some(first) = base.first().map(|(at, _)| *at) else {
        return Vec::new();
    };
    let total = content.map(|c| c.len() as u32);
    let first = match total {
        Some(total) => first.min(total + 1),
        None => first,
    };
    let last = base
        .iter()
        .rev()
        .find_map(|(_, row)| match row {
            SnippetRow::Line { new: Some(n), .. } => Some(*n),
            _ => None,
        })
        .unwrap_or(first.saturating_sub(1));
    let patch_line = |n: u32| {
        hunks
            .iter()
            .flat_map(|h| &h.lines)
            .find(|l| l.new_line == Some(n))
    };
    let content_row = |n: u32| -> Option<SnippetRow> {
        let text = content?.get(n.checked_sub(1)? as usize)?.clone();
        let patch = patch_line(n);
        Some(SnippetRow::Line {
            old: patch.and_then(|l| l.old_line),
            new: Some(n),
            kind: patch.map_or(LineKind::Context, |l| l.kind),
            text,
            in_patch: patch.is_some(),
        })
    };

    let above = first.saturating_sub(1);
    let top = expansion.top.min(above);
    let near = expansion.near.min(above - top);
    let mut rows = Vec::new();
    if content.is_some() {
        rows.extend((1..=top).filter_map(content_row));
    }
    let hidden = above - top - near;
    if hidden > 0 || (content.is_none() && above > 0) {
        rows.push(SnippetRow::Gap {
            hidden: if content.is_some() { hidden } else { above },
        });
    }
    if content.is_some() {
        rows.extend((first - near..first).filter_map(content_row));
    }
    rows.extend(base.into_iter().map(|(_, row)| row));
    if let Some(total) = total {
        let to = last.saturating_add(expansion.below).min(total);
        rows.extend((last + 1..=to).filter_map(content_row));
        let remaining = total.saturating_sub(to.max(last));
        if remaining > 0 {
            rows.push(SnippetRow::Trailing { remaining });
        }
    }
    rows
}

impl PrDetail {
    /// The PR file a step names (`f.filename === file || f.filename.endsWith("/" + file)`).
    pub(super) fn step_file(&self, step: usize) -> Option<String> {
        let tour = &self.ai.tour.result.as_ref()?.tour;
        let file = &tour.steps.get(step)?.file;
        if file.is_empty() {
            return None;
        }
        self.files
            .value
            .iter()
            .flatten()
            .find(|f| f.filename == *file || f.filename.ends_with(&format!("/{file}")))
            .map(|f| f.filename.clone())
    }

    /// An expand button (`handleExpand` / `handleExpandTrailing`): loads the head content
    /// once, then reveals the lines.
    pub fn expand_step(&mut self, step: usize, how: StepExpand, cx: &mut Context<Self>) {
        let Some(file) = self.step_file(step) else {
            return;
        };
        let entry = self.ai.step_expansion.entry(step).or_default();
        match how {
            StepExpand::Up => entry.near += EXPAND_COUNT,
            StepExpand::Down => entry.top += EXPAND_COUNT,
            StepExpand::All => entry.top = u32::MAX / 2,
            StepExpand::Trailing => entry.below += EXPAND_COUNT,
        }
        if !self.ai.step_content.contains_key(&file) {
            self.load_step_content(file, cx);
        }
        cx.notify();
    }

    /// `GetFileContent(owner, repo, path, headRef)` for a step's expansion, with the head
    /// branch name as `CodeTourPanel` passed it.
    fn load_step_content(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(pr) = self.pr.as_ref().filter(|pr| !pr.head_ref.is_empty()) else {
            return;
        };
        let git_ref = pr.head_ref.clone();
        let (owner, repo) = (pr.repo_owner.clone(), pr.repo_name.clone());
        self.ai.step_content.insert(path.clone(), None);
        let file = path.clone();
        self.spawn_action(
            move |core| {
                core.pull_requests()
                    .get_file_content(&owner, &repo, &file, &git_ref)
            },
            move |this, result, _| match result {
                Ok(text) => {
                    let lines = super::diff_model::content_lines(&text);
                    this.ai.step_content.insert(path, Some(lines));
                }
                Err(_) => {
                    this.ai.step_content.remove(&path);
                    this.ai.step_expansion.clear();
                }
            },
            cx,
        );
    }

    /// The files changed: snippets re-read their content and lose their expansion.
    pub(super) fn reset_step_snippets(&mut self) {
        self.ai.step_content.clear();
        self.ai.step_expansion.clear();
    }

    /// The comment form is open from a tour step, at the line it shows under.
    pub(super) fn composer_in_tour(&self) -> bool {
        let (Some((_, path, line)), Some(target)) = (&self.ai.tour_composer, &self.review.composer)
        else {
            return false;
        };
        target.path == *path && target.end_line == *line && target.side == Side::New
    }

    /// `AddCommentButton`: opens the comment form under a snippet line, or closes it.
    pub fn toggle_tour_comment(
        &mut self,
        step: usize,
        path: String,
        line: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_in_tour()
            && self
                .ai
                .tour_composer
                .as_ref()
                .is_some_and(|(s, p, l)| *s == step && *p == path && *l == line)
        {
            self.close_composer(window, cx);
            return;
        }
        self.open_composer(path.clone(), Side::New, line, line, window, cx);
        if self.review.composer.is_some() {
            self.ai.tour_composer = Some((step, path, line));
            // The diff drops its copy of the form now that the tour shows it.
            self.sync_blocks(cx);
        }
    }

    /// `StepDiffSnippet`.
    pub(super) fn render_step_snippet(
        &self,
        index: usize,
        start: u32,
        end: u32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let path = self.step_file(index)?;
        let file = self
            .files
            .value
            .iter()
            .flatten()
            .find(|f| f.filename == path)?;
        let hunks = parse_patch(&file.patch);
        let expansion = self
            .ai
            .step_expansion
            .get(&index)
            .copied()
            .unwrap_or_default();
        let content = self.ai.step_content.get(&path);
        let loading = matches!(content, Some(None));
        let rows = snippet_rows(
            &hunks,
            start,
            end,
            expansion,
            content.and_then(|c| c.as_deref()),
        );
        if rows.is_empty() {
            return None;
        }
        let expandable = file.status != "removed"
            && self.pr.as_ref().is_some_and(|pr| {
                !pr.repo_owner.is_empty() && !pr.repo_name.is_empty() && !pr.head_ref.is_empty()
            });
        let can_comment = self.core.is_some();
        let step_file = self
            .ai
            .tour
            .result
            .as_ref()
            .and_then(|d| d.tour.steps.get(index))
            .map(|s| s.file.clone())
            .unwrap_or_default();
        let threads: Vec<(u32, String)> = self
            .visible_threads()
            .into_iter()
            .filter(|t| (t.path == path || t.path == step_file) && t.line > 0)
            .map(|t| (t.line as u32, t.id.clone()))
            .collect();
        let tour_composer = self
            .composer_in_tour()
            .then(|| self.ai.tour_composer.clone())
            .flatten()
            .filter(|(step, _, _)| *step == index)
            .map(|(_, _, line)| line);
        let weak = cx.entity().downgrade();

        let button =
            |id: String,
             label: String,
             glyph: SharedString,
             how: StepExpand,
             cx: &mut Context<Self>| {
                let selector = id.clone();
                div()
                    .id(SharedString::from(id))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(p.info)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.8))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.expand_step(index, how, cx)
                    }))
                    .child(icon(glyph, 12.))
                    .child(label)
            };
        let band = || {
            div()
                .flex()
                .justify_center()
                .gap_4()
                .py(px(3.))
                .bg(p.info.opacity(0.05))
        };
        let mut table = div()
            .flex()
            .flex_col()
            .font_family(CODE_FONT_FAMILY)
            .text_size(px(11.));
        for row in rows {
            match row {
                SnippetRow::Gap { hidden } => {
                    if !expandable {
                        continue;
                    }
                    let id = |what: &str| format!("tour-step-{what}-{index}");
                    table = table.child(if hidden <= EXPAND_COUNT * 2 {
                        band().child(button(
                            id("show-hidden"),
                            format!(
                                "Show {hidden} hidden line{}",
                                if hidden == 1 { "" } else { "s" }
                            ),
                            IconName::ChevronsUpDown.path(),
                            StepExpand::All,
                            cx,
                        ))
                    } else {
                        band()
                            .child(button(
                                id("expand-up"),
                                format!("Expand {EXPAND_COUNT} lines"),
                                IconName::ChevronDown.path(),
                                StepExpand::Up,
                                cx,
                            ))
                            .child(button(
                                id("show-all"),
                                format!("Show all {hidden}"),
                                IconName::ChevronsUpDown.path(),
                                StepExpand::All,
                                cx,
                            ))
                            .child(button(
                                id("expand-down"),
                                format!("Expand {EXPAND_COUNT} lines"),
                                IconName::ChevronUp.path(),
                                StepExpand::Down,
                                cx,
                            ))
                    });
                }
                SnippetRow::Trailing { remaining } => {
                    if !expandable {
                        continue;
                    }
                    let shown = remaining.min(EXPAND_COUNT);
                    let mut label = format!(
                        "Show {shown} more line{}",
                        if shown == 1 { "" } else { "s" }
                    );
                    if remaining > EXPAND_COUNT {
                        label.push_str(&format!(" of {remaining}"));
                    }
                    table = table.child(band().child(button(
                        format!("tour-step-trailing-{index}"),
                        label,
                        IconName::ChevronDown.path(),
                        StepExpand::Trailing,
                        cx,
                    )));
                }
                SnippetRow::Line {
                    old,
                    new,
                    kind,
                    text,
                    in_patch,
                } => {
                    let (bg, sign) = match kind {
                        LineKind::Addition => (p.added_bg, "+"),
                        LineKind::Deletion => (p.deleted_bg, "-"),
                        _ => (gpui::transparent_black(), " "),
                    };
                    let number = |n: Option<u32>| {
                        div()
                            .w(px(36.))
                            .flex_shrink_0()
                            .pr_1()
                            .flex()
                            .justify_end()
                            .text_color(p.muted.opacity(0.5))
                            .border_r_1()
                            .border_color(p.border_subtle)
                            .child(n.map(|n| n.to_string()).unwrap_or_default())
                    };
                    let commentable = can_comment && kind != LineKind::Deletion && in_patch;
                    let comment = new.filter(|_| commentable).map(|line| {
                        let path = path.clone();
                        let id = format!("tour-step-comment-{index}-{line}");
                        let selector = id.clone();
                        div()
                            .id(SharedString::from(id))
                            .debug_selector(move || selector.clone())
                            .flex_shrink_0()
                            .size(px(16.))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.accent)
                            .text_color(gpui::white())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.toggle_tour_comment(index, path.clone(), line, window, cx)
                            }))
                            .child(icon(IconName::Plus.path(), 11.))
                    });
                    table = table.child(
                        div()
                            .flex()
                            .items_center()
                            .bg(bg)
                            .child(number(old))
                            .child(number(new))
                            .child(
                                div()
                                    .w(px(14.))
                                    .flex_shrink_0()
                                    .flex()
                                    .justify_center()
                                    .child(sign),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(text),
                            )
                            .children(comment),
                    );
                    let Some(line) = new else {
                        continue;
                    };
                    for (_, id) in threads.iter().filter(|(l, _)| *l == line) {
                        table = table.child(
                            div()
                                .font_family(crate::theme::UI_FONT_FAMILY)
                                .text_size(px(TEXT_XS))
                                .child(super::threads::inline_thread(
                                    self,
                                    &weak,
                                    id,
                                    super::threads::ReplyOrigin::Tour,
                                    window,
                                    cx,
                                )),
                        );
                    }
                    if tour_composer == Some(line) {
                        table = table.child(
                            div()
                                .debug_selector(move || format!("tour-step-composer-{index}"))
                                .font_family(crate::theme::UI_FONT_FAMILY)
                                .child(super::composer::composer(self, &weak, window, cx)),
                        );
                    }
                }
            }
        }
        if loading {
            table = table.child(
                div()
                    .flex()
                    .justify_center()
                    .py_1()
                    .text_color(p.muted)
                    .child("Loading..."),
            );
        }
        Some(
            div()
                .debug_selector(move || format!("tour-step-snippet-{index}"))
                .rounded_lg()
                .border_1()
                .border_color(p.border)
                .overflow_hidden()
                .child(
                    div()
                        .bg(p.raised.opacity(0.5))
                        .px_3()
                        .py_1()
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.muted)
                        .child(path),
                )
                .child(table),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize) -> Vec<String> {
        (1..=n).map(|i| format!("l{i}")).collect()
    }

    fn numbers(rows: &[SnippetRow]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                SnippetRow::Gap { hidden } => format!("gap{hidden}"),
                SnippetRow::Trailing { remaining } => format!("more{remaining}"),
                SnippetRow::Line { old, new, .. } => match (old, new) {
                    (_, Some(n)) => n.to_string(),
                    (Some(o), None) => format!("-{o}"),
                    _ => "?".into(),
                },
            })
            .collect()
    }

    const PATCH: &str = "@@ -50,3 +50,2 @@\n a\n-b\n c";

    #[test]
    fn deletion_only_range_in_a_shrunken_file_does_not_panic() {
        let hunks = parse_patch("@@ -60,2 +60,0 @@\n-x\n-y");
        // The AI range covers the deleted old lines 60-61; the head file is only 10 lines.
        let content = lines(10);
        let exp = StepExpansion {
            near: 40,
            top: 0,
            below: 20,
        };
        let rows = snippet_rows(&hunks, 60, 61, exp, Some(&content));
        let mut want: Vec<String> = (1..=10).map(|n| n.to_string()).collect();
        want.extend(["-60".into(), "-61".into()]);
        assert_eq!(numbers(&rows), want);
        let rows = snippet_rows(&hunks, 60, 61, StepExpansion::default(), Some(&content));
        assert_eq!(numbers(&rows)[0], "gap10");
    }

    #[test]
    fn gap_expansion_and_trailing() {
        let hunks = parse_patch(PATCH);
        assert_eq!(
            numbers(&snippet_rows(
                &hunks,
                50,
                51,
                StepExpansion::default(),
                None
            )),
            ["gap49", "50", "-51", "51"]
        );
        let content = lines(80);
        let rows = snippet_rows(
            &hunks,
            50,
            51,
            StepExpansion {
                near: 2,
                top: 1,
                below: 3,
            },
            Some(&content),
        );
        assert_eq!(
            numbers(&rows),
            [
                "1", "gap46", "48", "49", "50", "-51", "51", "52", "53", "54", "more26"
            ]
        );
        let all = snippet_rows(
            &hunks,
            50,
            51,
            StepExpansion {
                top: u32::MAX / 2,
                ..Default::default()
            },
            Some(&content),
        );
        assert_eq!(numbers(&all)[..2], ["1", "2"]);
        assert!(!numbers(&all).iter().any(|n| n.starts_with("gap")));
        assert!(snippet_rows(&hunks, 200, 210, StepExpansion::default(), None).is_empty());
    }
}
