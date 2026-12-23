//! Syntax colours and word changes prepared once per line, from Peeker's `presentation.rs`.
//!
//! A line keeps its syntax spans (with every theme's colour) and changed ranges in display
//! coordinates; render builds the active theme's few styles from them, so nothing is parsed per
//! frame and only one compact copy of each line's styling is held.

use std::collections::BTreeMap;
use std::ops::Range;

use gpui::{HighlightStyle, Hsla, SharedString, combine_highlights, rgb};

use super::diff_model::{FileDiff, LineKind, Side, word_changes};
use crate::syntax::{Span, highlight_lines};
use crate::theme::{ColorTheme, ayu, light, nord};

type Styles = Vec<(Range<usize>, HighlightStyle)>;

#[derive(Clone, Debug)]
pub struct PreparedLine {
    /// The content with tabs expanded to four spaces.
    pub text: SharedString,
    /// Syntax spans re-based onto `text`.
    spans: Vec<Span>,
    /// Changed-word ranges on `text`.
    changes: Vec<Range<usize>>,
    side: Side,
}

impl PreparedLine {
    pub fn highlights(&self, theme: ColorTheme, word_highlights: bool) -> Styles {
        let syntax = self.spans.iter().map(|span| {
            (
                span.range.clone(),
                HighlightStyle {
                    color: Some(rgb(span.color(theme)).into()),
                    ..Default::default()
                },
            )
        });
        if !word_highlights || self.changes.is_empty() {
            return syntax.collect();
        }
        let background = word_change_background(self.side, theme);
        let changes = self.changes.iter().map(|range| {
            (
                range.clone(),
                HighlightStyle {
                    background_color: Some(background),
                    ..Default::default()
                },
            )
        });
        combine_highlights(syntax, changes).collect()
    }
}

/// Every patch line of one file, keyed by side and number.
#[derive(Clone, Debug, Default)]
pub struct FilePresentation {
    pub lines: BTreeMap<(Side, u32), PreparedLine>,
    /// The widest line in columns, for the horizontal scroll width.
    pub max_columns: usize,
}

impl FilePresentation {
    pub fn new(diff: &FileDiff) -> Self {
        let changes = word_changes(&diff.hunks);
        let mut output = Self::default();
        for side in [Side::Old, Side::New] {
            // One parse per side keeps multi-line strings and comments coloured across hunks.
            let lines: Vec<_> = diff
                .hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .filter(|line| line.kind != LineKind::NoNewline)
                .filter_map(|line| Some((line.number(side)?, line.content.as_str())))
                .collect();
            let spans = highlight_lines(&diff.path, lines.iter().map(|(_, text)| *text));
            for ((number, text), spans) in lines.into_iter().zip(spans) {
                let change = changes
                    .get(&(side, number))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let line = prepare_line(text, &spans, change, side);
                output.max_columns = output.max_columns.max(line.text.chars().count());
                output.lines.insert((side, number), line);
            }
        }
        output
    }
}

/// The head file, prepared once when context is first expanded; index `n - 1` is line `n`.
#[derive(Clone, Debug, Default)]
pub struct ContentPresentation {
    pub lines: Vec<PreparedLine>,
    pub max_columns: usize,
}

impl ContentPresentation {
    pub fn new(path: &str, lines: &[String]) -> Self {
        let spans = highlight_lines(path, lines.iter().map(String::as_str));
        let lines: Vec<_> = lines
            .iter()
            .zip(spans)
            .map(|(text, spans)| prepare_line(text, &spans, &[], Side::New))
            .collect();
        let max_columns = lines
            .iter()
            .map(|line| line.text.chars().count())
            .max()
            .unwrap_or(0);
        Self { lines, max_columns }
    }

    pub fn line(&self, number: u32) -> Option<&PreparedLine> {
        self.lines.get(number.checked_sub(1)? as usize)
    }
}

fn word_change_background(side: Side, theme: ColorTheme) -> Hsla {
    let (color, opacity) = match (side, theme) {
        (Side::Old, ColorTheme::Nord) => (nord::REMOVED, 0.2),
        (Side::New, ColorTheme::Nord) => (nord::ADDED, 0.2),
        (Side::Old, ColorTheme::Ayu) => (ayu::REMOVED, ayu::WORD_CHANGE_OPACITY),
        (Side::New, ColorTheme::Ayu) => (ayu::ADDED, ayu::WORD_CHANGE_OPACITY),
        (Side::Old, ColorTheme::Light) => (light::DIFF_REMOVED, 0.15),
        (Side::New, ColorTheme::Light) => (light::DIFF_ADDED, 0.15),
    };
    Hsla::from(rgb(color)).opacity(opacity)
}

fn prepare_line(
    content: &str,
    spans: &[Span],
    change: &[Range<usize>],
    side: Side,
) -> PreparedLine {
    let mut offsets = vec![0; content.len() + 1];
    let mut text = String::with_capacity(content.len());
    for (index, ch) in content.char_indices() {
        offsets[index] = text.len();
        if ch == '\t' {
            text.push_str("    ");
        } else {
            text.push(ch);
        }
        offsets[index + ch.len_utf8()] = text.len();
    }
    let range = |range: &Range<usize>| offsets[range.start]..offsets[range.end];
    PreparedLine {
        spans: spans
            .iter()
            .map(|span| Span {
                range: range(&span.range),
                ..span.clone()
            })
            .collect(),
        changes: change.iter().map(range).collect(),
        side,
        text: if text.is_empty() {
            " ".into()
        } else {
            text.into()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use review_deck_core::github::models::PrFile;

    fn diff(patch: &str) -> FileDiff {
        FileDiff::from_pr_file(&PrFile {
            filename: "test.rs".into(),
            status: "modified".into(),
            patch: patch.into(),
            ..Default::default()
        })
    }

    #[test]
    fn word_highlight_toggle_keeps_syntax_and_tabs_expand_once() {
        let file = FilePresentation::new(&diff(
            "@@ -1 +1 @@\n-\tlet red = keep(3);\n+\tlet blue = keep(4);\n",
        ));
        let line = &file.lines[&(Side::New, 1)];
        assert_eq!(line.text.as_str(), "    let blue = keep(4);");
        for theme in [ColorTheme::Nord, ColorTheme::Ayu, ColorTheme::Light] {
            let changed: Vec<_> = line
                .highlights(theme, true)
                .iter()
                .filter(|(_, style)| style.background_color.is_some())
                .map(|(range, _)| &line.text[range.clone()])
                .collect();
            assert_eq!(changed, ["blue", "4"]);
            let plain = line.highlights(theme, false);
            assert!(
                plain
                    .iter()
                    .all(|(_, style)| style.background_color.is_none())
            );
            assert!(plain.iter().any(|(_, style)| style.color.is_some()));
        }
    }
}
