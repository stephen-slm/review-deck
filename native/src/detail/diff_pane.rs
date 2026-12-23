//! The pull request diff: a virtualized list of file cards with unified or split rows.
//!
//! Behaviour follows `frontend/src/components/pr/DiffView.tsx`; rendering, sticky headers,
//! word highlights and search are adapted from Peeker's native `Review::render_diff`. The pane
//! is its own entity so scroll frames re-render only the diff, as Peeker's `DiffPane`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    HighlightStyle, KeyBinding, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, ScrollHandle, SharedString, StyledText, Subscription, Window, actions,
    canvas, combine_highlights, div, list, pattern_slash, point, prelude::*, px, relative, rgb,
};
use gpui_component::{
    Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    scroll::Scrollbar,
};
use review_deck_core::github::models::PrFile;

use super::diff_model::{
    self, Body, ChangeStats, ExpandDirection, FileDiff, FileStatus, Item, LineKind, Side,
};
use super::presentation::{ContentPresentation, FilePresentation, PreparedLine};
use super::search::LiteralSearch;
use super::viewed::{MemoryViewedStore, ViewedStore};
use crate::theme::{ActiveTheme, CODE_FONT, CODE_TEXT_SIZE, ColorTheme, Palette, UI_TEXT_SIZE};
use crate::ui;

pub const KEY_CONTEXT: &str = "DiffPane";
const SEARCH_CONTEXT: &str = "DiffSearch";
const CODE_LINE_HEIGHT: f32 = 20.;
const CODE_DIGIT_WIDTH: f32 = CODE_TEXT_SIZE * 0.6;
pub const FILE_HEADER_HEIGHT: f32 = 38.;
const PINNED_HEADER_INSET: f32 = 12.;
const CARD_INSET: f32 = 12.;
/// DiffView.tsx expands the first 20 files and collapses the rest for performance.
const AUTO_EXPANDED_FILES: usize = 20;
/// How far the arrow keys scroll: three code lines.
const LINE_STEP: f32 = CODE_LINE_HEIGHT * 3.;
/// Where `j`/`k` leave a hunk header: below the pinned file header, with some breathing room.
const HUNK_TARGET: f32 = FILE_HEADER_HEIGHT + PINNED_HEADER_INSET + 24.;

actions!(
    diff_pane,
    [
        ToggleSelectedFile,
        NextFile,
        PreviousFile,
        NextHunk,
        PreviousHunk,
        HalfPageDown,
        HalfPageUp,
        LinesDown,
        LinesUp,
        DiffTop,
        DiffBottom,
        FocusTree,
        ToggleFocusMode,
        Find,
        NextMatch,
        PreviousMatch,
        CloseSearch
    ]
);

pub fn bind_keys(cx: &mut App) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let pane = Some("DiffPane && !Input");
    cx.bind_keys([
        // Space as PRDetailPage's files tab; z and Enter as Peeker.
        KeyBinding::new("space", ToggleSelectedFile, pane),
        KeyBinding::new("z", ToggleSelectedFile, pane),
        KeyBinding::new("enter", ToggleSelectedFile, pane),
        // j/k step through hunks, Shift+J/K through files, Ctrl+D/U by half a page and the
        // arrows by a few lines; h hands focus back to the file tree.
        KeyBinding::new("j", NextHunk, pane),
        KeyBinding::new("k", PreviousHunk, pane),
        KeyBinding::new("shift-j", NextFile, pane),
        KeyBinding::new("shift-k", PreviousFile, pane),
        KeyBinding::new("ctrl-d", HalfPageDown, pane),
        KeyBinding::new("ctrl-u", HalfPageUp, pane),
        KeyBinding::new("down", LinesDown, pane),
        KeyBinding::new("up", LinesUp, pane),
        KeyBinding::new("g g", DiffTop, pane),
        KeyBinding::new("shift-g", DiffBottom, pane),
        KeyBinding::new("h", FocusTree, pane),
        KeyBinding::new("shift-f", ToggleFocusMode, pane),
        KeyBinding::new(&format!("{modifier}-f"), Find, Some(KEY_CONTEXT)),
        KeyBinding::new(&format!("{modifier}-g"), NextMatch, Some(KEY_CONTEXT)),
        KeyBinding::new(
            &format!("{modifier}-shift-g"),
            PreviousMatch,
            Some(KEY_CONTEXT),
        ),
        KeyBinding::new("enter", NextMatch, Some(SEARCH_CONTEXT)),
        KeyBinding::new("shift-enter", PreviousMatch, Some(SEARCH_CONTEXT)),
        KeyBinding::new("escape", CloseSearch, Some(SEARCH_CONTEXT)),
    ]);
}

/// Identifies one request from a particular published diff, even when a later diff
/// requests content for the same path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextRequest {
    path: Arc<str>,
    head: Arc<str>,
    revision: u64,
    id: u64,
}

impl ContextRequest {
    pub(super) fn path(&self) -> &str {
        &self.path
    }

    pub(super) fn head(&self) -> &str {
        &self.head
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffPaneEvent {
    /// The file set has been parsed and can be selected or scrolled to.
    FilesInstalled,
    /// The immutable head content is needed to show hidden lines.
    ExpandContext(ContextRequest),
    /// Lines chosen by click or drag, for a review comment.
    LineSelected {
        path: String,
        side: Side,
        start_line: u32,
        end_line: u32,
    },
    ViewedChanged {
        path: String,
        viewed: bool,
    },
    FileSelected {
        path: String,
    },
    SinceLastReviewToggled(bool),
    /// `h`: move focus back to the file tree.
    FocusTree,
    FocusModeChanged,
}

/// Where an inline block sits: below a diff line, or below the file header when the line is
/// not in the diff (outdated comments, file-level AI findings).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockAnchor {
    Line { path: String, side: Side, line: u32 },
    File { path: String },
}

impl BlockAnchor {
    pub fn path(&self) -> &str {
        match self {
            Self::Line { path, .. } | Self::File { path } => path,
        }
    }
}

pub type BlockId = u64;
/// Search matches in one cell: the match's index and its byte range.
type SearchRanges = Vec<(usize, Range<usize>)>;
pub type BlockRenderer = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

struct InlineBlock {
    anchor: BlockAnchor,
    render: BlockRenderer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineSelection {
    pub path: String,
    /// GitHub comments cannot span hunks, so a selection stays inside one.
    pub hunk: usize,
    pub side: Side,
    pub start_line: u32,
    pub end_line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pivot {
    file: usize,
    hunk: usize,
    side: Side,
    line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CodeLine {
    kind: LineKind,
    number: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiffRow {
    File(usize),
    Message(usize),
    Hunk {
        file: usize,
        hunk: usize,
        gap: Option<(usize, u32)>,
        loading: bool,
    },
    /// `hunk` is `None` for revealed context, which GitHub does not accept comments on.
    Code {
        file: usize,
        hunk: Option<usize>,
        old: Option<CodeLine>,
        new: Option<CodeLine>,
    },
    NoNewline {
        file: usize,
        old: bool,
    },
    Trailing {
        file: usize,
        gap: usize,
        remaining: u32,
        loading: bool,
    },
    Block(BlockId),
    FileEnd(usize),
    ScrollEnd,
}

struct PaneFile {
    diff: Arc<FileDiff>,
    presentation: Arc<FilePresentation>,
    expansion: diff_model::Expansion,
    content: Option<Arc<ContentPresentation>>,
    pending: Vec<(usize, ExpandDirection)>,
    request: Option<u64>,
}

impl PaneFile {
    fn total_lines(&self) -> Option<u32> {
        self.content
            .as_ref()
            .map(|content| content.lines.len() as u32)
    }

    fn digits(&self) -> u32 {
        let max = self
            .diff
            .max_line()
            .max(self.total_lines().unwrap_or(0))
            .max(1);
        (max.ilog10() + 1).max(3)
    }
}

/// A file header row and the row that closes its card.
#[derive(Clone, Copy, Debug)]
struct Section {
    header: usize,
    end: usize,
    file: usize,
}

pub struct DiffPane {
    focus: FocusHandle,
    files: Vec<PaneFile>,
    expanded: HashSet<String>,
    auto_expanded: bool,
    /// Viewed paths as of the last install; `None` before the first.
    seen_viewed: Option<HashSet<String>>,
    viewed_store: Arc<dyn ViewedStore>,
    read_only: bool,
    viewed: HashSet<String>,
    selected: Option<usize>,
    split: bool,
    wrap: bool,
    word_highlights: bool,
    focus_mode: bool,
    rows: Vec<DiffRow>,
    sections: Vec<Section>,
    list: ListState,
    horizontal: ScrollHandle,
    content_width: f32,
    scroll_end_height: Pixels,
    blocks: BTreeMap<BlockId, InlineBlock>,
    next_block: BlockId,
    selection: Option<LineSelection>,
    drag: Option<Pivot>,
    search_input: Entity<InputState>,
    show_search: bool,
    match_case: bool,
    matches: Vec<usize>,
    search_ranges: HashMap<(usize, Side), SearchRanges>,
    match_index: usize,
    loading: bool,
    preparing: bool,
    error: Option<String>,
    generation: u64,
    revision: u64,
    head: Arc<str>,
    source_files: Arc<Vec<PrFile>>,
    context_head: Option<Arc<str>>,
    next_context_request: u64,
    editor_project: Option<String>,
    since_last_review: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DiffPaneEvent> for DiffPane {}

impl Focusable for DiffPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn color_theme(cx: &App) -> ColorTheme {
    cx.try_global::<ActiveTheme>()
        .copied()
        .unwrap_or_default()
        .0
}

struct PreparedFile {
    diff: Arc<FileDiff>,
    presentation: Arc<FilePresentation>,
    previous_index: Option<usize>,
}

fn file_matches_head(file: &PrFile, head: &str) -> bool {
    file.content_head
        .as_deref()
        .is_none_or(|actual| actual == head)
}

fn prepare(files: &[PrFile], reused: Vec<Option<PreparedFile>>) -> Vec<PreparedFile> {
    let one = |(file, reused): (&PrFile, Option<PreparedFile>)| {
        reused.unwrap_or_else(|| {
            let diff = FileDiff::from_pr_file(file);
            let presentation = FilePresentation::new(&diff);
            PreparedFile {
                diff: Arc::new(diff),
                presentation: Arc::new(presentation),
                previous_index: None,
            }
        })
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(reused.iter().filter(|entry| entry.is_none()).count());
    let files = files.iter().zip(reused);
    if workers <= 1 {
        return files.map(one).collect();
    }
    // Hand out files one at a time: highlighting cost follows file size, as Peeker.
    let queue = std::sync::Mutex::new(files.enumerate());
    let mut prepared: Vec<_> = std::thread::scope(|scope| {
        let tasks: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let next = queue.lock().expect("diff preparation queue").next();
                        match next {
                            Some((index, file)) => out.push((index, one(file))),
                            None => break,
                        }
                    }
                    out
                })
            })
            .collect();
        tasks
            .into_iter()
            .flat_map(|task| task.join().expect("diff preparation worker"))
            .collect()
    });
    prepared.sort_by_key(|(index, _)| *index);
    prepared.into_iter().map(|(_, file)| file).collect()
}

impl DiffPane {
    pub fn new(
        viewed_store: Arc<dyn ViewedStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in diff"));
        let subscriptions = vec![
            cx.subscribe(&search_input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search(cx);
                    if let Some(&row) = this.matches.first() {
                        this.reveal_row(row);
                        this.select_file_at_row(row, cx);
                    }
                }
            }),
        ];
        let viewed = viewed_store.viewed();
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        let pane = cx.entity().downgrade();
        list.set_scroll_handler(move |_, _, cx| {
            let pane = pane.clone();
            // Read the list offset after GPUI releases its mutable list borrow.
            cx.defer(move |cx| {
                pane.update(cx, |pane, cx| pane.select_scroll_file(cx)).ok();
            });
        });
        Self {
            focus: cx.focus_handle(),
            files: Vec::new(),
            expanded: HashSet::new(),
            auto_expanded: false,
            seen_viewed: None,
            viewed_store,
            read_only: false,
            viewed,
            selected: None,
            split: false,
            // DiffView.tsx wraps long lines; the toolbar switches to horizontal scrolling.
            wrap: true,
            word_highlights: true,
            focus_mode: false,
            rows: Vec::new(),
            sections: Vec::new(),
            list,
            horizontal: ScrollHandle::new(),
            content_width: 0.,
            scroll_end_height: px(0.),
            blocks: BTreeMap::new(),
            next_block: 1,
            selection: None,
            drag: None,
            search_input,
            show_search: false,
            match_case: false,
            matches: Vec::new(),
            search_ranges: HashMap::new(),
            match_index: 0,
            loading: false,
            preparing: false,
            error: None,
            generation: 0,
            revision: 0,
            head: Arc::from(""),
            source_files: Arc::default(),
            context_head: None,
            next_context_request: 0,
            editor_project: None,
            since_last_review: None,
            _subscriptions: subscriptions,
        }
    }

    // ---- Data ---------------------------------------------------------------------------

    pub(super) fn new_read_only(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut pane = Self::new(Arc::new(MemoryViewedStore::default()), window, cx);
        pane.read_only = true;
        pane
    }

    pub(super) fn has_installed(&self, files: &Arc<Vec<PrFile>>) -> bool {
        !self.loading && !self.preparing && Arc::ptr_eq(&self.source_files, files)
    }

    /// Replaces the files, reusing parsed and highlighted data for unchanged patches.
    pub(super) fn set_files(
        &mut self,
        head: Arc<str>,
        files: Arc<Vec<PrFile>>,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        self.preparing = true;
        self.loading = false;
        self.error = None;
        let previous: HashMap<_, _> = self
            .source_files
            .iter()
            .enumerate()
            .map(|(index, file)| (file.filename.as_str(), (index, file)))
            .collect();
        let reused = files
            .iter()
            .map(|file| {
                let &(index, old) = previous.get(file.filename.as_str())?;
                // The patch presentation doesn't depend on its commit provenance.
                (old.status == file.status
                    && old.previous_filename == file.previous_filename
                    && old.additions == file.additions
                    && old.deletions == file.deletions
                    && old.patch == file.patch)
                    .then(|| PreparedFile {
                        diff: self.files[index].diff.clone(),
                        presentation: self.files[index].presentation.clone(),
                        previous_index: Some(index),
                    })
            })
            .collect();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (files, prepared) = cx
                .background_executor()
                .spawn(async move {
                    let prepared = prepare(&files, reused);
                    (files, prepared)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.install(head, files, prepared, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn install(
        &mut self,
        head: Arc<str>,
        files: Arc<Vec<PrFile>>,
        prepared: Vec<PreparedFile>,
        cx: &mut Context<Self>,
    ) {
        let selected = self
            .selected
            .and_then(|index| self.files.get(index))
            .map(|file| file.diff.path.clone());
        let mut keep_selection = false;
        let same_head = head == self.head;
        self.files = prepared
            .into_iter()
            .zip(files.iter())
            .map(|(file, source)| {
                let (expansion, content) = if let Some(index) = file.previous_index
                    && same_head
                    && file_matches_head(source, &head)
                {
                    let previous = &mut self.files[index];
                    keep_selection |= self
                        .selection
                        .as_ref()
                        .is_some_and(|selection| selection.path == file.diff.path);
                    (
                        std::mem::take(&mut previous.expansion),
                        previous.content.take(),
                    )
                } else {
                    (Default::default(), None)
                };
                PaneFile {
                    diff: file.diff,
                    presentation: file.presentation,
                    expansion,
                    content,
                    pending: Vec::new(),
                    request: None,
                }
            })
            .collect();
        self.head = head;
        self.revision = self.generation;
        self.source_files = files;
        let viewed = self.viewed_store.viewed();
        // Fold viewed files on the first load, and later only files marked viewed elsewhere
        // since then: a viewed file the reviewer reopened stays open across refreshes.
        let newly_viewed: Vec<_> = match &self.seen_viewed {
            None => viewed.iter().cloned().collect(),
            Some(seen) => viewed.difference(seen).cloned().collect(),
        };
        self.seen_viewed = Some(viewed.clone());
        self.viewed = viewed;
        if !self.auto_expanded && !self.files.is_empty() {
            self.auto_expanded = true;
            self.expanded = self
                .files
                .iter()
                .take(AUTO_EXPANDED_FILES)
                .map(|file| file.diff.path.clone())
                .collect();
        }
        for path in &newly_viewed {
            self.expanded.remove(path);
        }
        self.selected = selected
            .and_then(|path| self.index_of(&path))
            .or((!self.files.is_empty()).then_some(0));
        if !keep_selection {
            self.selection = None;
        }
        self.drag = None;
        self.preparing = false;
        self.list.reset(0);
        self.rows.clear();
        self.rebuild(cx);
        cx.emit(DiffPaneEvent::FilesInstalled);
    }

    /// Re-reads the viewed marks, which change when the store learns the PR's head. Files
    /// newly marked fold, as on install.
    pub fn reload_viewed(&mut self, cx: &mut Context<Self>) {
        let viewed = self.viewed_store.viewed();
        if viewed == self.viewed {
            return;
        }
        if let Some(seen) = &self.seen_viewed {
            for path in viewed.difference(seen) {
                self.expanded.remove(path);
            }
            self.seen_viewed = Some(viewed.clone());
        }
        self.viewed = viewed;
        self.rebuild(cx);
    }

    /// Forgets per-PR state before another pull request's files arrive: expanded and viewed
    /// files, blocks and the selection. The next [`Self::set_files`] auto-expands again.
    pub fn reset_for_pr(&mut self, viewed_store: Arc<dyn ViewedStore>, cx: &mut Context<Self>) {
        self.generation += 1;
        self.viewed = viewed_store.viewed();
        self.viewed_store = viewed_store;
        self.seen_viewed = None;
        self.auto_expanded = false;
        self.expanded.clear();
        self.blocks.clear();
        self.selection = None;
        self.drag = None;
        self.selected = None;
        self.files.clear();
        self.source_files = Arc::default();
        self.context_head = None;
        self.preparing = false;
        self.list.reset(0);
        self.rows.clear();
        self.rebuild(cx);
    }

    pub fn set_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        self.loading = loading;
        cx.notify();
    }

    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        cx.notify();
    }

    /// Expansion is available only when the PR's fetched head matches the published diff.
    pub(super) fn set_context_head(&mut self, head: Option<Arc<str>>, cx: &mut Context<Self>) {
        if self.context_head == head {
            return;
        }
        self.context_head = head;
        let mut cleared = false;
        for file in &mut self.files {
            if file.request.take().is_some() {
                file.pending.clear();
                cleared = true;
            }
        }
        if cleared {
            self.rebuild(cx);
        } else {
            cx.notify();
        }
    }

    /// The JetBrains project name; `None` hides "Open in GoLand" as an unset
    /// `source_base_path` does.
    pub fn set_editor_project(&mut self, project: Option<String>, cx: &mut Context<Self>) {
        self.editor_project = project;
        cx.notify();
    }

    /// `None` hides the toggle (no earlier review); otherwise whether it is on.
    pub fn set_since_last_review(&mut self, state: Option<bool>, cx: &mut Context<Self>) {
        self.since_last_review = state;
        cx.notify();
    }

    fn content_index(&self, request: &ContextRequest) -> Option<usize> {
        if self.revision != request.revision
            || self.head != request.head
            || self.context_head.as_ref() != Some(&request.head)
        {
            return None;
        }
        self.index_of(&request.path)
            .filter(|&index| self.files[index].request == Some(request.id))
    }

    pub(super) fn expects_content(&self, request: &ContextRequest) -> bool {
        self.content_index(request).is_some()
    }

    /// Check the request both before and after the background presentation pass.
    pub(super) fn set_file_content(
        &mut self,
        request: ContextRequest,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if !self.expects_content(&request) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let path = request.path.clone();
            let content =
                cx.background_executor()
                    .spawn(async move {
                        ContentPresentation::new(&path, &diff_model::content_lines(&text))
                    })
                    .await;
            this.update(cx, |this, cx| this.apply_content(&request, content, cx))
                .ok();
        })
        .detach();
    }

    fn apply_content(
        &mut self,
        request: &ContextRequest,
        content: ContentPresentation,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.content_index(request) else {
            return;
        };
        let file = &mut self.files[index];
        file.content = Some(Arc::new(content));
        file.request = None;
        for (gap, direction) in std::mem::take(&mut file.pending) {
            if let Some(bounds) = diff_model::gap(&file.diff.hunks, gap, file.total_lines()) {
                file.expansion.expand(bounds, gap, direction);
            }
        }
        self.rebuild(cx);
    }

    pub(super) fn content_failed(&mut self, request: &ContextRequest, cx: &mut Context<Self>) {
        if let Some(index) = self.content_index(request) {
            self.files[index].request = None;
            self.files[index].pending.clear();
            self.rebuild(cx);
        }
    }

    // ---- Inline blocks ------------------------------------------------------------------

    pub fn insert_block(
        &mut self,
        anchor: BlockAnchor,
        render: BlockRenderer,
        cx: &mut Context<Self>,
    ) -> BlockId {
        let id = self.next_block;
        self.next_block += 1;
        self.blocks.insert(id, InlineBlock { anchor, render });
        self.rebuild(cx);
        id
    }

    /// Adds several blocks with one rebuild.
    pub fn insert_blocks(
        &mut self,
        blocks: Vec<(BlockAnchor, BlockRenderer)>,
        cx: &mut Context<Self>,
    ) -> Vec<BlockId> {
        let ids = blocks
            .into_iter()
            .map(|(anchor, render)| {
                let id = self.next_block;
                self.next_block += 1;
                self.blocks.insert(id, InlineBlock { anchor, render });
                id
            })
            .collect();
        self.rebuild(cx);
        ids
    }

    /// Replaces every block, e.g. after comments refresh, with one rebuild.
    pub fn set_blocks(
        &mut self,
        blocks: Vec<(BlockAnchor, BlockRenderer)>,
        cx: &mut Context<Self>,
    ) -> Vec<BlockId> {
        self.blocks.clear();
        self.insert_blocks(blocks, cx)
    }

    pub fn remove_block(&mut self, id: BlockId, cx: &mut Context<Self>) {
        if self.blocks.remove(&id).is_some() {
            self.rebuild(cx);
        }
    }

    pub fn clear_blocks(&mut self, cx: &mut Context<Self>) {
        if !self.blocks.is_empty() {
            self.blocks.clear();
            self.rebuild(cx);
        }
    }

    /// Re-measures a block whose content changed height; other rows keep their measurements.
    pub fn invalidate_block(&mut self, id: BlockId, cx: &mut Context<Self>) {
        if let Some(row) = self.block_row(id) {
            self.list.splice(row..row + 1, 1);
            cx.notify();
        }
    }

    fn block_row(&self, id: BlockId) -> Option<usize> {
        self.rows.iter().position(|row| *row == DiffRow::Block(id))
    }

    // ---- Navigation ---------------------------------------------------------------------

    fn index_of(&self, path: &str) -> Option<usize> {
        self.files.iter().position(|file| file.diff.path == path)
    }

    pub fn selected_path(&self) -> Option<&str> {
        self.selected
            .and_then(|index| self.files.get(index))
            .map(|file| file.diff.path.as_str())
    }

    pub fn is_expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }

    pub fn is_viewed(&self, path: &str) -> bool {
        self.viewed.contains(path)
    }

    pub fn selection(&self) -> Option<&LineSelection> {
        self.selection.as_ref()
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        cx.notify();
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.selected != Some(index) {
            self.selected = Some(index);
            cx.emit(DiffPaneEvent::FileSelected {
                path: self.files[index].diff.path.clone(),
            });
        }
        cx.notify();
    }

    pub fn select_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(index) = self.index_of(path) {
            self.select_index(index, cx);
        }
    }

    /// Selects `path` and scrolls its header to the top, leaving it folded or open as it was,
    /// as the React file list's click.
    pub fn scroll_to_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(path) else {
            return;
        };
        self.select_index(index, cx);
        if let Some(row) = self.header_row(index) {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
            self.horizontal.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    /// Expands `path` and scrolls to it: Enter on the file tree.
    pub fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.index_of(path).is_some() && self.expanded.insert(path.to_owned()) {
            self.rebuild(cx);
        }
        self.scroll_to_file(path, cx);
    }

    /// Scrolls to a line (below the pinned header) or, when it is not shown, to its file.
    pub fn scroll_to_anchor(&mut self, anchor: &BlockAnchor, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(anchor.path()) else {
            return;
        };
        if self.expanded.insert(anchor.path().to_owned()) {
            self.rebuild(cx);
        }
        self.select_index(index, cx);
        let row = match anchor {
            BlockAnchor::Line { side, line, .. } => self.line_row(index, *side, *line),
            BlockAnchor::File { .. } => None,
        };
        match row {
            Some(row) => self.reveal_row(row),
            None => self.open_file(anchor.path(), cx),
        }
        cx.notify();
    }

    fn header_row(&self, file: usize) -> Option<usize> {
        self.sections
            .iter()
            .find(|section| section.file == file)
            .map(|section| section.header)
    }

    fn line_row(&self, file: usize, side: Side, line: u32) -> Option<usize> {
        let section = self.sections.iter().find(|section| section.file == file)?;
        (section.header..=section.end).find(|&row| match &self.rows[row] {
            DiffRow::Code { old, new, .. } => match side {
                Side::Old => old.is_some_and(|code| code.number == line),
                Side::New => new.is_some_and(|code| code.number == line),
            },
            _ => false,
        })
    }

    fn reveal_row(&self, row: usize) {
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(-HUNK_TARGET),
        });
    }

    /// Rows `j`/`k` stop at, with how far below the viewport top each one settles: file headers
    /// at the top, hunk headers under the pinned header. A file's first hunk is skipped, as its
    /// header already shows it.
    fn stops(&self) -> Vec<(usize, Pixels)> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(row, kind)| match kind {
                DiffRow::File(_) => Some((row, px(0.))),
                DiffRow::Hunk { .. }
                    if !matches!(
                        row.checked_sub(1).map(|r| &self.rows[r]),
                        Some(DiffRow::File(_))
                    ) =>
                {
                    Some((row, px(HUNK_TARGET)))
                }
                _ => None,
            })
            .collect()
    }

    /// `j`/`k`: scrolls the next or previous hunk or file header into place, selecting its file.
    fn step_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        let stops = self.stops();
        let top = self.list.logical_scroll_top().item_ix;
        let viewport = self.list.viewport_bounds().top();
        // Where a measured stop sits relative to where it would settle; unmeasured is None.
        let displacement = |row: usize, target: Pixels| {
            self.list
                .bounds_for_item(row)
                .map(|bounds| bounds.top() - (viewport + target))
        };
        let slack = px(2.);
        let bottom = self.list.viewport_bounds().bottom();
        let at_bottom = self.rows.len().checked_sub(1).is_some_and(|last| {
            self.list
                .bounds_for_item(last)
                .is_some_and(|end| end.bottom() <= bottom + slack)
        });
        if forward && at_bottom {
            // Nothing further can scroll into place: step the selection to the next file.
            self.move_selection(true, cx);
            return;
        }
        let next = if forward {
            stops.iter().find(|&&(row, target)| {
                row >= top && displacement(row, target).is_none_or(|d| d > slack)
            })
        } else {
            stops.iter().rev().find(|&&(row, target)| {
                row < top || displacement(row, target).is_some_and(|d| d < -slack)
            })
        };
        let Some(&(row, target)) = next else {
            return;
        };
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: -target,
        });
        if let Some(file) = self
            .sections
            .iter()
            .find(|s| (s.header..=s.end).contains(&row))
        {
            self.select_index(file.file, cx);
        }
        cx.notify();
    }

    fn scroll_lines(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        self.list.scroll_by(distance);
        self.select_scroll_file(cx);
        cx.notify();
    }

    fn select_scroll_file(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.preparing {
            return;
        }
        self.select_file_at_row(self.list.logical_scroll_top().item_ix, cx);
    }

    fn select_file_at_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let section = self.sections.partition_point(|section| section.end < row);
        if let Some(file) = self
            .sections
            .get(section)
            .or(self.sections.last())
            .map(|s| s.file)
            && self.selected != Some(file)
        {
            self.select_index(file, cx);
        }
    }

    fn half_page(&self) -> Pixels {
        (self.list.viewport_bounds().size.height / 2.).max(px(LINE_STEP))
    }

    fn scroll_to_edge(&mut self, bottom: bool, cx: &mut Context<Self>) {
        let row = if bottom { self.rows.len() } else { 0 };
        self.list.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
        if !self.files.is_empty() {
            self.select_index(if bottom { self.files.len() - 1 } else { 0 }, cx);
        }
        cx.notify();
    }

    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.files.is_empty() {
            return;
        }
        let last = self.files.len() - 1;
        let next = match self.selected {
            None => 0,
            Some(index) if forward => (index + 1).min(last),
            Some(index) => index.saturating_sub(1),
        };
        self.select_index(next, cx);
        if let Some(row) = self.header_row(next) {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
    }

    pub fn toggle_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(index) = self.index_of(path) else {
            return;
        };
        self.select_index(index, cx);
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_owned());
        }
        self.rebuild(cx);
    }

    pub fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_path().map(str::to_owned) {
            self.toggle_file(&path, cx);
        }
    }

    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.expanded = self
            .files
            .iter()
            .map(|file| file.diff.path.clone())
            .collect();
        self.rebuild(cx);
    }

    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.rebuild(cx);
    }

    /// Marking a file viewed folds it; clearing the mark opens it again.
    pub fn toggle_viewed(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let viewed = !self.viewed.contains(path);
        if viewed {
            self.viewed.insert(path.to_owned());
            self.expanded.remove(path);
        } else {
            self.viewed.remove(path);
            self.expanded.insert(path.to_owned());
        }
        self.viewed_store.set_viewed(path, viewed);
        if let Some(seen) = &mut self.seen_viewed {
            if viewed {
                seen.insert(path.to_owned());
            } else {
                seen.remove(path);
            }
        }
        cx.emit(DiffPaneEvent::ViewedChanged {
            path: path.to_owned(),
            viewed,
        });
        self.rebuild(cx);
    }

    pub fn set_split(&mut self, split: bool, cx: &mut Context<Self>) {
        if self.split != split {
            self.split = split;
            self.rebuild(cx);
            self.list.reset(self.rows.len());
        }
    }

    pub fn set_wrap(&mut self, wrap: bool, cx: &mut Context<Self>) {
        if self.wrap != wrap {
            self.wrap = wrap;
            self.list.reset(self.rows.len());
            cx.notify();
        }
    }

    pub fn set_word_highlights(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.word_highlights = enabled;
        cx.notify();
    }

    fn expand_context(
        &mut self,
        index: usize,
        gap: usize,
        direction: ExpandDirection,
        cx: &mut Context<Self>,
    ) {
        if !self.can_expand(index) {
            return;
        }
        let file = &mut self.files[index];
        if file.content.is_some() {
            if let Some(bounds) = diff_model::gap(&file.diff.hunks, gap, file.total_lines()) {
                file.expansion.expand(bounds, gap, direction);
            }
        } else {
            file.pending.push((gap, direction));
            if file.request.is_none() {
                self.next_context_request += 1;
                let id = self.next_context_request;
                file.request = Some(id);
                cx.emit(DiffPaneEvent::ExpandContext(ContextRequest {
                    path: Arc::from(file.diff.path.as_str()),
                    head: self.head.clone(),
                    revision: self.revision,
                    id,
                }));
            }
        }
        self.rebuild(cx);
    }

    fn can_expand(&self, file: usize) -> bool {
        self.context_head.as_ref() == Some(&self.head)
            && self.files[file].diff.status != FileStatus::Removed
            && file_matches_head(&self.source_files[file], &self.head)
    }

    // ---- Line selection -----------------------------------------------------------------

    fn begin_selection(&mut self, pivot: Pivot, extend: bool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.select_index(pivot.file, cx);
        let anchor = match (extend, &self.selection) {
            (true, Some(selection))
                if selection.path == self.files[pivot.file].diff.path
                    && selection.side == pivot.side
                    && selection.hunk == pivot.hunk =>
            {
                // Shift-click grows the range from the end furthest from the click.
                let line = if pivot.line >= selection.start_line {
                    selection.start_line
                } else {
                    selection.end_line
                };
                Pivot { line, ..pivot }
            }
            _ => pivot,
        };
        self.drag = Some(anchor);
        self.extend_selection(pivot, cx);
    }

    fn extend_selection(&mut self, at: Pivot, cx: &mut Context<Self>) {
        let Some(pivot) = self.drag else {
            return;
        };
        if (pivot.file, pivot.hunk, pivot.side) != (at.file, at.hunk, at.side) {
            return;
        }
        let selection = LineSelection {
            path: self.files[at.file].diff.path.clone(),
            hunk: at.hunk,
            side: at.side,
            start_line: pivot.line.min(at.line),
            end_line: pivot.line.max(at.line),
        };
        if self.selection.as_ref() != Some(&selection) {
            self.selection = Some(selection);
            self.selected = Some(at.file);
            cx.notify();
        }
    }

    fn finish_selection(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_none() {
            return;
        }
        if let Some(selection) = self.selection.clone() {
            cx.emit(DiffPaneEvent::LineSelected {
                path: selection.path,
                side: selection.side,
                start_line: selection.start_line,
                end_line: selection.end_line,
            });
        }
    }

    // ---- Search -------------------------------------------------------------------------

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_search = true;
        self.search_input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_search = false;
        self.matches.clear();
        self.search_ranges.clear();
        self.focus.focus(window);
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        self.matches.clear();
        self.search_ranges.clear();
        self.match_index = 0;
        let needle = self.search_input.read(cx).value().to_string();
        if needle.is_empty() || !self.show_search {
            cx.notify();
            return;
        }
        let query = LiteralSearch::new(&needle, self.match_case);
        for (row, entry) in self.rows.iter().enumerate() {
            let DiffRow::Code {
                file,
                hunk,
                old,
                new,
                ..
            } = entry
            else {
                continue;
            };
            let cells = [
                (Side::Old, old.filter(|_| self.split || new.is_none())),
                (Side::New, *new),
            ];
            for (side, line) in cells {
                let Some(line) = line else { continue };
                let Some(prepared) = self.prepared(*file, *hunk, side, line, *new) else {
                    continue;
                };
                for range in query.find(&prepared.text) {
                    self.search_ranges
                        .entry((row, side))
                        .or_default()
                        .push((self.matches.len(), range));
                    self.matches.push(row);
                }
            }
        }
        cx.notify();
    }

    fn move_match(&mut self, backwards: bool, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        self.match_index = if backwards {
            (self.match_index + self.matches.len() - 1) % self.matches.len()
        } else {
            (self.match_index + 1) % self.matches.len()
        };
        let row = self.matches[self.match_index];
        self.reveal_row(row);
        self.select_file_at_row(row, cx);
        cx.notify();
    }

    // ---- Rows ---------------------------------------------------------------------------

    fn file_rows(&self, index: usize) -> Vec<DiffRow> {
        let file = &self.files[index];
        let mut rows = Vec::new();
        if file.diff.body != Body::Text {
            rows.push(DiffRow::Message(index));
        }
        let items = diff_model::items(&file.diff.hunks, &file.expansion, file.total_lines());
        let mut position = 0;
        while position < items.len() {
            match items[position] {
                Item::Header { hunk, gap } => rows.push(DiffRow::Hunk {
                    file: index,
                    hunk,
                    gap,
                    loading: file.request.is_some(),
                }),
                Item::Trailing { gap, remaining } => rows.push(DiffRow::Trailing {
                    file: index,
                    gap,
                    remaining,
                    loading: file.request.is_some(),
                }),
                Item::Context { old, new } => rows.push(DiffRow::Code {
                    file: index,
                    hunk: None,
                    old: Some(CodeLine {
                        kind: LineKind::Context,
                        number: old,
                    }),
                    new: Some(CodeLine {
                        kind: LineKind::Context,
                        number: new,
                    }),
                }),
                Item::Line { hunk, line } => {
                    let lines = &file.diff.hunks[hunk].lines;
                    let entry = &lines[line];
                    let changed = |item: &Item| match item {
                        Item::Line { hunk: h, line } if *h == hunk => {
                            matches!(lines[*line].kind, LineKind::Addition | LineKind::Deletion)
                        }
                        _ => false,
                    };
                    if self.split && changed(&items[position]) {
                        // Pair a block of removals with the additions that follow, as Peeker.
                        // A no-newline marker belongs to the change before it, so it stays
                        // in the block instead of splitting the removals from the additions.
                        let in_block = |item: &Item| {
                            changed(item)
                                || matches!(item, Item::Line { hunk: h, line }
                                    if *h == hunk && lines[*line].kind == LineKind::NoNewline)
                        };
                        let end = position
                            + items[position..]
                                .iter()
                                .take_while(|item| in_block(item))
                                .count();
                        let markers: Vec<bool> = items[position..end]
                            .iter()
                            .filter_map(|item| match item {
                                Item::Line { line, .. }
                                    if lines[*line].kind == LineKind::NoNewline =>
                                {
                                    Some(line.checked_sub(1).is_some_and(|previous| {
                                        lines[previous].kind == LineKind::Deletion
                                    }))
                                }
                                _ => None,
                            })
                            .collect();
                        let block: Vec<_> = items[position..end]
                            .iter()
                            .filter_map(|item| match item {
                                Item::Line { line, .. } => Some(&lines[*line]),
                                _ => None,
                            })
                            .collect();
                        let old: Vec<_> = block
                            .iter()
                            .filter(|line| line.kind == LineKind::Deletion)
                            .collect();
                        let new: Vec<_> = block
                            .iter()
                            .filter(|line| line.kind == LineKind::Addition)
                            .collect();
                        for pair in 0..old.len().max(new.len()) {
                            rows.push(DiffRow::Code {
                                file: index,
                                hunk: Some(hunk),
                                old: old.get(pair).and_then(|line| {
                                    Some(CodeLine {
                                        kind: line.kind,
                                        number: line.old_line?,
                                    })
                                }),
                                new: new.get(pair).and_then(|line| {
                                    Some(CodeLine {
                                        kind: line.kind,
                                        number: line.new_line?,
                                    })
                                }),
                            });
                        }
                        rows.extend(
                            markers
                                .into_iter()
                                .map(|old| DiffRow::NoNewline { file: index, old }),
                        );
                        position = end;
                        continue;
                    }
                    if entry.kind == LineKind::NoNewline {
                        let old = line
                            .checked_sub(1)
                            .is_some_and(|previous| lines[previous].kind == LineKind::Deletion);
                        rows.push(DiffRow::NoNewline { file: index, old });
                    } else {
                        rows.push(DiffRow::Code {
                            file: index,
                            hunk: Some(hunk),
                            old: entry.old_line.map(|number| CodeLine {
                                kind: entry.kind,
                                number,
                            }),
                            new: entry.new_line.map(|number| CodeLine {
                                kind: entry.kind,
                                number,
                            }),
                        });
                    }
                }
            }
            position += 1;
        }
        self.place_blocks(index, rows)
    }

    /// Puts each block after the row showing its line, or first in the card when that line
    /// is not shown.
    fn place_blocks(&self, index: usize, rows: Vec<DiffRow>) -> Vec<DiffRow> {
        let path = &self.files[index].diff.path;
        let mut after: BTreeMap<Option<usize>, Vec<BlockId>> = BTreeMap::new();
        for (id, block) in &self.blocks {
            if block.anchor.path() != path {
                continue;
            }
            let row = match &block.anchor {
                BlockAnchor::Line { side, line, .. } => rows.iter().rposition(|row| match row {
                    DiffRow::Code { old, new, .. } => match side {
                        Side::Old => old.is_some_and(|code| code.number == *line),
                        Side::New => new.is_some_and(|code| code.number == *line),
                    },
                    _ => false,
                }),
                BlockAnchor::File { .. } => None,
            };
            after.entry(row).or_default().push(*id);
        }
        if after.is_empty() {
            return rows;
        }
        let mut placed = Vec::with_capacity(rows.len() + self.blocks.len());
        placed.extend(
            after
                .get(&None)
                .into_iter()
                .flatten()
                .map(|id| DiffRow::Block(*id)),
        );
        for (position, row) in rows.into_iter().enumerate() {
            placed.push(row);
            placed.extend(
                after
                    .get(&Some(position))
                    .into_iter()
                    .flatten()
                    .map(|id| DiffRow::Block(*id)),
            );
        }
        placed
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        let mut sections = Vec::new();
        for index in 0..self.files.len() {
            let header = rows.len();
            rows.push(DiffRow::File(index));
            if self.expanded.contains(&self.files[index].diff.path) {
                rows.extend(self.file_rows(index));
                rows.push(DiffRow::FileEnd(index));
            }
            sections.push(Section {
                header,
                end: rows.len() - 1,
                file: index,
            });
        }
        if !rows.is_empty() {
            rows.push(DiffRow::ScrollEnd);
        }
        // Splice only the changed run so every other row keeps its measured height.
        let prefix = self
            .rows
            .iter()
            .zip(&rows)
            .take_while(|(old, new)| old == new)
            .count();
        let suffix = self.rows[prefix..]
            .iter()
            .rev()
            .zip(rows[prefix..].iter().rev())
            .take_while(|(old, new)| old == new)
            .count();
        if self.list.item_count() != self.rows.len() {
            self.list.reset(rows.len());
        } else if prefix + suffix < self.rows.len().max(rows.len()) {
            self.list.splice(
                prefix..self.rows.len() - suffix,
                rows.len() - prefix - suffix,
            );
        }
        self.rows = rows;
        self.sections = sections;
        let widest = self
            .files
            .iter()
            .filter(|file| self.expanded.contains(&file.diff.path))
            .map(|file| {
                let columns = file.presentation.max_columns.max(
                    file.content
                        .as_ref()
                        .filter(|_| !file.expansion.is_empty())
                        .map_or(0, |content| content.max_columns),
                );
                columns as f32 * CODE_DIGIT_WIDTH
                    + 2. * CODE_DIGIT_WIDTH * (file.digits() + 2) as f32
            })
            .fold(0., f32::max);
        self.content_width = (widest + 80.) * if self.split { 2. } else { 1. } + 2. * CARD_INSET;
        self.search(cx);
        cx.notify();
    }

    fn prepared(
        &self,
        file: usize,
        hunk: Option<usize>,
        side: Side,
        line: CodeLine,
        new: Option<CodeLine>,
    ) -> Option<&PreparedLine> {
        let file = &self.files[file];
        match hunk {
            Some(_) => file.presentation.lines.get(&(side, line.number)),
            // Revealed context is the head file's text on both sides.
            None => file.content.as_ref()?.line(new?.number),
        }
    }

    // ---- Rendering ----------------------------------------------------------------------

    // Like GitButler's native diff: the current card's end pushes its header away.
    fn sticky_header(&self) -> Option<(usize, Pixels)> {
        let top = self.list.logical_scroll_top();
        let section = self
            .sections
            .partition_point(|section| section.header <= top.item_ix)
            .checked_sub(1)?;
        let Section { header, end, file } = self.sections[section];
        if end == header
            || matches!(self.rows.get(top.item_ix), None | Some(DiffRow::ScrollEnd))
            || (top.item_ix == header && top.offset_in_item <= px(0.))
        {
            return None;
        }
        let height = px(FILE_HEADER_HEIGHT + PINNED_HEADER_INSET);
        let lift = self.list.bounds_for_item(end).map_or(px(0.), |bounds| {
            (bounds.top() - self.list.viewport_bounds().top() - height).clamp(-height, px(0.))
        });
        (lift > -height).then_some((file, lift))
    }

    fn render_file_header(&self, file: usize, sticky: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::current(cx);
        let view = &self.files[file];
        let diff = view.diff.clone();
        let path = diff.path.clone();
        let expanded = self.expanded.contains(&path);
        let viewed = self.viewed.contains(&path);
        let selected = self.selected == Some(file);
        let prefix = if sticky { "sticky-" } else { "" };
        let status = match diff.status {
            FileStatus::Added => Some(("Added", p.added)),
            FileStatus::Removed => Some(("Deleted", p.deleted)),
            FileStatus::Renamed => Some(("Renamed", p.info)),
            FileStatus::Copied => Some(("Copied", p.info)),
            _ => None,
        };
        let toggle_path = path.clone();
        let select_path = path.clone();
        let viewed_path = path.clone();
        let editor = self
            .editor_project
            .clone()
            .filter(|_| diff.status != FileStatus::Removed)
            .map(|project| {
                format!(
                    "jetbrains://goland/navigate/reference?project={}&path={}",
                    url_escape(&project),
                    url_escape(&path)
                )
            });
        div()
            .id((
                if sticky {
                    "sticky-header"
                } else {
                    "diff-header"
                },
                file,
            ))
            .debug_selector(move || format!("{prefix}diff-file-header-{file}"))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .h(px(FILE_HEADER_HEIGHT))
            .pl(px(10.))
            .pr(px(6.))
            .bg(if selected {
                p.background.blend(p.text.opacity(0.06))
            } else {
                p.background
            })
            .border_1()
            .border_color(if selected {
                p.accent.opacity(0.6)
            } else {
                p.border
            })
            .rounded_t(px(6.))
            .when(!expanded, |header| header.rounded_b(px(6.)))
            .child(
                div()
                    .id(("select-file", file))
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.focus.focus(window);
                        this.toggle_file(&select_path, cx);
                    }))
                    .child(
                        div()
                            .id(("fold-file", file))
                            .debug_selector(move || format!("{prefix}diff-file-toggle-{file}"))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.focus.focus(window);
                                this.toggle_file(&toggle_path, cx);
                            }))
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size_3()
                                .text_color(p.muted),
                            ),
                    )
                    .child(crate::file_icons::file_icon(&diff.path))
                    .when_some(diff.renamed_from().map(str::to_owned), |row, previous| {
                        row.child(
                            div()
                                .min_w_0()
                                .flex_shrink()
                                .truncate()
                                .text_color(p.muted)
                                .child(previous),
                        )
                        .child(Icon::new(IconName::ArrowRight).size_3().text_color(p.muted))
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(diff.name().to_owned()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(p.muted)
                            .child(diff.directory().to_owned()),
                    )
                    .when_some(status, |row, (label, color)| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .px(px(5.))
                                .rounded_sm()
                                .text_size(px(10.))
                                .bg(color.opacity(0.14))
                                .text_color(color)
                                .child(label),
                        )
                    }),
            )
            .child(header_stats(diff.stats, p))
            .when(!self.read_only, |header| {
                header.child(
                    div()
                        .w(px(1.))
                        .h(px(18.))
                        .mx(px(2.))
                        .flex_shrink_0()
                        .bg(p.border_subtle),
                )
            })
            .when_some(editor, |row, url| {
                let title = format!("Open {} in GoLand", diff.path);
                row.child(
                    Button::new(("open-in-editor", file))
                        .ghost()
                        .small()
                        .icon(IconName::ExternalLink)
                        .tooltip(title)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            })
            .when(!self.read_only, |header| {
                header.child(
                    Button::new(("viewed", file))
                        .debug_selector(move || format!("{prefix}viewed-{file}"))
                        .ghost()
                        .small()
                        .icon(if viewed {
                            IconName::CircleCheck
                        } else {
                            IconName::Check
                        })
                        .label("Viewed")
                        .text_color(if viewed { p.added_mark } else { p.muted })
                        .selected(viewed)
                        .tooltip(if viewed {
                            "Mark as not viewed"
                        } else {
                            "Mark as viewed and collapse"
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.toggle_viewed(&viewed_path, cx)
                        })),
                )
            })
            .into_any_element()
    }

    fn render_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else {
            return div().into_any_element();
        };
        let p = Palette::current(cx);
        let body = match row {
            DiffRow::File(file) => {
                let expanded = self.expanded.contains(&self.files[file].diff.path);
                return div()
                    .px(px(CARD_INSET))
                    .pt(px(CARD_INSET))
                    .when(!expanded, |card| card.pb_1())
                    .child(self.render_file_header(file, false, cx))
                    .into_any_element();
            }
            DiffRow::FileEnd(_) => {
                return div()
                    .px(px(CARD_INSET))
                    .child(
                        div()
                            .h(px(7.))
                            .w_full()
                            .rounded_b_md()
                            .border_x_1()
                            .border_b_1()
                            .border_color(p.border),
                    )
                    .into_any_element();
            }
            DiffRow::ScrollEnd => {
                return div().h(self.scroll_end_height).w_full().into_any_element();
            }
            DiffRow::Message(file) => {
                let diff = &self.files[file].diff;
                div()
                    .px_3()
                    .py_4()
                    .text_center()
                    .italic()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(diff.body.message(diff.status).unwrap_or_default())
                    .into_any_element()
            }
            DiffRow::Hunk {
                file,
                hunk,
                gap,
                loading,
            } => self.render_hunk(index, file, hunk, gap, loading, p, cx),
            DiffRow::Trailing {
                file,
                gap,
                remaining,
                loading,
            } => self.render_trailing(index, file, gap, remaining, loading, p, cx),
            DiffRow::NoNewline { file, old } => {
                let gutter = self.gutter_width(file);
                let marker = div()
                    .flex()
                    .items_center()
                    .h(px(CODE_LINE_HEIGHT))
                    .pl(px(if self.split { gutter } else { 2. * gutter }))
                    .text_size(px(11.))
                    .text_color(p.code_muted)
                    .child("No newline at end of file");
                if self.split {
                    let half = || div().w(relative(0.5)).flex_shrink_0();
                    let (left, right) = if old {
                        (half().child(marker), half())
                    } else {
                        (half(), half().child(marker))
                    };
                    div()
                        .flex()
                        .bg(p.background)
                        .child(left)
                        .child(right)
                        .into_any_element()
                } else {
                    marker.bg(p.background).into_any_element()
                }
            }
            DiffRow::Code {
                file,
                hunk,
                old,
                new,
            } => {
                if self.split {
                    div()
                        .flex()
                        .w_full()
                        .child(self.render_cell(
                            index,
                            file,
                            hunk,
                            Side::Old,
                            old,
                            new,
                            true,
                            p,
                            cx,
                        ))
                        .child(self.render_cell(
                            index,
                            file,
                            hunk,
                            Side::New,
                            new,
                            new,
                            true,
                            p,
                            cx,
                        ))
                        .into_any_element()
                } else {
                    let side = if new.is_some_and(|line| line.kind != LineKind::Deletion) {
                        Side::New
                    } else {
                        Side::Old
                    };
                    let line = if side == Side::New { new } else { old };
                    self.render_cell(index, file, hunk, side, line, new, false, p, cx)
                }
            }
            DiffRow::Block(id) => match self.blocks.get(&id) {
                Some(block) => {
                    let render = block.render.clone();
                    div()
                        .debug_selector(move || format!("inline-block-{id}"))
                        .w_full()
                        .bg(p.background)
                        .child(render(window, cx))
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
        };
        div()
            .px(px(CARD_INSET))
            .child(
                div()
                    .w_full()
                    .border_x_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element()
    }

    fn gutter_width(&self, file: usize) -> f32 {
        (CODE_DIGIT_WIDTH * (self.files[file].digits() + 2) as f32).round()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hunk(
        &self,
        row: usize,
        file: usize,
        hunk: usize,
        gap: Option<(usize, u32)>,
        loading: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let section = &self.files[file].diff.hunks[hunk];
        let gutter = self.gutter_width(file) * if self.split { 1. } else { 2. };
        let tint = p.info.opacity(0.08);
        let mut controls = div().flex().items_center().gap_1().flex_shrink_0();
        if let Some((gap, hidden)) = gap.filter(|_| self.can_expand(file)) {
            if loading {
                controls = controls.child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child("Loading…"),
                );
            } else {
                let step = diff_model::EXPAND_STEP;
                let button = |id: &'static str,
                              label: String,
                              icon: IconName,
                              direction: ExpandDirection,
                              cx: &mut Context<Self>| {
                    Button::new((id, row))
                        .debug_selector(move || format!("{id}-{file}-{gap}"))
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .label(label)
                        .text_color(p.info)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.expand_context(file, gap, direction, cx)
                        }))
                };
                if hidden <= step * 2 {
                    controls = controls.child(button(
                        "expand-all",
                        format!("Show {hidden} hidden line{}", plural(hidden)),
                        IconName::ChevronsUpDown,
                        ExpandDirection::All,
                        cx,
                    ));
                } else {
                    controls = controls
                        .child(button(
                            "expand-up",
                            format!("Expand {step} lines"),
                            IconName::ChevronDown,
                            ExpandDirection::Up,
                            cx,
                        ))
                        .child(button(
                            "expand-all",
                            format!("Show all {hidden}"),
                            IconName::ChevronsUpDown,
                            ExpandDirection::All,
                            cx,
                        ))
                        .child(button(
                            "expand-down",
                            format!("Expand {step} lines"),
                            IconName::ChevronUp,
                            ExpandDirection::Down,
                            cx,
                        ));
                }
            }
        }
        div()
            .flex()
            .items_center()
            .min_h(px(CODE_LINE_HEIGHT + 6.))
            .bg(tint)
            .font(CODE_FONT.clone())
            .text_size(px(CODE_TEXT_SIZE))
            .child(
                div()
                    .w(px(gutter))
                    .flex_shrink_0()
                    .text_right()
                    .pr(px(CODE_DIGIT_WIDTH))
                    .text_color(p.info.opacity(0.7))
                    .child("…"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .truncate()
                    .text_color(p.info)
                    .child(section.header.clone()),
            )
            .child(controls.pr_1())
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_trailing(
        &self,
        row: usize,
        file: usize,
        gap: usize,
        remaining: u32,
        loading: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = remaining.min(diff_model::EXPAND_STEP);
        let mut label = format!("Show {shown} more line{}", plural(shown));
        if remaining > diff_model::EXPAND_STEP {
            label.push_str(&format!(" of {remaining}"));
        }
        div()
            .flex()
            .items_center()
            .justify_center()
            .min_h(px(CODE_LINE_HEIGHT + 6.))
            .bg(p.info.opacity(0.05))
            .when(loading, |row| {
                row.text_size(px(11.)).text_color(p.muted).child("Loading…")
            })
            .when(!loading && self.can_expand(file), |el| {
                el.child(
                    Button::new(("expand-trailing", row))
                        .debug_selector(move || format!("expand-trailing-{file}"))
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .label(label)
                        .text_color(p.info)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.expand_context(file, gap, ExpandDirection::Up, cx)
                        })),
                )
            })
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_cell(
        &self,
        row: usize,
        file: usize,
        hunk: Option<usize>,
        side: Side,
        line: Option<CodeLine>,
        new: Option<CodeLine>,
        split: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = color_theme(cx);
        let gutter = self.gutter_width(file);
        let mut cell = div()
            .id((
                if side == Side::Old {
                    "old-line"
                } else {
                    "new-line"
                },
                row,
            ))
            .relative()
            .flex()
            .min_h(px(CODE_LINE_HEIGHT))
            .min_w_0()
            .line_height(px(CODE_LINE_HEIGHT))
            .text_size(px(CODE_TEXT_SIZE))
            .font(CODE_FONT.clone())
            .when(split, |cell| {
                cell.w(relative(0.5)).when(side == Side::Old, |cell| {
                    cell.border_r_1().border_color(p.border_subtle)
                })
            })
            .when(!split, |cell| cell.w_full());
        let Some(line) = line else {
            return cell
                .bg(pattern_slash(p.border_subtle, 1., 6.))
                .into_any_element();
        };
        let path = &self.files[file].diff.path;
        let selected = self.selection.as_ref().is_some_and(|selection| {
            &selection.path == path
                && selection.side == side
                && (selection.start_line..=selection.end_line).contains(&line.number)
        });
        let background = if selected {
            p.selected
        } else {
            match line.kind {
                LineKind::Addition => p.added_bg,
                LineKind::Deletion => p.deleted_bg,
                _ => p.background,
            }
        };
        let number_color = match line.kind {
            LineKind::Addition => p.added_on_soft,
            LineKind::Deletion => p.deleted_on_soft,
            _ => p.code_muted,
        };
        let prepared = self.prepared(file, hunk, side, line, new);
        let content: SharedString = prepared
            .map(|line| line.text.clone())
            .unwrap_or_else(|| " ".into());
        let base = prepared
            .map(|line| line.highlights(theme, self.word_highlights))
            .unwrap_or_default();
        let highlights = match self.search_ranges.get(&(row, side)) {
            Some(matches) => combine_highlights(
                base,
                matches.iter().map(|(index, range)| {
                    (
                        range.clone(),
                        HighlightStyle {
                            background_color: Some(
                                rgb(if *index == self.match_index {
                                    0x9b712f
                                } else {
                                    0x665434
                                })
                                .into(),
                            ),
                            color: Some(rgb(0xffffff).into()),
                            ..Default::default()
                        },
                    )
                }),
            )
            .collect(),
            None => base,
        };
        let number = |value: Option<u32>| {
            div()
                .w(px(gutter))
                .flex_shrink_0()
                .text_right()
                .pr(px(CODE_DIGIT_WIDTH))
                .text_color(number_color)
                .child(value.map(|n| n.to_string()).unwrap_or_default())
        };
        let (old_number, new_number) = match (split, side) {
            (true, _) => (None, Some(line.number)),
            (false, Side::Old) => (Some(line.number), None),
            (false, Side::New) => (
                (line.kind == LineKind::Context)
                    .then(|| {
                        // A unified context row shows both numbers.
                        self.rows.get(row).and_then(|row| match row {
                            DiffRow::Code { old, .. } => old.map(|old| old.number),
                            _ => None,
                        })
                    })
                    .flatten(),
                Some(line.number),
            ),
        };
        let sign = match line.kind {
            LineKind::Addition => "+",
            LineKind::Deletion => "-",
            _ => " ",
        };
        cell = cell
            .bg(background)
            .hover(move |style| style.bg(background.blend(p.text.opacity(0.04))))
            .when(
                matches!(line.kind, LineKind::Addition | LineKind::Deletion),
                |cell| {
                    cell.child(div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(
                        if line.kind == LineKind::Deletion {
                            pattern_slash(p.diff_removed, 2., 2.)
                        } else {
                            p.added_mark.into()
                        },
                    ))
                },
            )
            .when(!split, |cell| cell.child(number(old_number)))
            .child(number(new_number))
            .child(
                div()
                    .w(px(CODE_DIGIT_WIDTH + 4.))
                    .flex_shrink_0()
                    .text_color(number_color)
                    .child(sign),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(8.))
                    .when(!self.wrap, |text| text.whitespace_nowrap())
                    .child(StyledText::new(content).with_highlights(highlights)),
            );
        if let Some(hunk) = hunk {
            let at = Pivot {
                file,
                hunk,
                side,
                line: line.number,
            };
            let label = if side == Side::Old { "old" } else { "new" };
            let number = line.number;
            cell = cell.debug_selector(move || format!("code-{file}-{label}-{number}"));
            if !self.read_only {
                cell = cell
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.focus.focus(window);
                            this.begin_selection(at, event.modifiers.shift, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left) {
                            this.extend_selection(at, cx);
                        }
                    }));
            }
        }
        cell.into_any_element()
    }

    pub fn focus_mode(&self) -> bool {
        self.focus_mode
    }

    pub(super) fn set_focus_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.focus_mode != enabled {
            self.focus_mode = enabled;
            cx.emit(DiffPaneEvent::FocusModeChanged);
            cx.notify();
        }
    }

    fn toggle_focus_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_focus_mode(!self.focus_mode, cx);
        self.focus.focus(window);
    }

    fn render_toolbar(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let totals = self
            .files
            .iter()
            .fold(ChangeStats::default(), |mut total, file| {
                total.add(file.diff.stats);
                total
            });
        let count = self.files.len();
        div()
            .debug_selector(|| "diff-toolbar".into())
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_3()
            .min_h(px(ui::PANE_HEADER_HEIGHT))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_size(px(12.))
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(format!("{count} file{} changed", plural(count as u32))),
                    )
                    .child(
                        div()
                            .text_color(p.added)
                            .child(format!("+{}", totals.added)),
                    )
                    .child(
                        div()
                            .text_color(p.deleted)
                            .child(format!("−{}", totals.removed)),
                    ),
            )
            .child(
                Button::new("diff-focus-mode")
                    .debug_selector(|| "diff-focus-mode".into())
                    .small()
                    .ghost()
                    .label("Focus")
                    .selected(self.focus_mode)
                    .tooltip(if self.focus_mode {
                        "Restore file tree and details (Shift+F)"
                    } else {
                        "Hide file tree and details (Shift+F)"
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.toggle_focus_mode(window, cx)
                    })),
            )
            .child(div().flex_1())
            .when_some(self.since_last_review, |bar, active| {
                bar.child(
                    Button::new("since-last-review")
                        .debug_selector(|| "since-last-review".into())
                        .small()
                        .ghost()
                        .icon(IconName::Eye)
                        .label(if active {
                            "Since last review"
                        } else {
                            "All changes"
                        })
                        .selected(active)
                        .tooltip("Show only files changed since your last review")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.since_last_review = Some(!active);
                            cx.emit(DiffPaneEvent::SinceLastReviewToggled(!active));
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("unified")
                            .small()
                            .ghost()
                            .label("Unified")
                            .selected(!self.split)
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.set_split(false, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("split")
                            .debug_selector(|| "diff-split".into())
                            .small()
                            .ghost()
                            .label("Split")
                            .selected(self.split)
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.set_split(true, cx)),
                            ),
                    )
                    .child(
                        Button::new("wrap")
                            .small()
                            .ghost()
                            .label("Wrap")
                            .selected(self.wrap)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                let wrap = !this.wrap;
                                this.set_wrap(wrap, cx)
                            })),
                    )
                    .child(
                        Button::new("word-highlights")
                            .small()
                            .ghost()
                            .label("Words")
                            .selected(self.word_highlights)
                            .tooltip("Highlight changed words")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                let enabled = !this.word_highlights;
                                this.set_word_highlights(enabled, cx)
                            })),
                    )
                    .child(
                        Button::new("find")
                            .small()
                            .ghost()
                            .icon(IconName::Search)
                            .tooltip("Find in diff (⌘F)")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.open_search(window, cx)
                            })),
                    )
                    .child(div().w(px(1.)).h(px(16.)).bg(p.border_subtle))
                    .child(
                        Button::new("expand-all-files")
                            .debug_selector(|| "expand-all-files".into())
                            .small()
                            .ghost()
                            .label("Expand all")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.expand_all(cx)),
                            ),
                    )
                    .child(
                        Button::new("collapse-all-files")
                            .debug_selector(|| "collapse-all-files".into())
                            .small()
                            .ghost()
                            .label("Collapse all")
                            .on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| this.collapse_all(cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_search(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        div()
            .key_context(SEARCH_CONTEXT)
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.search_input).small()),
            )
            .child(
                Button::new("match-case")
                    .label("Aa")
                    .small()
                    .ghost()
                    .selected(self.match_case)
                    .tooltip("Match case")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.match_case = !this.match_case;
                        this.search(cx);
                    })),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .min_w(px(40.))
                    .text_center()
                    .child(format!(
                        "{}/{}",
                        if self.matches.is_empty() {
                            0
                        } else {
                            self.match_index + 1
                        },
                        self.matches.len()
                    )),
            )
            .child(
                Button::new("previous-match")
                    .icon(IconName::ChevronUp)
                    .small()
                    .ghost()
                    .tooltip("Previous match (⇧Enter)")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.move_match(true, cx))),
            )
            .child(
                Button::new("next-match")
                    .icon(IconName::ChevronDown)
                    .small()
                    .ghost()
                    .tooltip("Next match (Enter)")
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.move_match(false, cx)),
                    ),
            )
            .child(
                Button::new("close-search")
                    .icon(IconName::Close)
                    .small()
                    .ghost()
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_search(window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_body(&mut self, p: Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.loading || self.preparing {
            return ui::loading_rows(6, p.raised).into_any_element();
        }
        if let Some(error) = &self.error {
            return div()
                .m_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(p.deleted_mark.opacity(0.5))
                .bg(p.deleted_mark.opacity(0.08))
                .text_color(p.deleted)
                .text_size(px(UI_TEXT_SIZE))
                .child(format!("Failed to load files: {error}"))
                .into_any_element();
        }
        if self.files.is_empty() {
            return div()
                .m_3()
                .px_4()
                .py_8()
                .rounded_md()
                .border_1()
                .border_dashed()
                .border_color(p.border)
                .text_center()
                .italic()
                .text_color(p.muted)
                .child(if self.read_only {
                    "No files changed since your review checkpoint."
                } else {
                    "No changed files found for this pull request."
                })
                .into_any_element();
        }
        let viewport_height = self.list.viewport_bounds().size.height;
        // On the first layout, provide enough trailing room for a jump to the
        // last file. Prepaint invalidates this estimate once it knows the real height.
        let spacer_viewport = if viewport_height > px(0.) {
            viewport_height
        } else {
            window.viewport_size().height
        };
        self.scroll_end_height =
            (spacer_viewport - px(FILE_HEADER_HEIGHT + 2. * CARD_INSET)).max(px(CARD_INSET));
        let list_state = self.list.clone();
        let end_row = self.rows.len() - 1;
        let pane = cx.entity().downgrade();
        let sticky = self.sticky_header();
        div()
            .debug_selector(|| "diff-viewport".into())
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("diff-horizontal-scroll")
                    .size_full()
                    .when(!self.wrap, |viewport| {
                        viewport.overflow_x_scroll().track_scroll(&self.horizontal)
                    })
                    .when(self.wrap, |viewport| viewport.overflow_hidden())
                    .child(
                        list(
                            self.list.clone(),
                            cx.processor(|this, index, window, cx| {
                                this.render_row(index, window, cx)
                            }),
                        )
                        .size_full()
                        .when(!self.wrap, |list| list.min_w(px(self.content_width))),
                    ),
            )
            .children(sticky.map(|(file, lift)| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .debug_selector(|| "sticky-header-clip".into())
                    .h((px(FILE_HEADER_HEIGHT + PINNED_HEADER_INSET) + lift).max(px(0.)))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("sticky-file-header")
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .pt(px(PINNED_HEADER_INSET))
                            .px(px(CARD_INSET))
                            .bg(p.background)
                            .block_mouse_except_scroll()
                            .child(self.render_file_header(file, true, cx)),
                    )
            }))
            .child(
                canvas(
                    move |_, window, cx| {
                        let resized = list_state.viewport_bounds().size.height != viewport_height;
                        if resized {
                            list_state.splice(end_row..end_row + 1, 1);
                        }
                        // Layout can settle a jump or measure a card's end after render.
                        let changed = pane
                            .upgrade()
                            .is_some_and(|pane| pane.read(cx).sticky_header() != sticky);
                        if (resized || changed)
                            && let Some(pane) = pane.upgrade()
                        {
                            cx.notify(pane.entity_id());
                            window.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute(),
            )
            .child(Scrollbar::vertical(&self.list))
            .when(!self.wrap, |container| {
                container.child(Scrollbar::horizontal(&self.horizontal))
            })
            .into_any_element()
    }
}

impl Render for DiffPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let toolbar = self.render_toolbar(p, cx);
        let search = self.show_search.then(|| self.render_search(p, cx));
        let body = self.render_body(p, window, cx);
        div()
            .debug_selector(|| "diff-pane".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSelectedFile, _, cx| this.toggle_selected(cx)))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| this.move_selection(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| this.move_selection(false, cx)))
            .on_action(cx.listener(|this, _: &NextHunk, _, cx| this.step_hunk(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousHunk, _, cx| this.step_hunk(false, cx)))
            .on_action(cx.listener(|this, _: &HalfPageDown, _, cx| {
                let distance = this.half_page();
                this.scroll_lines(distance, cx)
            }))
            .on_action(cx.listener(|this, _: &HalfPageUp, _, cx| {
                let distance = this.half_page();
                this.scroll_lines(-distance, cx)
            }))
            .on_action(
                cx.listener(|this, _: &LinesDown, _, cx| this.scroll_lines(px(LINE_STEP), cx)),
            )
            .on_action(
                cx.listener(|this, _: &LinesUp, _, cx| this.scroll_lines(px(-LINE_STEP), cx)),
            )
            .on_action(cx.listener(|this, _: &DiffTop, _, cx| this.scroll_to_edge(false, cx)))
            .on_action(cx.listener(|this, _: &DiffBottom, _, cx| this.scroll_to_edge(true, cx)))
            .on_action(cx.listener(|_, _: &FocusTree, _, cx| cx.emit(DiffPaneEvent::FocusTree)))
            .on_action(cx.listener(|this, _: &ToggleFocusMode, window, cx| {
                this.toggle_focus_mode(window, cx)
            }))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_search(window, cx)))
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| this.move_match(false, cx)))
            .on_action(cx.listener(|this, _: &PreviousMatch, _, cx| this.move_match(true, cx)))
            .on_action(
                cx.listener(|this, _: &CloseSearch, window, cx| this.close_search(window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_selection(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_selection(cx)),
            )
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.background)
            .text_color(p.text)
            .child(toolbar)
            .children(search)
            .child(body)
    }
}

fn plural(count: u32) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn url_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `+12 −3 ■■■■□`, as Peeker's file header.
pub fn header_stats(stats: ChangeStats, p: Palette) -> AnyElement {
    let mut counts = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_shrink_0()
        .font(CODE_FONT.clone())
        .text_size(px(11.));
    if stats.added > 0 {
        counts = counts.child(div().text_color(p.added).child(format!("+{}", stats.added)));
    }
    if stats.removed > 0 {
        counts = counts.child(
            div()
                .text_color(p.deleted)
                .child(format!("−{}", stats.removed)),
        );
    }
    if stats.total() > 0 {
        counts = counts.child(div().flex().gap(px(1.)).ml(px(4.)).children(
            stats.blocks().into_iter().map(|kind| {
                div().size(px(6.)).rounded(px(1.)).bg(match kind {
                    1 => p.added_mark,
                    -1 => p.deleted_mark,
                    _ => p.border_subtle,
                })
            }),
        ));
    }
    counts.into_any_element()
}

/// A tooltip-free helper for tests and the demo.
pub fn text_block(text: impl Into<SharedString>) -> BlockRenderer {
    let text = text.into();
    Rc::new(move |_, cx| {
        let p = Palette::current(cx);
        div()
            .m_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .text_size(px(12.))
            .child(text.clone())
            .into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detail::viewed::MemoryViewedStore;
    use gpui::{TestAppContext, VisualTestContext};

    fn pr_file(path: &str, patch: &str) -> PrFile {
        PrFile {
            filename: path.into(),
            status: "modified".into(),
            additions: 1,
            deletions: 1,
            patch: patch.into(),
            ..Default::default()
        }
    }

    fn sample() -> Vec<PrFile> {
        vec![
            pr_file(
                "src/a.rs",
                "@@ -10,3 +10,3 @@ fn a()\n keep\n-old\n+new\n tail\n@@ -60,2 +60,3 @@\n x\n+y\n z\n",
            ),
            pr_file("src/b.rs", "@@ -1 +1 @@\n-before\n+after\n"),
        ]
    }

    fn install_test_files(pane: &mut DiffPane, files: Vec<PrFile>, cx: &mut Context<DiffPane>) {
        pane.set_files("head1".into(), Arc::new(files), cx);
    }

    fn context_events(
        pane: &Entity<DiffPane>,
        cx: &mut VisualTestContext,
    ) -> Rc<std::cell::RefCell<Vec<ContextRequest>>> {
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(pane, move |_, event: &DiffPaneEvent, _| {
                if let DiffPaneEvent::ExpandContext(request) = event {
                    sink.borrow_mut().push(request.clone());
                }
            })
            .detach()
        });
        events
    }

    fn open(cx: &mut TestAppContext) -> (Entity<DiffPane>, &mut VisualTestContext) {
        open_with(cx, Arc::new(MemoryViewedStore::default()))
    }

    fn open_with(
        cx: &mut TestAppContext,
        store: Arc<MemoryViewedStore>,
    ) -> (Entity<DiffPane>, &mut VisualTestContext) {
        cx.update(crate::initialize_ui);
        let slot = Rc::new(std::cell::RefCell::new(None));
        let inner = slot.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let pane = cx.new(|cx| DiffPane::new(store, window, cx));
            *inner.borrow_mut() = Some(pane.clone());
            gpui_component::Root::new(pane, window, cx)
        });
        let pane = slot.borrow().clone().unwrap();
        pane.update(cx, |pane, cx| install_test_files(pane, sample(), cx));
        cx.run_until_parked();
        (pane, cx)
    }

    #[gpui::test]
    fn inline_blocks_follow_their_line_or_fall_back_to_the_file_header(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let (anchored, outdated, file_level) = pane.update(cx, |pane, cx| {
            let anchored = pane.insert_block(
                BlockAnchor::Line {
                    path: "src/a.rs".into(),
                    side: Side::New,
                    line: 11,
                },
                text_block("thread on new line 11"),
                cx,
            );
            let outdated = pane.insert_block(
                BlockAnchor::Line {
                    path: "src/a.rs".into(),
                    side: Side::Old,
                    line: 400,
                },
                text_block("outdated"),
                cx,
            );
            let file_level = pane.insert_block(
                BlockAnchor::File {
                    path: "src/b.rs".into(),
                },
                text_block("file finding"),
                cx,
            );
            (anchored, outdated, file_level)
        });
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            let row = pane.block_row(anchored).unwrap();
            assert!(matches!(
                pane.rows[row - 1],
                DiffRow::Code {
                    new: Some(CodeLine {
                        number: 11,
                        kind: LineKind::Addition
                    }),
                    ..
                }
            ));
            let header = pane.header_row(0).unwrap();
            assert_eq!(pane.block_row(outdated), Some(header + 1));
            assert_eq!(
                pane.block_row(file_level),
                Some(pane.header_row(1).unwrap() + 1)
            );
        });
        let selector: &'static str = Box::leak(format!("inline-block-{anchored}").into_boxed_str());
        assert!(cx.debug_bounds(selector).is_some());

        // Folding hides the file's blocks; removing one leaves the others in place.
        pane.update(cx, |pane, cx| {
            pane.toggle_file("src/a.rs", cx);
            assert_eq!(pane.block_row(anchored), None);
            pane.toggle_file("src/a.rs", cx);
            pane.remove_block(outdated, cx);
            assert!(pane.block_row(anchored).is_some());
            assert_eq!(pane.block_row(outdated), None);
        });
    }

    #[gpui::test]
    fn collapse_toggles_by_click_space_and_viewed(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let rows = |pane: &Entity<DiffPane>, cx: &mut VisualTestContext| {
            pane.read_with(cx, |pane, _| pane.rows.len())
        };
        let expanded = rows(&pane, cx);
        pane.read_with(cx, |pane, _| {
            assert!(pane.is_expanded("src/a.rs") && pane.is_expanded("src/b.rs"));
        });

        let toggle = cx.debug_bounds("diff-file-toggle-0").unwrap();
        cx.simulate_click(toggle.center(), gpui::Modifiers::none());
        pane.read_with(cx, |pane, _| assert!(!pane.is_expanded("src/a.rs")));
        assert!(rows(&pane, cx) < expanded);

        // Space toggles the selected file, as the React files tab.
        cx.simulate_keystrokes("space");
        pane.read_with(cx, |pane, _| assert!(pane.is_expanded("src/a.rs")));
        assert_eq!(rows(&pane, cx), expanded);
        cx.simulate_keystrokes("shift-j z");
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.selected_path(), Some("src/b.rs"));
            assert!(!pane.is_expanded("src/b.rs"));
        });

        // Shift+J scrolled b to the top; bring a back before clicking its header.
        pane.update(cx, |pane, cx| pane.scroll_to_file("src/a.rs", cx));
        cx.run_until_parked();
        let viewed = cx.debug_bounds("viewed-0").unwrap();
        cx.simulate_click(viewed.center(), gpui::Modifiers::none());
        pane.read_with(cx, |pane, _| {
            assert!(pane.is_viewed("src/a.rs"));
            assert!(!pane.is_expanded("src/a.rs"));
        });
        pane.update(cx, |pane, cx| {
            pane.toggle_viewed("src/a.rs", cx);
            assert!(!pane.is_viewed("src/a.rs") && pane.is_expanded("src/a.rs"));
            pane.collapse_all(cx);
            assert_eq!(pane.rows.len(), 3);
            pane.expand_all(cx);
        });
        assert_eq!(rows(&pane, cx), expanded);
    }

    #[gpui::test]
    fn j_and_k_step_through_hunks_and_files(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let hunk = |start: u32| {
            let body: String = (0..40).map(|i| format!(" line {i}\n")).collect();
            format!("@@ -{start},41 +{start},41 @@\n-old\n+new\n{body}")
        };
        let long = format!("{}{}{}", hunk(1), hunk(100), hunk(200));
        pane.update(cx, |pane, cx| {
            install_test_files(
                pane,
                vec![pr_file("src/a.rs", &long), pr_file("src/b.rs", &long)],
                cx,
            )
        });
        cx.update(|window, cx| pane.read(cx).focus.focus(window));
        cx.run_until_parked();
        let stops = pane.read_with(cx, |pane, _| pane.stops());
        // a's header, its second and third hunks; then b's.
        assert_eq!(stops.len(), 6);
        let settled = |cx: &mut VisualTestContext, at: usize| {
            pane.read_with(cx, |pane, _| {
                let (row, target) = stops[at];
                let top = pane.list.viewport_bounds().top();
                let bounds = pane.list.bounds_for_item(row).expect("stop is drawn");
                (bounds.top() - (top + target)).abs() < px(1.)
            })
        };
        let selected = |cx: &mut VisualTestContext| {
            pane.read_with(cx, |pane, _| pane.selected_path().map(str::to_owned))
        };

        cx.simulate_keystrokes("j");
        assert!(settled(cx, 1));
        assert_eq!(selected(cx).as_deref(), Some("src/a.rs"));
        cx.simulate_keystrokes("j");
        assert!(settled(cx, 2));
        cx.simulate_keystrokes("j");
        assert!(settled(cx, 3));
        assert_eq!(selected(cx).as_deref(), Some("src/b.rs"));
        cx.simulate_keystrokes("k k");
        assert!(settled(cx, 1));
        assert_eq!(selected(cx).as_deref(), Some("src/a.rs"));
        cx.simulate_keystrokes("k");
        assert!(settled(cx, 0));

        cx.simulate_keystrokes("shift-j");
        assert!(settled(cx, 3));
        cx.simulate_keystrokes("shift-g");
        assert_eq!(selected(cx).as_deref(), Some("src/b.rs"));
        cx.simulate_keystrokes("g g");
        assert!(settled(cx, 0));
        assert_eq!(selected(cx).as_deref(), Some("src/a.rs"));

        let top = |cx: &mut VisualTestContext| {
            pane.read_with(cx, |pane, _| pane.list.scroll_px_offset_for_scrollbar().y)
        };
        cx.simulate_keystrokes("down");
        assert_eq!(top(cx), px(-LINE_STEP));
        cx.simulate_keystrokes("ctrl-d");
        assert!(top(cx) < px(-LINE_STEP * 2.));
        cx.simulate_keystrokes("ctrl-u up");
        assert_eq!(top(cx), px(0.));
    }

    #[gpui::test]
    fn expanding_context_asks_for_content_then_reveals_lines(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let events = context_events(&pane, cx);
        pane.update(cx, |pane, cx| {
            pane.set_context_head(Some("head1".into()), cx)
        });
        cx.run_until_parked();
        let button = cx
            .debug_bounds("expand-up-0-1")
            .expect("a 47-line gap has steps");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        assert_eq!(events.borrow().len(), 1);
        let request = events.borrow()[0].clone();
        assert_eq!(request.path(), "src/a.rs");
        let content: String = (1..=80).map(|n| format!("line {n}\n")).collect();
        pane.update(cx, |pane, cx| pane.set_file_content(request, content, cx));
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            assert_eq!(pane.files[0].expansion.revealed(1), (20, 0));
            assert!(pane.line_row(0, Side::New, 13).is_some());
            assert!(pane.line_row(0, Side::New, 33).is_none());
            assert!(pane.rows.iter().any(|row| matches!(
                row,
                DiffRow::Trailing {
                    file: 0,
                    remaining: 18,
                    ..
                }
            )));
        });
        // With content known, later clicks expand without another request.
        let all = cx.debug_bounds("expand-all-0-1").unwrap();
        cx.simulate_click(all.center(), gpui::Modifiers::none());
        assert_eq!(events.borrow().len(), 1);
        pane.read_with(cx, |pane, _| {
            assert!(pane.line_row(0, Side::New, 59).is_some());
            assert_eq!(
                pane.rows
                    .iter()
                    .filter(|row| matches!(row, DiffRow::Hunk { file: 0, .. }))
                    .count(),
                1,
                "the revealed gap merged the two hunks"
            );
        });

        // Refresh a different file and reorder the inputs without changing this head.
        click_line(cx, "code-0-new-11", gpui::Modifiers::none());
        let selection = pane.read_with(cx, |pane, _| pane.selection().unwrap().clone());
        pane.update(cx, |pane, cx| {
            let mut files = sample();
            files[1].patch = "@@ -1 +1 @@\n-before\n+changed\n".into();
            files.reverse();
            install_test_files(pane, files, cx);
        });
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            let index = pane.index_of("src/a.rs").unwrap();
            assert_eq!(pane.selected_path(), Some("src/a.rs"));
            assert_eq!(pane.selection(), Some(&selection));
            assert!(pane.line_row(index, Side::New, 59).is_some());
        });
    }

    #[gpui::test]
    fn dragging_lines_selects_a_range_on_one_side(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&pane, move |_, event: &DiffPaneEvent, _| {
                sink.borrow_mut().push(event.clone())
            })
            .detach()
        });
        let start = cx.debug_bounds("code-0-new-10").unwrap().center();
        let end = cx.debug_bounds("code-0-new-12").unwrap().center();
        cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(
            events.borrow().last(),
            Some(&DiffPaneEvent::LineSelected {
                path: "src/a.rs".into(),
                side: Side::New,
                start_line: 10,
                end_line: 12
            })
        );
    }

    #[gpui::test]
    fn split_view_pairs_removals_with_additions(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        pane.update(cx, |pane, cx| pane.set_split(true, cx));
        pane.read_with(cx, |pane, _| {
            assert!(pane.rows.contains(&DiffRow::Code {
                file: 0,
                hunk: Some(0),
                old: Some(CodeLine {
                    kind: LineKind::Deletion,
                    number: 11
                }),
                new: Some(CodeLine {
                    kind: LineKind::Addition,
                    number: 11
                }),
            }));
        });
    }

    #[gpui::test]
    fn find_counts_matches_and_enter_moves_between_them(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        cx.update(|window, cx| pane.read(cx).focus.focus(window));
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("e");
        let count = pane.read_with(cx, |pane, _| {
            assert!(pane.show_search);
            pane.matches.len()
        });
        assert!(count >= 4, "keep, new, before, after… contain e: {count}");
        cx.simulate_keystrokes("enter");
        pane.read_with(cx, |pane, _| assert_eq!(pane.match_index, 1));
        cx.simulate_keystrokes("shift-enter shift-enter");
        pane.read_with(cx, |pane, _| assert_eq!(pane.match_index, count - 1));
        cx.simulate_keystrokes("escape");
        pane.read_with(cx, |pane, _| {
            assert!(!pane.show_search && pane.matches.is_empty())
        });
    }

    fn click_line(cx: &mut VisualTestContext, selector: &'static str, modifiers: gpui::Modifiers) {
        let at = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_mouse_down(at, MouseButton::Left, modifiers);
        cx.simulate_mouse_up(at, MouseButton::Left, modifiers);
    }

    #[gpui::test]
    fn shift_click_extends_within_a_hunk_but_not_across_hunks(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let range = |pane: &Entity<DiffPane>, cx: &mut VisualTestContext| {
            pane.read_with(cx, |pane, _| {
                pane.selection().map(|s| (s.hunk, s.start_line, s.end_line))
            })
        };
        click_line(cx, "code-0-new-10", gpui::Modifiers::none());
        click_line(cx, "code-0-new-12", gpui::Modifiers::shift());
        assert_eq!(range(&pane, cx), Some((0, 10, 12)));
        // The second hunk starts a new selection instead of spanning both.
        click_line(cx, "code-0-new-61", gpui::Modifiers::shift());
        assert_eq!(range(&pane, cx), Some((1, 61, 61)));
        click_line(cx, "code-0-new-60", gpui::Modifiers::shift());
        assert_eq!(range(&pane, cx), Some((1, 60, 61)));
    }

    #[gpui::test]
    fn stale_context_cannot_complete_a_new_same_path_request(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let events = context_events(&pane, cx);
        pane.update(cx, |pane, cx| {
            pane.set_context_head(Some("head1".into()), cx);
            pane.expand_context(0, 1, ExpandDirection::Up, cx);
        });
        let old = events.borrow_mut().pop().unwrap();
        let old_text: String = (1..=80).map(|n| format!("old {n}\n")).collect();
        let delayed = ContentPresentation::new(old.path(), &diff_model::content_lines(&old_text));

        // The new head reorders the same patches while the old expansion is in flight.
        let mut reordered = sample();
        reordered.reverse();
        pane.update(cx, |pane, cx| {
            pane.set_context_head(Some("head2".into()), cx);
            pane.expand_context(0, 1, ExpandDirection::All, cx);
            pane.set_files("head2".into(), Arc::new(reordered), cx);
        });
        cx.run_until_parked();
        assert!(
            events.borrow().is_empty(),
            "the old diff cannot ask for head2"
        );
        pane.update(cx, |pane, cx| {
            pane.expand_context(1, 1, ExpandDirection::Up, cx);
        });
        let new = events.borrow_mut().pop().unwrap();
        assert_eq!(old.path(), new.path());

        // Deliver an old fetch success, an old fetch failure, and an old
        // background presentation after the new request has started.
        pane.update(cx, |pane, cx| {
            pane.set_file_content(old.clone(), old_text, cx);
            pane.content_failed(&old, cx);
            pane.apply_content(&old, delayed, cx);
        });
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            assert!(pane.expects_content(&new));
            assert!(pane.line_row(1, Side::New, 13).is_none());
        });

        let new_text: String = (1..=80).map(|n| format!("new {n}\n")).collect();
        pane.update(cx, |pane, cx| pane.set_file_content(new, new_text, cx));
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            let line = &pane.files[1].content.as_ref().unwrap().lines[12];
            assert_eq!(line.text.as_str(), "new 13");
            assert!(pane.line_row(1, Side::New, 13).is_some());
        });
    }

    #[gpui::test]
    fn refreshes_fold_only_newly_viewed_files(cx: &mut TestAppContext) {
        let store = Arc::new(MemoryViewedStore::with(["src/a.rs"]));
        let (pane, cx) = open_with(cx, store.clone());
        pane.read_with(cx, |pane, _| {
            assert!(!pane.is_expanded("src/a.rs"), "viewed files start folded");
            assert!(pane.is_expanded("src/b.rs"));
        });
        // The reviewer reopens a viewed file; a refresh keeps it open.
        pane.update(cx, |pane, cx| pane.toggle_file("src/a.rs", cx));
        pane.update(cx, |pane, cx| install_test_files(pane, sample(), cx));
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| assert!(pane.is_expanded("src/a.rs")));
        // A file marked viewed elsewhere since the last load folds on the next.
        store.set_viewed("src/b.rs", true);
        pane.update(cx, |pane, cx| install_test_files(pane, sample(), cx));
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            assert!(pane.is_expanded("src/a.rs"));
            assert!(!pane.is_expanded("src/b.rs"));
        });
        // Another pull request starts over: auto-expand, and its own viewed marks fold.
        pane.update(cx, |pane, cx| {
            pane.reset_for_pr(Arc::new(MemoryViewedStore::with(["src/a.rs"])), cx);
            install_test_files(pane, sample(), cx);
        });
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            assert!(!pane.is_expanded("src/a.rs"));
            assert!(pane.is_expanded("src/b.rs"));
        });
    }

    #[gpui::test]
    fn scrolling_to_a_file_keeps_it_folded_and_opening_expands(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        pane.update(cx, |pane, cx| {
            pane.toggle_file("src/b.rs", cx);
            pane.scroll_to_file("src/b.rs", cx);
            assert!(!pane.is_expanded("src/b.rs"));
            assert_eq!(pane.selected_path(), Some("src/b.rs"));
            pane.open_file("src/b.rs", cx);
            assert!(pane.is_expanded("src/b.rs"));
        });
    }

    #[gpui::test]
    fn batched_blocks_and_invalidation_keep_rows_in_step(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        let ids = pane.update(cx, |pane, cx| {
            pane.insert_blocks(
                vec![
                    (
                        BlockAnchor::Line {
                            path: "src/a.rs".into(),
                            side: Side::New,
                            line: 10,
                        },
                        text_block("one"),
                    ),
                    (
                        BlockAnchor::File {
                            path: "src/b.rs".into(),
                        },
                        text_block("two"),
                    ),
                ],
                cx,
            )
        });
        cx.run_until_parked();
        pane.update(cx, |pane, cx| {
            let row = pane.block_row(ids[0]).unwrap();
            let before = pane.rows.clone();
            pane.invalidate_block(ids[0], cx);
            assert_eq!(pane.rows, before);
            assert_eq!(pane.list.item_count(), pane.rows.len());
            assert_eq!(pane.block_row(ids[0]), Some(row));
            let replaced = pane.set_blocks(
                vec![(
                    BlockAnchor::File {
                        path: "src/a.rs".into(),
                    },
                    text_block("three"),
                )],
                cx,
            );
            assert!(pane.block_row(ids[0]).is_none() && pane.block_row(ids[1]).is_none());
            assert_eq!(
                pane.block_row(replaced[0]),
                Some(pane.header_row(0).unwrap() + 1)
            );
            assert_eq!(pane.list.item_count(), pane.rows.len());
            pane.invalidate_block(BlockId::MAX, cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn split_pairs_survive_no_newline_markers(cx: &mut TestAppContext) {
        let (pane, cx) = open(cx);
        pane.update(cx, |pane, cx| {
            pane.reset_for_pr(Arc::new(MemoryViewedStore::default()), cx);
            install_test_files(
                pane,
                vec![pr_file(
                    "x.json",
                    "@@ -1,2 +1,2 @@\n {\n-}\n\\ No newline at end of file\n+} \n\\ No newline at end of file",
                )],
                cx,
            );
            pane.set_split(true, cx);
        });
        cx.run_until_parked();
        pane.read_with(cx, |pane, _| {
            assert!(pane.rows.contains(&DiffRow::Code {
                file: 0,
                hunk: Some(0),
                old: Some(CodeLine {
                    kind: LineKind::Deletion,
                    number: 2
                }),
                new: Some(CodeLine {
                    kind: LineKind::Addition,
                    number: 2
                }),
            }));
            let markers: Vec<_> = pane
                .rows
                .iter()
                .filter_map(|row| match row {
                    DiffRow::NoNewline { old, .. } => Some(*old),
                    _ => None,
                })
                .collect();
            assert_eq!(markers, [true, false]);
        });
    }
}
