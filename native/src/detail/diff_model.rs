//! GitHub pull request files as hunks and numbered lines, with word changes and context
//! expansion.
//!
//! Parity sources: `frontend/src/lib/diffUtils.ts` (patch parsing, gaps, the 20-line expansion
//! steps) and `frontend/src/components/pr/DiffView.tsx`. Word alignment is Peeker's
//! (`peeker/native/src/model.rs::word_changes`).

use std::collections::BTreeMap;
use std::ops::Range;

use review_deck_core::github::models::PrFile;

/// Lines revealed per "Expand" click, as `EXPAND_COUNT` in DiffView.tsx.
pub const EXPAND_STEP: u32 = 20;

/// Which version of the file a line number belongs to; GitHub calls these LEFT and RIGHT.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Side {
    Old,
    New,
}

impl Side {
    /// The GitHub review-comment `side` value.
    pub fn github(self) -> &'static str {
        match self {
            Self::Old => "LEFT",
            Self::New => "RIGHT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Addition,
    Deletion,
    /// `\ No newline at end of file`, attached to the line before it.
    NoNewline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub content: String,
}

impl DiffLine {
    pub fn number(&self, side: Side) -> Option<u32> {
        match side {
            Side::Old => self.old_line,
            Side::New => self.new_line,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// The whole `@@ -a,b +c,d @@ section` line.
    pub header: String,
    /// The enclosing function or section git prints after the second `@@`.
    pub section: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    // An empty range names the line before it (`@@ -0,0 +1,3 @@`), so the first line it
    // covers is one later.
    fn old_first(&self) -> u32 {
        if self.old_lines == 0 {
            self.old_start + 1
        } else {
            self.old_start
        }
    }

    fn new_first(&self) -> u32 {
        if self.new_lines == 0 {
            self.new_start + 1
        } else {
            self.new_start
        }
    }

    /// The first old/new line after this hunk.
    fn after(&self) -> (u32, u32) {
        (
            self.old_first() + self.old_lines,
            self.new_first() + self.new_lines,
        )
    }
}

/// GitHub's `status` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Removed,
    Modified,
    Renamed,
    Copied,
    Changed,
    Unchanged,
}

impl FileStatus {
    pub fn parse(value: &str) -> Self {
        match value {
            "added" => Self::Added,
            "removed" => Self::Removed,
            "renamed" => Self::Renamed,
            "copied" => Self::Copied,
            "changed" => Self::Changed,
            "unchanged" => Self::Unchanged,
            _ => Self::Modified,
        }
    }

    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Removed => "D",
            Self::Renamed => "R",
            Self::Copied => "C",
            Self::Modified | Self::Changed | Self::Unchanged => "M",
        }
    }
}

/// What a file shows when it has no text hunks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    Text,
    /// GitHub sends no `patch` for binary files.
    Binary,
    /// GitHub omits `patch` when the diff is too large; the counts are still known.
    TooLarge,
    /// Renamed or copied without content changes.
    Unchanged,
}

impl Body {
    pub fn message(self, status: FileStatus) -> Option<&'static str> {
        match self {
            Self::Text => None,
            Self::Binary => Some("Binary file or no diff available"),
            Self::TooLarge => Some("Large diff not shown by GitHub"),
            Self::Unchanged if status == FileStatus::Copied => Some("File copied without changes"),
            Self::Unchanged => Some("File renamed without changes"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeStats {
    pub added: usize,
    pub removed: usize,
}

impl ChangeStats {
    pub fn total(self) -> usize {
        self.added + self.removed
    }

    /// Five change blocks: 1 added, -1 removed, 0 empty, as Peeker's file list.
    pub fn blocks(self) -> [i8; 5] {
        let total = self.total();
        let mut blocks = [0; 5];
        if total == 0 {
            return blocks;
        }
        let filled = total.min(5);
        let added = if self.removed == 0 {
            filled
        } else if self.added == 0 {
            0
        } else {
            ((self.added as f32 / total as f32 * filled as f32).round() as usize)
                .clamp(1, filled.saturating_sub(1).max(1))
        };
        for (index, block) in blocks.iter_mut().enumerate().take(filled) {
            *block = if index < added { 1 } else { -1 };
        }
        blocks
    }

    pub fn add(&mut self, other: Self) {
        self.added += other.added;
        self.removed += other.removed;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: FileStatus,
    pub stats: ChangeStats,
    pub hunks: Vec<Hunk>,
    pub body: Body,
}

impl FileDiff {
    pub fn from_pr_file(file: &PrFile) -> Self {
        let status = FileStatus::parse(&file.status);
        let hunks = parse_patch(&file.patch);
        let binary = file.patch.lines().any(|line| {
            line == "GIT binary patch"
                || (line.starts_with("Binary files ") && line.ends_with(" differ"))
        });
        let stats = ChangeStats {
            added: file.additions.max(0) as usize,
            removed: file.deletions.max(0) as usize,
        };
        let body = if !hunks.is_empty() {
            Body::Text
        } else if binary {
            Body::Binary
        } else if stats.total() > 0 {
            Body::TooLarge
        } else if matches!(status, FileStatus::Renamed | FileStatus::Copied) {
            Body::Unchanged
        } else {
            Body::Binary
        };
        Self {
            path: file.filename.clone(),
            previous_path: (!file.previous_filename.is_empty()
                && file.previous_filename != file.filename)
                .then(|| file.previous_filename.clone()),
            status,
            stats,
            hunks,
            body,
        }
    }

    /// The previous path, shown only for renames as DiffView.tsx does.
    pub fn renamed_from(&self) -> Option<&str> {
        self.previous_path
            .as_deref()
            .filter(|_| matches!(self.status, FileStatus::Renamed | FileStatus::Copied))
    }

    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn directory(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(dir, _)| dir)
    }

    pub fn max_line(&self) -> u32 {
        self.hunks
            .last()
            .map_or(1, |hunk| hunk.after().0.max(hunk.after().1))
    }
}

/// Parses a GitHub unified `patch` into hunks with old/new numbers.
pub fn parse_patch(patch: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut next = (0, 0);
    let mut seen = (0, 0);
    let mut lines: Vec<&str> = patch.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    for line in lines {
        // CRLF files keep their carriage returns in GitHub's patch.
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with("@@") {
            if let Some(hunk) = parse_header(line) {
                next = (hunk.old_first(), hunk.new_first());
                seen = (0, 0);
                hunks.push(hunk);
            }
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue;
        };
        let (kind, content) = match line.as_bytes().first() {
            Some(b'+') => (LineKind::Addition, &line[1..]),
            Some(b'-') => (LineKind::Deletion, &line[1..]),
            Some(b' ') => (LineKind::Context, &line[1..]),
            Some(b'\\') => (LineKind::NoNewline, line),
            // Some tools strip the space from blank context lines.
            None if seen.0 < hunk.old_lines || seen.1 < hunk.new_lines => (LineKind::Context, ""),
            _ => continue,
        };
        let (old_line, new_line) = match kind {
            LineKind::Addition => (None, Some(next.1)),
            LineKind::Deletion => (Some(next.0), None),
            LineKind::Context => (Some(next.0), Some(next.1)),
            LineKind::NoNewline => (None, None),
        };
        if old_line.is_some() {
            next.0 += 1;
            seen.0 += 1;
        }
        if new_line.is_some() {
            next.1 += 1;
            seen.1 += 1;
        }
        hunk.lines.push(DiffLine {
            kind,
            old_line,
            new_line,
            content: content.to_owned(),
        });
    }
    hunks
}

/// `@@ -old[,count] +new[,count] @@ section`
fn parse_header(header: &str) -> Option<Hunk> {
    let rest = header.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, rest) = rest.split_once(" @@")?;
    let range = |text: &str| -> Option<(u32, u32)> {
        match text.split_once(',') {
            Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    let (old_start, old_lines) = range(old)?;
    let (new_start, new_lines) = range(new)?;
    Some(Hunk {
        header: header.to_owned(),
        section: rest.trim().to_owned(),
        old_start,
        old_lines,
        new_start,
        new_lines,
        lines: Vec::new(),
    })
}

struct WordToken<'a> {
    text: &'a str,
    line: u32,
    range: Range<usize>,
}

fn word_tokens<'a>(lines: &[&'a DiffLine], side: Side) -> Vec<WordToken<'a>> {
    let kind = match side {
        Side::Old => LineKind::Deletion,
        Side::New => LineKind::Addition,
    };
    let mut tokens = Vec::new();
    for line in lines.iter().filter(|line| line.kind == kind) {
        let Some(number) = line.number(side) else {
            continue;
        };
        let mut chars = line.content.char_indices().peekable();
        while let Some((start, ch)) = chars.next() {
            if ch.is_whitespace() {
                continue;
            }
            let mut end = start + ch.len_utf8();
            if ch.is_alphanumeric() || ch == '_' {
                while let Some(&(index, next)) = chars.peek() {
                    if !next.is_alphanumeric() && next != '_' {
                        break;
                    }
                    end = index + next.len_utf8();
                    chars.next();
                }
            }
            tokens.push(WordToken {
                text: &line.content[start..end],
                line: number,
                range: start..end,
            });
        }
    }
    tokens
}

/// Changed byte ranges per `(side, line)`, from Peeker.
///
/// Whole change blocks are aligned so reflowed and inserted lines don't shift later matches.
/// Whitespace is ignored for alignment; line backgrounds still show whitespace-only edits.
pub fn word_changes(hunks: &[Hunk]) -> BTreeMap<(Side, u32), Vec<Range<usize>>> {
    const MAX_ALIGNMENT_CELLS: usize = 250_000;
    let mut result: BTreeMap<_, Vec<Range<usize>>> = BTreeMap::new();
    for hunk in hunks {
        let lines: Vec<_> = hunk
            .lines
            .iter()
            .filter(|line| line.kind != LineKind::NoNewline)
            .collect();
        for block in
            lines.split(|line| !matches!(line.kind, LineKind::Addition | LineKind::Deletion))
        {
            let old = word_tokens(block, Side::Old);
            let new = word_tokens(block, Side::New);
            // Pure additions or removals are already marked by the line background.
            if old.is_empty() || new.is_empty() {
                continue;
            }
            let prefix = old
                .iter()
                .zip(&new)
                .take_while(|(a, b)| a.text == b.text)
                .count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(new[prefix..].iter().rev())
                .take_while(|(a, b)| a.text == b.text)
                .count();
            let old = &old[prefix..old.len() - suffix];
            let new = &new[prefix..new.len() - suffix];
            let mut old_changed = vec![true; old.len()];
            let mut new_changed = vec![true; new.len()];
            let width = new.len() + 1;
            // Bound quadratic work on generated or minified files, keeping prefix/suffix matches.
            if (old.len() + 1).saturating_mul(width) <= MAX_ALIGNMENT_CELLS {
                let mut lengths = vec![0u32; (old.len() + 1) * width];
                for i in (0..old.len()).rev() {
                    for j in (0..new.len()).rev() {
                        lengths[i * width + j] = if old[i].text == new[j].text {
                            1 + lengths[(i + 1) * width + j + 1]
                        } else {
                            lengths[(i + 1) * width + j].max(lengths[i * width + j + 1])
                        };
                    }
                }
                let (mut i, mut j) = (0, 0);
                while i < old.len() && j < new.len() {
                    if old[i].text == new[j].text {
                        old_changed[i] = false;
                        new_changed[j] = false;
                        i += 1;
                        j += 1;
                    } else if lengths[(i + 1) * width + j] >= lengths[i * width + j + 1] {
                        i += 1;
                    } else {
                        j += 1;
                    }
                }
            }
            for (side, tokens, changed) in
                [(Side::Old, old, old_changed), (Side::New, new, new_changed)]
            {
                for (token, changed) in tokens.iter().zip(changed) {
                    if !changed {
                        continue;
                    }
                    let ranges = result.entry((side, token.line)).or_default();
                    if let Some(last) = ranges
                        .last_mut()
                        .filter(|range| range.end == token.range.start)
                    {
                        last.end = token.range.end;
                    } else {
                        ranges.push(token.range.clone());
                    }
                }
            }
        }
    }
    result
}

/// "Expand" buttons, named as DiffView.tsx: `Up` reveals the top of a gap (just below the
/// previous content), `Down` the bottom (just above the next hunk).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandDirection {
    Up,
    Down,
    All,
}

/// Unchanged lines between hunks. Gap `i < hunks.len()` precedes hunk `i`; gap
/// `hunks.len()` follows the last hunk and is known only once the file content is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    pub new_start: u32,
    pub old_start: u32,
    pub hidden: u32,
}

impl Gap {
    fn old_for(self, new: u32) -> u32 {
        self.old_start + (new - self.new_start)
    }
}

pub fn gap(hunks: &[Hunk], index: usize, total_lines: Option<u32>) -> Option<Gap> {
    let (old_start, new_start) = match index.checked_sub(1) {
        Some(previous) => hunks.get(previous)?.after(),
        None => (1, 1),
    };
    let end = match hunks.get(index) {
        // A malformed `+0,N` header names line 0; treat the gap above it as empty.
        Some(hunk) => hunk.new_first().saturating_sub(1),
        None if index == hunks.len() && index > 0 => total_lines?,
        None => return None,
    };
    Some(Gap {
        new_start,
        old_start,
        hidden: (end + 1).saturating_sub(new_start),
    })
}

/// Splits head-file content into lines; a final newline does not start another line.
pub fn content_lines(text: &str) -> Vec<String> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}

/// How many lines of each gap are shown, from its top and bottom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expansion {
    revealed: BTreeMap<usize, (u32, u32)>,
}

impl Expansion {
    pub fn is_empty(&self) -> bool {
        self.revealed.is_empty()
    }

    pub fn revealed(&self, gap: usize) -> (u32, u32) {
        self.revealed.get(&gap).copied().unwrap_or_default()
    }

    pub fn remaining(&self, gap: Gap, index: usize) -> u32 {
        let (top, bottom) = self.revealed(index);
        gap.hidden.saturating_sub(top + bottom)
    }

    /// Reveals lines of gap `index` with DiffView.tsx's step; the trailing gap only grows down
    /// from the last hunk, as `expandTrailingLines`.
    pub fn expand(&mut self, gap: Gap, index: usize, direction: ExpandDirection) {
        let (top, bottom) = self.revealed(index);
        let room = gap.hidden.saturating_sub(top + bottom);
        let next = match direction {
            ExpandDirection::All => (top + room, bottom),
            ExpandDirection::Up => (top + room.min(EXPAND_STEP), bottom),
            ExpandDirection::Down => (top, bottom + room.min(EXPAND_STEP)),
        };
        if next != (top, bottom) {
            self.revealed.insert(index, next);
        }
    }
}

/// One displayed line or control of a file, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// A hunk header. `gap` is set while unchanged lines remain hidden above it; a header
    /// whose gap has been fully revealed disappears, merging it with the hunk above.
    Header {
        hunk: usize,
        gap: Option<(usize, u32)>,
    },
    /// A line of the hunk's patch.
    Line { hunk: usize, line: usize },
    /// A revealed unchanged line.
    Context { old: u32, new: u32 },
    /// "Show more lines" after the last hunk, with its remaining count.
    Trailing { gap: usize, remaining: u32 },
}

/// The file's display order with `expansion` applied. `total_lines` is the head file's
/// length, known once content was fetched.
pub fn items(hunks: &[Hunk], expansion: &Expansion, total_lines: Option<u32>) -> Vec<Item> {
    let mut items = Vec::new();
    let context = |items: &mut Vec<Item>, gap: Gap, from: u32, count: u32| {
        for new in from..from + count {
            items.push(Item::Context {
                old: gap.old_for(new),
                new,
            });
        }
    };
    for (index, hunk) in hunks.iter().enumerate() {
        let gap = gap(hunks, index, total_lines).expect("every hunk has a gap above it");
        let (top, bottom) = expansion.revealed(index);
        let remaining = expansion.remaining(gap, index);
        context(&mut items, gap, gap.new_start, top);
        if remaining > 0 || gap.hidden == 0 {
            items.push(Item::Header {
                hunk: index,
                gap: (remaining > 0).then_some((index, remaining)),
            });
        }
        context(&mut items, gap, gap.new_start + gap.hidden - bottom, bottom);
        items.extend((0..hunk.lines.len()).map(|line| Item::Line { hunk: index, line }));
    }
    if let Some(gap) = gap(hunks, hunks.len(), total_lines) {
        let index = hunks.len();
        let (top, _) = expansion.revealed(index);
        context(&mut items, gap, gap.new_start, top);
        let remaining = expansion.remaining(gap, index);
        if remaining > 0 {
            items.push(Item::Trailing {
                gap: index,
                remaining,
            });
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_covers_every_kind_of_file() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pr_files.json");
        let files: Vec<PrFile> =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let diffs: Vec<_> = files.iter().map(FileDiff::from_pr_file).collect();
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

    fn pr_file(status: &str, patch: &str) -> PrFile {
        PrFile {
            filename: "src/lib.rs".into(),
            status: status.into(),
            patch: patch.into(),
            ..Default::default()
        }
    }

    fn changed(hunks: &[Hunk], side: Side, number: u32) -> Vec<String> {
        let changes = word_changes(hunks);
        let line = hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .find(|line| line.number(side) == Some(number) && line.kind != LineKind::Context)
            .unwrap();
        changes
            .get(&(side, number))
            .into_iter()
            .flatten()
            .map(|range| line.content[range.clone()].to_owned())
            .collect()
    }

    #[test]
    fn hunk_headers_parse_ranges_defaults_and_section_text() {
        let hunks =
            parse_patch("@@ -10,7 +12,8 @@ fn render(&self) {\n context\n@@ -40 +42 @@\n-a\n+b\n");
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            (
                hunks[0].old_start,
                hunks[0].old_lines,
                hunks[0].new_start,
                hunks[0].new_lines
            ),
            (10, 7, 12, 8)
        );
        assert_eq!(hunks[0].section, "fn render(&self) {");
        assert_eq!((hunks[1].old_lines, hunks[1].new_lines), (1, 1));
        assert_eq!(hunks[1].section, "");
        assert!(parse_patch("@@ nonsense @@\n+x\n").is_empty());
    }

    #[test]
    fn line_numbers_follow_each_side() {
        let hunks = parse_patch("@@ -3,4 +3,5 @@\n keep\n-old\n+new\n+extra\n keep2\n\n");
        let numbers: Vec<_> = hunks[0]
            .lines
            .iter()
            .map(|line| (line.kind, line.old_line, line.new_line))
            .collect();
        assert_eq!(
            numbers,
            [
                (LineKind::Context, Some(3), Some(3)),
                (LineKind::Deletion, Some(4), None),
                (LineKind::Addition, None, Some(4)),
                (LineKind::Addition, None, Some(5)),
                (LineKind::Context, Some(5), Some(6)),
                // A blank line without its leading space is context while the hunk has room.
                (LineKind::Context, Some(6), Some(7)),
            ]
        );
        assert_eq!(hunks[0].lines[1].content, "old");
    }

    #[test]
    fn no_newline_markers_take_no_line_numbers() {
        let hunks = parse_patch(
            "@@ -1 +1 @@\n-before\n\\ No newline at end of file\n+after\n\\ No newline at end of file",
        );
        let kinds: Vec<_> = hunks[0].lines.iter().map(|line| line.kind).collect();
        assert_eq!(
            kinds,
            [
                LineKind::Deletion,
                LineKind::NoNewline,
                LineKind::Addition,
                LineKind::NoNewline
            ]
        );
        assert_eq!(hunks[0].lines[1].old_line, None);
        assert_eq!(hunks[0].lines[2].new_line, Some(1));
        assert_eq!(changed(&hunks, Side::New, 1), ["after"]);
    }

    #[test]
    fn rename_binary_and_large_files_say_why_there_is_no_diff() {
        let mut renamed = pr_file("renamed", "");
        renamed.previous_filename = "src/old.rs".into();
        let diff = FileDiff::from_pr_file(&renamed);
        assert_eq!(diff.body, Body::Unchanged);
        assert_eq!(diff.renamed_from(), Some("src/old.rs"));
        assert_eq!(
            diff.body.message(diff.status),
            Some("File renamed without changes")
        );

        let binary = FileDiff::from_pr_file(&pr_file("added", ""));
        assert_eq!(binary.body, Body::Binary);

        let mut large = pr_file("modified", "");
        large.additions = 9000;
        assert_eq!(FileDiff::from_pr_file(&large).body, Body::TooLarge);

        let text = FileDiff::from_pr_file(&pr_file("modified", "@@ -1 +1 @@\n-a\n+b"));
        assert_eq!(text.body, Body::Text);
        assert_eq!(text.renamed_from(), None);
        assert_eq!((text.name(), text.directory()), ("lib.rs", "src"));
    }

    #[test]
    fn word_pairs_align_edits_and_ignore_reflow() {
        let hunks = parse_patch("@@ -1 +1 @@\n-let red = keep(3);\n+let blue = keep(4);\n");
        assert_eq!(changed(&hunks, Side::Old, 1), ["red", "3"]);
        assert_eq!(changed(&hunks, Side::New, 1), ["blue", "4"]);

        let inserted = parse_patch(
            "@@ -1,2 +1,3 @@\n-first();\n-second();\n+inserted();\n+first();\n+second();\n",
        );
        assert!(changed(&inserted, Side::Old, 1).is_empty());
        assert_eq!(changed(&inserted, Side::New, 1), ["inserted();"]);

        let reflow =
            parse_patch("@@ -1,2 +1 @@\n-call(alpha,\n-    beta);\n+  call(alpha, beta);\n");
        assert!(word_changes(&reflow).is_empty());

        let added = parse_patch("@@ -0,0 +1 @@\n+fn new() {}\n");
        assert!(word_changes(&added).is_empty());

        let unicode = parse_patch("@@ -1 +1 @@\n-let café = 1;\n+let coffee = 1;\n");
        assert_eq!(changed(&unicode, Side::Old, 1), ["café"]);
    }

    #[test]
    fn change_blocks_keep_both_signs() {
        let stats = ChangeStats {
            added: 2,
            removed: 1,
        };
        assert_eq!(stats.blocks(), [1, 1, -1, 0, 0]);
        assert_eq!(ChangeStats::default().blocks(), [0; 5]);
    }

    fn two_hunks() -> Vec<Hunk> {
        // Hunk 1 covers new lines 5-8 (old 5-7), hunk 2 new 60-62 (old 59-61): 51 hidden lines.
        parse_patch("@@ -5,3 +5,4 @@\n a\n-b\n+B\n+B2\n c\n@@ -59,3 +60,3 @@\n x\n+y\n-z\n w\n")
    }

    #[test]
    fn gaps_count_hidden_lines_between_hunks() {
        let hunks = two_hunks();
        assert_eq!(
            gap(&hunks, 0, None),
            Some(Gap {
                new_start: 1,
                old_start: 1,
                hidden: 4
            })
        );
        assert_eq!(
            gap(&hunks, 1, None),
            Some(Gap {
                new_start: 9,
                old_start: 8,
                hidden: 51
            })
        );
        assert_eq!(
            gap(&hunks, 2, None),
            None,
            "trailing lines need the content"
        );
        assert_eq!(gap(&hunks, 2, Some(70)).unwrap().hidden, 8);
        assert_eq!(gap(&hunks, 2, Some(70)).unwrap().old_start, 62);
        // Deleting to the end of a file leaves an empty range naming the line before it.
        let tail = parse_patch("@@ -10,2 +9,0 @@\n-x\n-y\n");
        assert_eq!(gap(&tail, 0, None).unwrap().hidden, 9);
        assert_eq!(content_lines("a\nb\n"), ["a", "b"]);
        assert_eq!(content_lines("a\r\nb\r\n"), ["a", "b"]);
        let crlf = parse_patch("@@ -1 +1 @@\r\n-a\r\n+b\r\n");
        assert_eq!(crlf[0].lines[1].content, "b");
        // A malformed `+0,N` header must not underflow.
        let malformed = parse_patch("@@ -0,0 +0,2 @@\n+x\n+y\n");
        assert_eq!(gap(&malformed, 0, None).unwrap().hidden, 0);
        assert!(!items(&malformed, &Expansion::default(), Some(2)).is_empty());
        assert!(content_lines("").is_empty());
    }

    #[test]
    fn expansion_steps_match_the_web_diff_and_merge_adjacent_hunks() {
        let hunks = two_hunks();
        let mut expansion = Expansion::default();
        let gap1 = gap(&hunks, 1, None).unwrap();
        let headers = |expansion: &Expansion| {
            items(&hunks, expansion, None)
                .into_iter()
                .filter_map(|item| match item {
                    Item::Header { hunk, gap } => Some((hunk, gap.map(|(_, n)| n))),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(headers(&expansion), [(0, Some(4)), (1, Some(51))]);

        expansion.expand(gap1, 1, ExpandDirection::Up);
        expansion.expand(gap1, 1, ExpandDirection::Down);
        assert_eq!(expansion.revealed(1), (20, 20));
        assert_eq!(headers(&expansion), [(0, Some(4)), (1, Some(11))]);
        let shown = items(&hunks, &expansion, None);
        let context: Vec<_> = shown
            .iter()
            .filter_map(|item| match item {
                Item::Context { old, new } => Some((*old, *new)),
                _ => None,
            })
            .collect();
        assert_eq!(context.first(), Some(&(8, 9)));
        assert_eq!(
            context.last(),
            Some(&(58, 59)),
            "old numbers keep the gap's offset"
        );

        // Revealing the rest closes the gap: the second header disappears.
        expansion.expand(gap1, 1, ExpandDirection::Up);
        assert_eq!(headers(&expansion), [(0, Some(4))]);
        let lines: Vec<_> = items(&hunks, &expansion, None)
            .into_iter()
            .skip_while(|item| !matches!(item, Item::Line { hunk: 0, .. }))
            .collect();
        assert!(
            lines
                .iter()
                .all(|item| !matches!(item, Item::Header { .. })),
            "the hunks merge into one block"
        );
        assert_eq!(lines.len(), 5 + 51 + 4);

        expansion.expand(gap(&hunks, 0, None).unwrap(), 0, ExpandDirection::All);
        assert!(headers(&expansion).is_empty());
    }

    #[test]
    fn hunks_at_the_top_keep_a_plain_header_and_trailing_lines_grow_in_steps() {
        let hunks = parse_patch("@@ -1,2 +1,2 @@\n-a\n+A\n b\n");
        let mut expansion = Expansion::default();
        let shown = items(&hunks, &expansion, Some(45));
        assert_eq!(shown[0], Item::Header { hunk: 0, gap: None });
        assert_eq!(
            shown.last(),
            Some(&Item::Trailing {
                gap: 1,
                remaining: 43
            })
        );
        let trailing = gap(&hunks, 1, Some(45)).unwrap();
        expansion.expand(trailing, 1, ExpandDirection::Up);
        expansion.expand(trailing, 1, ExpandDirection::Up);
        assert_eq!(
            items(&hunks, &expansion, Some(45)).last(),
            Some(&Item::Trailing {
                gap: 1,
                remaining: 3
            })
        );
        expansion.expand(trailing, 1, ExpandDirection::Up);
        assert!(matches!(
            items(&hunks, &expansion, Some(45)).last(),
            Some(Item::Context { new: 45, old: 45 })
        ));
    }
}
