//! The changed-files tree beside the diff, adapted from Peeker's file navigation: folders
//! with compacted single-child paths, guides, change counts and blocks, viewed ticks, a filter
//! box and keyboard navigation.

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, HighlightStyle, Hsla, KeyBinding, ScrollStrategy, StyledText, Subscription,
    TextRun, UnderlineStyle, UniformListScrollHandle, Window, actions, div, prelude::*, px,
    relative, uniform_list,
};
use gpui_component::{
    Icon, IconName, Sizable,
    input::{Input, InputEvent, InputState},
};
use review_deck_core::github::models::PrFile;

use super::diff_model::{ChangeStats, FileStatus};
use crate::theme::{Palette, UI_FONT_FAMILY};
use crate::ui;

pub const KEY_CONTEXT: &str = "FileTree";
const FILTER_CONTEXT: &str = "FileTreeFilter";
const ROW_HEIGHT: f32 = 28.;
const TREE_STEP: f32 = 14.;

actions!(
    file_tree,
    [
        NextRow,
        PreviousRow,
        CollapseRow,
        ExpandRow,
        FocusDiff,
        ActivateRow,
        FocusFilter,
        LeaveFilter
    ]
);

pub fn bind_keys(cx: &mut App) {
    let tree = Some("FileTree && !Input");
    cx.bind_keys([
        KeyBinding::new("down", NextRow, tree),
        KeyBinding::new("j", NextRow, tree),
        KeyBinding::new("up", PreviousRow, tree),
        KeyBinding::new("k", PreviousRow, tree),
        KeyBinding::new("left", CollapseRow, tree),
        KeyBinding::new("h", CollapseRow, tree),
        KeyBinding::new("right", ExpandRow, tree),
        KeyBinding::new("l", FocusDiff, tree),
        KeyBinding::new("enter", ActivateRow, tree),
        KeyBinding::new("/", FocusFilter, tree),
        KeyBinding::new("escape", LeaveFilter, Some(FILTER_CONTEXT)),
        KeyBinding::new("enter", LeaveFilter, Some(FILTER_CONTEXT)),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileTreeEvent {
    /// The cursor or a click chose a file: select and scroll the diff to it, without expanding.
    Selected(String),
    /// Enter on a file: expand and scroll to it, and move focus into the diff.
    Opened(String),
    /// `l` away from a file: move focus into the diff.
    FocusDiff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeFile {
    pub path: String,
    pub status: FileStatus,
    pub stats: ChangeStats,
}

impl TreeFile {
    pub fn from_pr_file(file: &PrFile) -> Self {
        Self {
            path: file.filename.clone(),
            status: FileStatus::parse(&file.status),
            stats: ChangeStats {
                added: file.additions.max(0) as usize,
                removed: file.deletions.max(0) as usize,
            },
        }
    }

    fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// Case-insensitive; every whitespace-separated word must appear, as Peeker's filter.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    terms: Vec<String>,
}

impl Filter {
    pub fn new(value: &str) -> Self {
        Self {
            terms: value.split_whitespace().map(str::to_lowercase).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
    }

    pub fn matches(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.terms.iter().all(|term| text.contains(term))
    }

    /// Matched byte ranges of `text`, merged, for underlining.
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        if self.is_empty() {
            return Vec::new();
        }
        let folded = text.to_lowercase();
        let mut original = Vec::new();
        for (start, ch) in text.char_indices() {
            for lower in ch.to_lowercase() {
                original.extend(std::iter::repeat_n(
                    start..start + ch.len_utf8(),
                    lower.len_utf8(),
                ));
            }
        }
        let mut found = Vec::new();
        for term in &self.terms {
            for (start, _) in folded.match_indices(term) {
                found.push(original[start].start..original[start + term.len() - 1].end);
            }
        }
        found.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::new();
        for range in found {
            if let Some(last) = merged.last_mut().filter(|last| last.end >= range.start) {
                last.end = last.end.max(range.end);
            } else {
                merged.push(range);
            }
        }
        merged
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeRow {
    Directory {
        path: String,
        label: String,
        depth: usize,
        stats: ChangeStats,
        collapsed: bool,
    },
    File {
        index: usize,
        depth: usize,
    },
}

impl TreeRow {
    fn depth(&self) -> usize {
        match self {
            Self::Directory { depth, .. } | Self::File { depth, .. } => *depth,
        }
    }
}

#[derive(Default)]
struct Directory {
    path: String,
    directories: BTreeMap<String, Directory>,
    files: Vec<usize>,
    stats: ChangeStats,
}

/// Folders first, compacting single-child chains; a filter shows every match regardless of
/// collapsed folders without forgetting them.
pub fn tree_rows(
    files: &[TreeFile],
    collapsed: &HashSet<String>,
    filter: &Filter,
) -> (ChangeStats, Vec<TreeRow>) {
    let mut root = Directory::default();
    for (index, file) in files.iter().enumerate() {
        if !filter.matches(&file.path) {
            continue;
        }
        let mut node = &mut root;
        node.stats.add(file.stats);
        let mut path = String::new();
        let components: Vec<_> = file.path.split('/').collect();
        for component in &components[..components.len().saturating_sub(1)] {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(component);
            node = node
                .directories
                .entry((*component).into())
                .or_insert_with(|| Directory {
                    path: path.clone(),
                    ..Default::default()
                });
            node.stats.add(file.stats);
        }
        node.files.push(index);
    }
    fn visit(node: &Directory, depth: usize, collapsed: &HashSet<String>, rows: &mut Vec<TreeRow>) {
        for (name, directory) in &node.directories {
            let mut directory = directory;
            let mut label = name.clone();
            while directory.files.is_empty()
                && directory.directories.len() == 1
                && !collapsed.contains(&directory.path)
            {
                let (name, child) = directory.directories.first_key_value().expect("one child");
                label.push('/');
                label.push_str(name);
                directory = child;
            }
            let is_collapsed = collapsed.contains(&directory.path);
            rows.push(TreeRow::Directory {
                path: directory.path.clone(),
                label,
                depth,
                stats: directory.stats,
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                visit(directory, depth + 1, collapsed, rows);
            }
        }
        for &index in &node.files {
            rows.push(TreeRow::File { index, depth });
        }
    }
    let mut rows = Vec::new();
    if filter.is_empty() {
        visit(&root, 0, collapsed, &mut rows);
    } else {
        visit(&root, 0, &HashSet::new(), &mut rows);
    }
    (root.stats, rows)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guide {
    Line,
    Last,
    Blank,
}

/// Indent guides per row, from Peeker's navigation.
pub fn tree_guides(depths: &[usize]) -> Vec<Vec<Guide>> {
    let mut followed = Vec::new();
    let mut rows = Vec::with_capacity(depths.len());
    for &depth in depths.iter().rev() {
        rows.push(
            (0..depth)
                .map(|level| {
                    if followed.get(level + 1).copied().unwrap_or(false) {
                        Guide::Line
                    } else if level + 1 == depth {
                        Guide::Last
                    } else {
                        Guide::Blank
                    }
                })
                .collect(),
        );
        followed.resize(depth + 1, false);
        followed[depth] = true;
    }
    rows.reverse();
    rows
}

pub struct FileTree {
    focus: FocusHandle,
    files: Vec<TreeFile>,
    viewed: HashSet<String>,
    viewed_directories: HashSet<String>,
    collapsed: HashSet<String>,
    filter_input: Entity<InputState>,
    filter: Filter,
    rows: Vec<TreeRow>,
    guides: Vec<Vec<Guide>>,
    totals: ChangeStats,
    cursor: Option<usize>,
    selected: Option<String>,
    scroll: UniformListScrollHandle,
    /// [`Self::fit_width`], measured once per file list.
    fit: Cell<Option<f32>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl Focusable for FileTree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FileTree {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
        let subscriptions = vec![cx.subscribe(&filter_input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.filter = Filter::new(&input.read(cx).value());
                this.refresh(None);
                cx.notify();
            }
        })];
        Self {
            focus: cx.focus_handle(),
            files: Vec::new(),
            viewed: HashSet::new(),
            viewed_directories: HashSet::new(),
            collapsed: HashSet::new(),
            filter_input,
            filter: Filter::default(),
            rows: Vec::new(),
            guides: Vec::new(),
            totals: ChangeStats::default(),
            cursor: None,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            fit: Cell::new(None),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_files(&mut self, files: Vec<TreeFile>, cx: &mut Context<Self>) {
        self.fit.set(None);
        self.refresh(Some(files));
        self.refresh_viewed_directories();
        cx.notify();
    }

    pub fn set_viewed(&mut self, viewed: HashSet<String>, cx: &mut Context<Self>) {
        self.viewed = viewed;
        self.refresh_viewed_directories();
        cx.notify();
    }

    pub fn set_file_viewed(&mut self, path: &str, viewed: bool, cx: &mut Context<Self>) {
        if viewed {
            self.viewed.insert(path.to_owned());
        } else {
            self.viewed.remove(path);
        }
        self.refresh_viewed_directories();
        cx.notify();
    }

    /// Folders whose every file is viewed, computed when marks change rather than per row.
    fn refresh_viewed_directories(&mut self) {
        let mut directories: BTreeMap<&str, bool> = BTreeMap::new();
        for file in &self.files {
            let viewed = self.viewed.contains(&file.path);
            for (separator, _) in file.path.match_indices('/') {
                *directories.entry(&file.path[..separator]).or_insert(true) &= viewed;
            }
        }
        self.viewed_directories = directories
            .into_iter()
            .filter(|&(_, complete)| complete)
            .map(|(path, _)| path.to_owned())
            .collect();
    }

    pub fn is_directory_viewed(&self, path: &str) -> bool {
        self.viewed_directories.contains(path)
    }

    /// Follows the diff's selection without emitting, revealing the file's folders.
    pub fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        self.selected = Some(path.to_owned());
        let before = self.collapsed.len();
        self.collapsed.retain(|directory| {
            !path
                .strip_prefix(directory.as_str())
                .is_some_and(|suffix| suffix.starts_with('/'))
        });
        if self.collapsed.len() != before {
            self.refresh(None);
        }
        self.cursor = self.file_row(path);
        if let Some(row) = self.cursor {
            self.reveal_row(row);
        }
        cx.notify();
    }

    pub fn rows(&self) -> &[TreeRow] {
        &self.rows
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// The width that shows every row of the fully expanded tree untruncated, as its
    /// rows lay out: padding, guides, icons, name, change counts and status.
    pub fn fit_width(&self, window: &Window) -> f32 {
        if let Some(width) = self.fit.get() {
            return width;
        }
        let measure = |text: &str, size: f32| {
            let run = TextRun {
                len: text.len(),
                font: gpui::font(UI_FONT_FAMILY),
                color: gpui::black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(text.to_owned().into(), px(size), &[run], None)
                    .width,
            )
        };
        let stats = |stats: ChangeStats| {
            let parts: Vec<_> = [(stats.added, '+'), (stats.removed, '−')]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, sign)| measure(&format!("{sign}{n}"), 10.))
                .collect();
            parts.iter().sum::<f32>() + 4. * parts.len().saturating_sub(1) as f32
        };
        let (_, rows) = tree_rows(&self.files, &HashSet::new(), &Filter::default());
        // The list's `px_2`, a row's `pl_2` and `pr_1`, and the border.
        let chrome = 16. + 8. + 4. + 1.;
        let widest = rows
            .iter()
            .map(|row| match row {
                TreeRow::Directory { label, depth, .. } => {
                    *depth as f32 * TREE_STEP + 18. + 16. + 6. + measure(label, 13.) + 20.
                }
                TreeRow::File { index, depth } => {
                    let file = &self.files[*index];
                    *depth as f32 * TREE_STEP
                        + if *depth == 0 { 18. } else { 4. }
                        + 14.
                        + 6.
                        + measure(file.name(), 13.)
                        + 8.
                        + stats(file.stats)
                        + 20.
                }
            })
            .fold(0., f32::max);
        let width = (widest + chrome).ceil();
        self.fit.set(Some(width));
        width
    }

    fn file_row(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(
            |row| matches!(row, TreeRow::File { index, .. } if self.files[*index].path == path),
        )
    }

    fn refresh(&mut self, replacement: Option<Vec<TreeFile>>) {
        let cursor = self.cursor.and_then(|row| self.rows.get(row));
        let files = replacement.as_deref().unwrap_or(&self.files);
        let (totals, rows) = tree_rows(files, &self.collapsed, &self.filter);
        self.cursor = rows
            .iter()
            .position(|row| match (cursor, row) {
                (Some(TreeRow::Directory { path: a, .. }), TreeRow::Directory { path: b, .. }) => {
                    a == b
                }
                (Some(TreeRow::File { index: a, .. }), TreeRow::File { index: b, .. }) => {
                    self.files[*a].path == files[*b].path
                }
                (None, TreeRow::File { index, .. }) => {
                    self.selected.as_deref() == Some(files[*index].path.as_str())
                }
                _ => false,
            })
            .or_else(|| (!rows.is_empty() && cursor.is_some()).then_some(0));
        if let Some(files) = replacement {
            self.files = files;
        }
        let depths: Vec<_> = rows.iter().map(TreeRow::depth).collect();
        self.guides = tree_guides(&depths);
        self.totals = totals;
        self.rows = rows;
    }

    fn reveal_row(&self, row: usize) {
        // Non-strict scrolling leaves fully visible rows alone. Offscreen rows go
        // to the nearest edge instead of jumping to the middle of the viewport.
        let top = -self.scroll.0.borrow().base_handle.offset().y;
        let strategy = if px(row as f32 * ROW_HEIGHT) < top {
            ScrollStrategy::Top
        } else {
            ScrollStrategy::Bottom
        };
        self.scroll.scroll_to_item(row, strategy);
    }

    fn toggle_directory(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        self.refresh(None);
        cx.notify();
    }

    fn choose(&mut self, row: usize, open: bool, cx: &mut Context<Self>) {
        self.cursor = Some(row);
        self.reveal_row(row);
        match self.rows.get(row).cloned() {
            Some(TreeRow::File { index, .. }) => {
                let path = self.files[index].path.clone();
                self.selected = Some(path.clone());
                cx.emit(if open {
                    FileTreeEvent::Opened(path)
                } else {
                    FileTreeEvent::Selected(path)
                });
            }
            Some(TreeRow::Directory { path, .. }) if open => self.toggle_directory(&path, cx),
            _ => {}
        }
        cx.notify();
    }

    fn move_cursor(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let row = self.cursor.map_or(0, |row| {
            if forward {
                (row + 1).min(self.rows.len() - 1)
            } else {
                row.saturating_sub(1)
            }
        });
        self.choose(row, false, cx);
    }

    /// `l`: opens the file under the cursor in the diff, or just moves focus there.
    fn focus_diff(&mut self, cx: &mut Context<Self>) {
        match self
            .cursor
            .and_then(|row| self.rows.get(row).map(|kind| (row, kind)))
        {
            Some((row, TreeRow::File { .. })) => self.choose(row, true, cx),
            _ => cx.emit(FileTreeEvent::FocusDiff),
        }
    }

    fn horizontal(&mut self, expand: bool, cx: &mut Context<Self>) {
        let Some(index) = self.cursor else {
            return;
        };
        let Some(row) = self.rows.get(index).cloned() else {
            return;
        };
        if let TreeRow::Directory {
            ref path,
            collapsed,
            ..
        } = row
            && collapsed == expand
        {
            self.toggle_directory(path, cx);
            return;
        }
        if expand {
            match row {
                TreeRow::File { .. } => self.choose(index, true, cx),
                TreeRow::Directory { .. } if index + 1 < self.rows.len() => {
                    self.move_cursor(true, cx)
                }
                TreeRow::Directory { .. } => {}
            }
        } else if let Some(parent) = self.rows[..index].iter().rposition(
            |candidate| matches!(candidate, TreeRow::Directory { depth, .. } if *depth < row.depth()),
        ) {
            self.cursor = Some(parent);
            self.reveal_row(parent);
            cx.notify();
        }
    }

    fn render_row(&self, row_index: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::current(cx);
        let focused = self.focus.is_focused(window);
        let guides = self
            .guides
            .get(row_index)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let Some(entry) = self.rows.get(row_index).cloned() else {
            return div().into_any_element();
        };
        match entry {
            TreeRow::Directory {
                path,
                label,
                stats,
                collapsed,
                ..
            } => {
                let complete = self.viewed_directories.contains(&path);
                div()
                    .id(("directory", row_index))
                    .debug_selector(move || format!("tree-directory-{row_index}"))
                    .flex()
                    .items_center()
                    .h(px(ROW_HEIGHT))
                    .w_full()
                    .pl_2()
                    .pr_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(p.raised))
                    .when(focused && self.cursor == Some(row_index), |row| {
                        row.bg(p.selected)
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.focus.focus(window);
                        this.cursor = Some(row_index);
                        this.toggle_directory(&path, cx);
                    }))
                    .child(guide_cells(guides, p.border_subtle))
                    .child(
                        div().w(px(18.)).flex_shrink_0().child(
                            Icon::new(if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size_3()
                            .text_color(p.muted),
                        ),
                    )
                    .child(
                        Icon::new(if collapsed {
                            IconName::FolderClosed
                        } else {
                            IconName::FolderOpen
                        })
                        .size_4()
                        .text_color(p.accent),
                    )
                    .child(
                        folder_label(&label, &self.filter)
                            .flex_1()
                            .ml(px(6.))
                            .text_color(p.muted),
                    )
                    .when(collapsed, |row| row.child(stats_label(stats, p)))
                    .when(complete, |row| {
                        row.child(
                            div()
                                .w(px(20.))
                                .flex_shrink_0()
                                .flex()
                                .justify_center()
                                .child(Icon::new(IconName::Check).size_3().text_color(p.muted)),
                        )
                    })
                    .into_any_element()
            }
            TreeRow::File { index, .. } => {
                let file = &self.files[index];
                let viewed = self.viewed.contains(&file.path);
                let selected = if focused {
                    self.cursor == Some(row_index)
                } else {
                    self.selected.as_deref() == Some(file.path.as_str())
                };
                let solid = selected && focused;
                let rp = if solid {
                    Palette {
                        text: p.background,
                        muted: p.background.opacity(0.7),
                        accent: p.background.opacity(0.7),
                        added: p.selected_added,
                        deleted: p.selected_deleted,
                        added_mark: p.selected_added,
                        deleted_mark: p.selected_deleted,
                        border_subtle: p.background.opacity(0.35),
                        ..p
                    }
                } else if viewed && !selected {
                    Palette {
                        text: p.muted,
                        accent: p.muted,
                        added: p.muted,
                        deleted: p.muted,
                        added_mark: p.muted,
                        deleted_mark: p.muted,
                        ..p
                    }
                } else {
                    p
                };
                let path = file.path.clone();
                div()
                    .id(("file", index))
                    .debug_selector(move || format!("tree-file-{index}"))
                    .flex()
                    .items_center()
                    .h(px(ROW_HEIGHT))
                    .w_full()
                    .pl_2()
                    .pr_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(rp.text)
                    .when(selected, |row| {
                        row.bg(p.text.opacity(if solid { 1. } else { 0.1 }))
                    })
                    .when(!selected, |row| {
                        row.hover(|style| style.bg(p.text.opacity(0.05)))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.focus.focus(window);
                        this.cursor = Some(row_index);
                        this.selected = Some(path.clone());
                        cx.emit(FileTreeEvent::Selected(path.clone()));
                        cx.notify();
                    }))
                    .child(guide_cells(guides, rp.border_subtle))
                    .child(
                        div()
                            .w(px(if guides.is_empty() { 18. } else { 4. }))
                            .flex_shrink_0(),
                    )
                    .child(
                        crate::file_icons::file_icon(&file.path)
                            .when(viewed && !selected, |icon| icon.opacity(0.55)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .ml(px(6.))
                            .mr(px(8.))
                            .child(matched(file.name(), &self.filter)),
                    )
                    .child(stats_label(file.stats, rp))
                    .child(
                        div()
                            .w(px(20.))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .text_size(px(11.))
                            .text_color(match file.status {
                                FileStatus::Added => rp.added_mark,
                                FileStatus::Removed => rp.deleted_mark,
                                _ => rp.accent,
                            })
                            .child(if viewed {
                                Icon::new(IconName::Check)
                                    .size_3()
                                    .text_color(rp.added_mark)
                                    .into_any_element()
                            } else {
                                div().child(file.status.letter()).into_any_element()
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for FileTree {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let shown = self
            .rows
            .iter()
            .filter(|row| matches!(row, TreeRow::File { .. }))
            .count();
        let filtering = !self.filter.is_empty();
        div()
            .debug_selector(|| "file-tree".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextRow, _, cx| this.move_cursor(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousRow, _, cx| this.move_cursor(false, cx)))
            .on_action(cx.listener(|this, _: &CollapseRow, _, cx| this.horizontal(false, cx)))
            .on_action(cx.listener(|this, _: &ExpandRow, _, cx| this.horizontal(true, cx)))
            .on_action(cx.listener(|this, _: &FocusDiff, _, cx| this.focus_diff(cx)))
            .on_action(cx.listener(|this, _: &ActivateRow, _, cx| {
                if let Some(row) = this.cursor {
                    this.choose(row, true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                this.filter_input
                    .update(cx, |input, cx| input.focus(window, cx));
            }))
            .on_action(cx.listener(|this, _: &LeaveFilter, window, cx| {
                this.focus.focus(window);
                if this.cursor.is_none() && !this.rows.is_empty() {
                    this.cursor = Some(0);
                }
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .text_color(p.text)
            .text_size(px(13.))
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(ui::PANE_HEADER_HEIGHT))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .text_size(px(12.))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Files"))
                    .child(
                        div()
                            .px_1()
                            .rounded_md()
                            .bg(p.raised)
                            .text_size(px(10.))
                            .child(if filtering {
                                format!("{shown}/{}", self.files.len())
                            } else {
                                self.files.len().to_string()
                            }),
                    )
                    .child(div().flex_1())
                    .child(stats_label(self.totals, p)),
            )
            .child(
                div()
                    .key_context(FILTER_CONTEXT)
                    .flex_shrink_0()
                    .px_2()
                    .pt_2()
                    .child(
                        Input::new(&self.filter_input)
                            .small()
                            .prefix(Icon::new(IconName::Search).size_3().text_color(p.muted))
                            .cleanable(true),
                    ),
            )
            .when(filtering && shown == 0, |panel| {
                panel.child(ui::empty_state(
                    "No matching files",
                    "Every word of the filter must appear in the path.",
                    p.muted,
                ))
            })
            .child(
                uniform_list(
                    "file-tree-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        range
                            .map(|index| this.render_row(index, window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full()
                .track_scroll(self.scroll.clone())
                .px_2()
                .py_2(),
            )
    }
}

fn stats_label(stats: ChangeStats, p: Palette) -> AnyElement {
    let mut group = div()
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(10.))
        .flex_shrink_0();
    if stats.added > 0 {
        group = group.child(div().text_color(p.added).child(format!("+{}", stats.added)));
    }
    if stats.removed > 0 {
        group = group.child(
            div()
                .text_color(p.deleted)
                .child(format!("−{}", stats.removed)),
        );
    }
    group.into_any_element()
}

fn highlighted(text: &str, ranges: Vec<Range<usize>>) -> StyledText {
    let highlights = ranges.into_iter().map(|range| {
        (
            range,
            HighlightStyle {
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                }),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
        )
    });
    StyledText::new(text.to_owned()).with_highlights(highlights)
}

fn matched(text: &str, filter: &Filter) -> StyledText {
    highlighted(text, filter.ranges(text))
}

fn clipped(ranges: &[Range<usize>], part: Range<usize>) -> Vec<Range<usize>> {
    ranges
        .iter()
        .filter_map(|range| {
            let start = range.start.max(part.start);
            let end = range.end.min(part.end);
            (start < end).then_some(start - part.start..end - part.start)
        })
        .collect()
}

// Keep the final folder visible while the leading path gives up its space.
fn folder_label(text: &str, filter: &Filter) -> Div {
    let label = div().flex().min_w_0().overflow_hidden().whitespace_nowrap();
    match text.rfind('/') {
        Some(split) => {
            let split = split + 1;
            let ranges = filter.ranges(text);
            label
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(highlighted(&text[..split], clipped(&ranges, 0..split))),
                )
                .child(div().flex_shrink_0().child(highlighted(
                    &text[split..],
                    clipped(&ranges, split..text.len()),
                )))
        }
        None => label.child(div().min_w_0().truncate().child(matched(text, filter))),
    }
}

fn guide_cells(guides: &[Guide], color: Hsla) -> Div {
    div()
        .flex()
        .h_full()
        .flex_shrink_0()
        .children(guides.iter().map(|guide| {
            div()
                .relative()
                .w(px(TREE_STEP))
                .h_full()
                .when(*guide != Guide::Blank, |cell| {
                    cell.child(
                        div()
                            .absolute()
                            .left(px(6.))
                            .top_0()
                            .w(px(1.))
                            .h(if *guide == Guide::Last {
                                relative(0.5)
                            } else {
                                relative(1.)
                            })
                            .bg(color),
                    )
                })
                .when(*guide == Guide::Last, |cell| {
                    cell.child(
                        div()
                            .absolute()
                            .left(px(6.))
                            .right_0()
                            .top(relative(0.5))
                            .h(px(1.))
                            .bg(color),
                    )
                })
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn file(path: &str) -> TreeFile {
        TreeFile {
            path: path.into(),
            status: FileStatus::Modified,
            stats: ChangeStats {
                added: 2,
                removed: 1,
            },
        }
    }

    fn files() -> Vec<TreeFile> {
        vec![
            file("pkg/venue/health.rs"),
            file("pkg/models/health.rs"),
            file("pkg/venue/risk.rs"),
            file("README.md"),
        ]
    }

    fn file_indices(rows: &[TreeRow]) -> Vec<usize> {
        rows.iter()
            .filter_map(|row| match row {
                TreeRow::File { index, .. } => Some(*index),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn folders_roll_up_totals_and_compact_single_children() {
        let (totals, rows) = tree_rows(&files(), &HashSet::new(), &Filter::default());
        assert_eq!(totals.added, 8);
        assert!(matches!(&rows[0], TreeRow::Directory { label, depth: 0, .. } if label == "pkg"));
        assert_eq!(file_indices(&rows), [1, 0, 2, 3]);
        let collapsed = HashSet::from(["pkg".to_owned()]);
        let (_, rows) = tree_rows(&files(), &collapsed, &Filter::default());
        assert_eq!(rows.len(), 2);
        let compact = [file("a/b/c/d.rs")];
        let (_, rows) = tree_rows(&compact, &HashSet::new(), &Filter::default());
        assert!(
            matches!(&rows[0], TreeRow::Directory { label, path, .. } if label == "a/b/c" && path == "a/b/c")
        );
    }

    #[test]
    fn filters_match_every_word_ignoring_case_and_collapsed_folders() {
        let collapsed = HashSet::from(["pkg/venue".to_owned()]);
        let (stats, rows) = tree_rows(&files(), &collapsed, &Filter::new("VENUE health"));
        assert_eq!(file_indices(&rows), [0]);
        assert_eq!(stats.added, 2);
        assert!(rows.iter().all(|row| !matches!(
            row,
            TreeRow::Directory {
                collapsed: true,
                ..
            }
        )));
        assert_eq!(
            Filter::new("ven HEA").ranges("pkg/venue/health"),
            [4..7, 10..13]
        );
        let (_, none) = tree_rows(&files(), &collapsed, &Filter::new("venue models"));
        assert!(none.is_empty());
    }

    #[test]
    fn guides_draw_lines_until_the_last_sibling() {
        assert_eq!(
            tree_guides(&[0, 1, 1, 0]),
            [vec![], vec![Guide::Line], vec![Guide::Last], vec![]]
        );
    }

    fn open(cx: &mut TestAppContext) -> (Entity<FileTree>, &mut VisualTestContext) {
        cx.update(crate::initialize_ui);
        let slot = Rc::new(RefCell::new(None));
        let inner = slot.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let tree = cx.new(|cx| FileTree::new(window, cx));
            *inner.borrow_mut() = Some(tree.clone());
            gpui_component::Root::new(tree, window, cx)
        });
        let tree = slot.borrow().clone().unwrap();
        tree.update(cx, |tree, cx| tree.set_files(files(), cx));
        cx.run_until_parked();
        (tree, cx)
    }

    #[gpui::test]
    fn fit_width_grows_with_the_longest_name_and_ignores_filters(cx: &mut TestAppContext) {
        let (tree, cx) = open(cx);
        let fit = |tree: &Entity<FileTree>, cx: &mut VisualTestContext| {
            cx.update(|window, cx| tree.read(cx).fit_width(window))
        };
        let short = fit(&tree, cx);
        assert!(short > 100., "{short}");
        tree.update(cx, |tree, cx| {
            let mut files = tree.files.clone();
            files.push(file("pkg/venue/a_much_longer_file_name_than_the_others.rs"));
            tree.set_files(files, cx);
        });
        let long = fit(&tree, cx);
        assert!(long > short + 100., "{short} -> {long}");
        // Filtering or collapsing keeps the width the full tree needs.
        cx.update(|window, cx| tree.read(cx).focus.focus(window));
        cx.simulate_keystrokes("/");
        cx.simulate_input("health");
        assert_eq!(fit(&tree, cx), long);
    }

    #[gpui::test]
    fn folders_tick_once_every_file_inside_is_viewed(cx: &mut TestAppContext) {
        let (tree, cx) = open(cx);
        tree.update(cx, |tree, cx| {
            tree.set_file_viewed("pkg/venue/health.rs", true, cx);
            assert!(!tree.is_directory_viewed("pkg/venue"));
            tree.set_file_viewed("pkg/venue/risk.rs", true, cx);
            assert!(tree.is_directory_viewed("pkg/venue"));
            assert!(!tree.is_directory_viewed("pkg"));
            tree.set_viewed(HashSet::new(), cx);
            assert!(!tree.is_directory_viewed("pkg/venue"));
        });
    }

    #[gpui::test]
    fn typing_a_filter_narrows_the_rows(cx: &mut TestAppContext) {
        let (tree, cx) = open(cx);
        cx.update(|window, cx| tree.read(cx).focus.focus(window));
        cx.simulate_keystrokes("/");
        cx.simulate_input("RISK");
        tree.read_with(cx, |tree, _| assert_eq!(file_indices(tree.rows()), [2]));
        cx.simulate_keystrokes("enter");
        cx.simulate_keystrokes("j");
        tree.read_with(cx, |tree, _| {
            assert_eq!(tree.selected(), Some("pkg/venue/risk.rs"))
        });
    }

    #[gpui::test]
    fn enter_opens_the_same_file_after_a_reorder(cx: &mut TestAppContext) {
        let (tree, cx) = open(cx);
        let opened = Rc::new(RefCell::new(None));
        let sink = opened.clone();
        cx.update(|window, cx| {
            tree.read(cx).focus.focus(window);
            cx.subscribe(&tree, move |_, event: &FileTreeEvent, _| {
                if let FileTreeEvent::Opened(path) = event {
                    *sink.borrow_mut() = Some(path.clone());
                }
            })
            .detach();
        });
        cx.simulate_keystrokes("j j j");
        tree.update(cx, |tree, cx| {
            let mut reordered = files();
            reordered.reverse();
            tree.set_files(reordered, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        assert_eq!(opened.borrow().as_deref(), Some("pkg/models/health.rs"));
    }

    #[gpui::test]
    fn reveal_keeps_visible_files_still_and_scrolls_to_the_near_edge(cx: &mut TestAppContext) {
        let (tree, cx) = open(cx);
        tree.update(cx, |tree, cx| {
            tree.set_files(
                (0..100)
                    .map(|row| file(&format!("file-{row:02}.rs")))
                    .collect(),
                cx,
            );
            tree.scroll.scroll_to_item_strict(40, ScrollStrategy::Top);
        });
        cx.run_until_parked();
        let visible = cx.debug_bounds("tree-file-43").expect("row is visible");
        tree.update(cx, |tree, cx| tree.reveal("file-43.rs", cx));
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("tree-file-43"), Some(visible));

        tree.update(cx, |tree, cx| tree.reveal("file-75.rs", cx));
        cx.run_until_parked();
        let row = cx.debug_bounds("tree-file-75").expect("row was revealed");
        let viewport = cx.debug_bounds("file-tree").unwrap();
        assert!((viewport.bottom() - row.bottom()).abs() < px(ROW_HEIGHT));
    }

    #[gpui::test]
    fn keys_walk_rows_fold_folders_and_open_files(cx: &mut TestAppContext) {
        let (tree, cx) = open(cx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        cx.update(|window, cx| {
            tree.read(cx).focus.focus(window);
            cx.subscribe(&tree, move |_, event: &FileTreeEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach();
        });
        // Rows: pkg, models, health(1), venue, health(0), risk(2), README(3).
        cx.simulate_keystrokes("j j j");
        assert_eq!(
            events.borrow().last(),
            Some(&FileTreeEvent::Selected("pkg/models/health.rs".into()))
        );
        cx.simulate_keystrokes("h");
        tree.read_with(cx, |tree, _| assert_eq!(tree.cursor(), Some(1)));
        cx.simulate_keystrokes("h");
        tree.read_with(cx, |tree, _| {
            assert!(matches!(
                &tree.rows()[1],
                TreeRow::Directory {
                    collapsed: true,
                    ..
                }
            ));
            assert_eq!(tree.rows().len(), 6);
        });
        cx.simulate_keystrokes("right right");
        tree.read_with(cx, |tree, _| {
            assert_eq!(tree.rows().len(), 7);
            assert_eq!(tree.cursor(), Some(2));
        });
        cx.simulate_keystrokes("down down down down enter");
        assert_eq!(
            events.borrow().last(),
            Some(&FileTreeEvent::Opened("README.md".into()))
        );
        cx.simulate_keystrokes("k k k up");
        tree.read_with(cx, |tree, _| assert_eq!(tree.cursor(), Some(2)));

        // l hands focus to the diff: opening a file, or as is from a folder.
        cx.simulate_keystrokes("l");
        assert_eq!(
            events.borrow().last(),
            Some(&FileTreeEvent::Opened("pkg/models/health.rs".into()))
        );
        cx.simulate_keystrokes("k k l");
        assert_eq!(events.borrow().last(), Some(&FileTreeEvent::FocusDiff));
    }
}
