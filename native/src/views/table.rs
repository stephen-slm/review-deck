//! The PR table (`frontend/src/components/pr/PRTable.tsx`) and its vim keys
//! (`hooks/useVimNavigation.ts`, `stores/vimStore.ts`).
//!
//! A [`PrTable`] shows one [`TableSource`]: it reads the list from [`AppState::prs`],
//! applies the client-side filters, search, sort and grouping from
//! `review_deck_core::services::filters`, and renders the rows virtualised. Like the web
//! table it auto-fills a page when filters drop rows, keeps its toggles, sort and selection
//! while mounted, and resets them when remounted (a route or tab change).

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, Div, Entity, FocusHandle,
    Focusable, FontWeight, Hsla, IntoElement, KeyBinding, MouseDownEvent, Pixels, ScrollStrategy,
    SharedString, Stateful, Subscription, UniformListScrollHandle, Window, actions, canvas,
    deferred, div, img, point, prelude::*, px, rgb, uniform_list,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, IconNamed, Sizable};
use review_deck_core::github::models::PullRequest;
use review_deck_core::services::Core;
use review_deck_core::services::clipboard::{CopyGrouping, format_prs, format_single_pr};
use review_deck_core::services::filters::{self, TableFilters};
use review_deck_core::services::flags;
use review_deck_core::services::format::{Staleness, estimate_review_time, staleness, time_ago};
use review_deck_core::services::pagination::{PAGE_SIZE_OPTIONS, PageDirection};
use review_deck_core::services::table::{SortColumn, compare, matches_search, timestamp};

use crate::activity::ActivityIndicator;
use crate::assets::AppIcon;
use crate::prs::{ListKey, PrStore};
use crate::route::Route;
use crate::state::AppState;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::badges::{self, ChecksStatus};
use crate::ui::toast::ToastKind;
use crate::views::{TEXT_SM, TEXT_XS};

pub const KEY_CONTEXT: &str = "PrTable";
/// Every row and group header has this height, so the list can be virtualised.
pub const ROW_HEIGHT: f32 = 34.;
/// Shift+J/K scroll distance (`scrollBy({ top: 150 })`).
const SCROLL_STEP: f32 = 150.;
const COPY_FLASH: Duration = Duration::from_millis(1500);
/// The copy-all button's flash key (`"__all__"`).
const COPY_ALL: &str = "__all__";

actions!(
    pr_table,
    [
        SelectNext,
        SelectPrev,
        SelectFirst,
        SelectLast,
        OpenSelected,
        OpenInBrowser,
        NextPage,
        PrevPage,
        FocusSearch,
        Refresh,
        ToggleVisual,
        TogglePick,
        CopySelection,
        HideSelected,
        MarkSelectedReady,
        MergeSelected,
        ToggleDrafts,
        ToggleStacked,
        ToggleApproved,
        Escape,
        SubmitSearch,
        ScrollDown,
        ScrollUp
    ]
);

/// The list keys. They only fire while the table (not its search box) has focus, as the
/// web `vim()` wrapper ignored keys while an input was focused.
pub fn bind_keys(cx: &mut App) {
    let list = Some("PrTable && !Input");
    cx.bind_keys([
        KeyBinding::new("j", SelectNext, list),
        KeyBinding::new("k", SelectPrev, list),
        KeyBinding::new("g g", SelectFirst, list),
        KeyBinding::new("shift-g", SelectLast, list),
        KeyBinding::new("enter", OpenSelected, list),
        KeyBinding::new("l", OpenSelected, list),
        KeyBinding::new("o", OpenInBrowser, list),
        KeyBinding::new("n", NextPage, list),
        KeyBinding::new("shift-n", PrevPage, list),
        KeyBinding::new("/", FocusSearch, list),
        KeyBinding::new("shift-r", Refresh, list),
        KeyBinding::new("v", ToggleVisual, list),
        KeyBinding::new("space", TogglePick, list),
        KeyBinding::new("c", CopySelection, list),
        KeyBinding::new("x", HideSelected, list),
        KeyBinding::new("t", ToggleDrafts, list),
        KeyBinding::new("s", ToggleStacked, list),
        KeyBinding::new("f", ToggleApproved, list),
        KeyBinding::new("shift-j", ScrollDown, list),
        KeyBinding::new("shift-k", ScrollUp, list),
        // Also from the search box, which passes Escape on: it leaves the box.
        KeyBinding::new("escape", Escape, Some(KEY_CONTEXT)),
        // The single-line search box passes Enter on; it returns to the list instead of
        // reaching the text input as a newline.
        KeyBinding::new("enter", SubmitSearch, Some("PrTable > Input")),
    ]);
}

/// Which list a table shows, and with which of `PRTable`'s props.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableSource {
    /// My PRs, Open tab.
    MyOpen,
    /// My PRs, Recently Merged tab.
    MyMerged,
    /// Reviews: review requests plus reviewed-by-me.
    Reviews,
    /// Flagged: flagged PRs from the review lists, one page.
    Flagged,
}

impl TableSource {
    /// The paginated list behind the table; none for Flagged.
    pub fn list_key(self, store: &PrStore) -> Option<ListKey> {
        match self {
            Self::MyOpen => Some(ListKey::MyPrs),
            Self::MyMerged => Some(ListKey::MyRecentMerged),
            Self::Reviews => Some(ListKey::reviews(store.settings.reviews_just_me)),
            Self::Flagged => None,
        }
    }

    /// What `R` and the Refresh button reload (`forceRefresh`); Flagged had none.
    pub fn refresh_keys(self, store: &PrStore) -> Vec<ListKey> {
        match self {
            Self::MyOpen => vec![ListKey::MyPrs],
            Self::MyMerged => vec![ListKey::MyRecentMerged],
            Self::Reviews => {
                let just_me = store.settings.reviews_just_me;
                let mut keys = vec![ListKey::reviews(just_me)];
                if !just_me {
                    keys.push(ListKey::ReviewedByMe);
                }
                keys
            }
            Self::Flagged => Vec::new(),
        }
    }

    pub fn is_loading(self, store: &PrStore) -> bool {
        match self {
            Self::Reviews => {
                let just_me = store.settings.reviews_just_me;
                store.list(ListKey::reviews(just_me)).loading
                    || (!just_me && store.list(ListKey::ReviewedByMe).loading)
            }
            Self::Flagged => false,
            _ => self.list_key(store).is_some_and(|k| store.list(k).loading),
        }
    }

    fn show_author(self) -> bool {
        matches!(self, Self::Reviews | Self::Flagged)
    }

    fn merged_timestamp(self) -> bool {
        self == Self::MyMerged
    }

    fn group_by_repo(self) -> bool {
        self != Self::Flagged
    }

    fn uses_teams(self) -> bool {
        matches!(self, Self::MyOpen | Self::Reviews)
    }

    /// Only the Reviews table had a viewer, hide, priorities and hidden PRs.
    fn is_reviews(self) -> bool {
        self == Self::Reviews
    }

    fn can_merge(self) -> bool {
        matches!(self, Self::MyOpen | Self::Reviews)
    }

    fn shows_flags(self) -> bool {
        matches!(self, Self::Reviews | Self::Flagged)
    }

    fn empty_message(self, store: &PrStore) -> &'static str {
        match self {
            Self::MyOpen => "No open pull requests found.",
            Self::MyMerged => "No recently merged pull requests.",
            Self::Reviews if store.settings.reviews_just_me => {
                "No pull requests explicitly requesting your review."
            }
            Self::Reviews => "No review requests or reviewed pull requests.",
            Self::Flagged => "No flagged pull requests.",
        }
    }

    /// The rows before table filters (`data`), in the page's default order: the Reviews
    /// page merges its lists, drops filtered authors and puts priorities first, each
    /// oldest-created first; the My PRs pages show the newest-created first.
    pub fn data(self, store: &PrStore, viewer_login: &str) -> Vec<PullRequest> {
        match self {
            Self::MyOpen => filters::newest_first(store.items(ListKey::MyPrs)),
            Self::MyMerged => filters::newest_first(store.items(ListKey::MyRecentMerged)),
            Self::Reviews => {
                let just_me = store.settings.reviews_just_me;
                let merged = filters::merge_review_lists(
                    store.items(ListKey::reviews(just_me)),
                    store.items(ListKey::ReviewedByMe),
                    viewer_login,
                    just_me,
                );
                let kept = filters::exclude_authors(&merged, &store.settings.filtered_review_users);
                filters::sort_by_priority(
                    &filters::oldest_first(&kept),
                    &store.settings.priority_names,
                )
            }
            Self::Flagged => store.flagged(),
        }
    }
}

/// A table column, in `PRTable`'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Number,
    Title,
    Author,
    State,
    Size,
    Diff,
    Review,
    Checks,
    Time,
    Reason,
    Actions,
}

impl Column {
    fn header(self, merged: bool) -> &'static str {
        match self {
            Self::Number => "#",
            Self::Title => "Title",
            Self::Author => "Author",
            Self::State => "State",
            Self::Size => "Size",
            Self::Diff => "+/-",
            Self::Review => "Review",
            Self::Checks => "CI",
            Self::Time if merged => "Merged",
            Self::Time => "Updated",
            Self::Reason => "Reason",
            Self::Actions => "",
        }
    }

    pub fn sortable(self) -> bool {
        self.sort_key().is_some()
    }

    /// The core sort column; display columns (`+/-`, Reason, actions) do not sort.
    pub fn sort_key(self) -> Option<SortColumn> {
        Some(match self {
            Self::Number => SortColumn::Number,
            Self::Title => SortColumn::Title,
            Self::Author => SortColumn::Author,
            Self::State => SortColumn::State,
            Self::Size => SortColumn::Size,
            Self::Review => SortColumn::Review,
            Self::Checks => SortColumn::Checks,
            Self::Time => SortColumn::Time,
            Self::Diff | Self::Reason | Self::Actions => return None,
        })
    }

    fn width(self, actions: f32) -> Option<f32> {
        match self {
            Self::Number => Some(88.),
            Self::Title => None,
            Self::Author => Some(120.),
            Self::State => Some(90.),
            Self::Size => Some(90.),
            Self::Diff => Some(90.),
            Self::Review => Some(100.),
            Self::Checks => Some(40.),
            Self::Time => Some(80.),
            Self::Reason => Some(150.),
            Self::Actions => Some(actions),
        }
    }

    fn debug_name(self) -> &'static str {
        match self {
            Self::Number => "number",
            Self::Title => "title",
            Self::Author => "author",
            Self::State => "state",
            Self::Size => "size",
            Self::Diff => "diff",
            Self::Review => "review",
            Self::Checks => "checks",
            Self::Time => "time",
            Self::Reason => "reason",
            Self::Actions => "actions",
        }
    }
}

fn columns(source: TableSource) -> Vec<Column> {
    let mut cols = vec![Column::Number, Column::Title];
    if source.show_author() {
        cols.push(Column::Author);
    }
    cols.extend([
        Column::State,
        Column::Size,
        Column::Diff,
        Column::Review,
        Column::Checks,
        Column::Time,
    ]);
    if source == TableSource::Flagged {
        cols.push(Column::Reason);
    }
    cols.push(Column::Actions);
    cols
}

/// One shown PR and what its cells need.
#[derive(Clone, Debug)]
pub struct Row {
    pub pr: PullRequest,
    pub stacked_on: Option<String>,
    pub my_review: bool,
    pub priority: bool,
    pub flagged: bool,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// A group header (team or repo).
    Separator(SharedString),
    /// An index into [`Computed::rows`].
    Row(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageView {
    pub current_page: usize,
    pub page_size: i64,
    pub total_count: i64,
    pub total_pages: i64,
    pub has_next: bool,
}

/// The table's rows for the current state, rebuilt whenever the store or a toggle changes
/// (never while rendering).
#[derive(Clone, Debug, Default)]
pub struct Computed {
    /// Rows before table filters (`data`), the stack context for copies.
    pub data: Vec<PullRequest>,
    /// Rows after table filters, before search (`filteredData`).
    pub filtered: Vec<PullRequest>,
    /// Shown rows in order; selection indexes into this.
    pub rows: Vec<Row>,
    pub items: Vec<Item>,
    /// `rows[i]`'s position in `items`.
    row_items: Vec<usize>,
    pub loading: bool,
    pub page: PageView,
    pub viewer_login: String,
}

pub struct PrTable {
    state: Entity<AppState>,
    source: TableSource,
    focus: FocusHandle,
    search: Entity<InputState>,
    scroll: UniformListScrollHandle,
    sorting: Option<(Column, bool)>,
    local_hide_stacked: Option<bool>,
    local_hide_drafts: Option<bool>,
    hide_approved: bool,
    selected: Option<usize>,
    visual_anchor: Option<usize>,
    picked: BTreeSet<usize>,
    copy_menu_open: bool,
    /// The Copy button's bounds, so a press on it is not an outside press for the menu.
    copy_button_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    copied: Option<(String, u64)>,
    merging: Option<String>,
    merge_activity: Entity<ActivityIndicator>,
    computed: Computed,
    /// Shown PRs with a cached AI review, and when it was made (the sparkles indicator).
    ai_reviewed: std::collections::HashMap<String, review_deck_core::time::GoTime>,
    /// The shown IDs and review revision last asked about, so a recompute re-reads the
    /// reviews only when either changed.
    ai_query: Option<(Vec<String>, u64)>,
    _subscriptions: Vec<Subscription>,
}

impl PrTable {
    pub fn new(
        state: Entity<AppState>,
        source: TableSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = state.read(cx).prs.search.clone();
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter pull requests...")
                .default_value(query)
        });
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| {
                this.recompute(cx);
                cx.notify();
            }),
            cx.subscribe(&search, |this, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.state
                        .update(cx, |state, cx| state.set_list_search(value, cx));
                }
            }),
        ];
        let mut table = Self {
            state,
            source,
            focus: cx.focus_handle(),
            search,
            scroll: UniformListScrollHandle::new(),
            sorting: None,
            // The Reviews page starts with stacked PRs hidden; the toggle still shows them.
            local_hide_stacked: source.is_reviews().then_some(true),
            local_hide_drafts: None,
            hide_approved: false,
            selected: None,
            visual_anchor: None,
            picked: BTreeSet::new(),
            copy_menu_open: false,
            copy_button_bounds: Rc::default(),
            copied: None,
            merging: None,
            merge_activity: cx.new(|_| ActivityIndicator::new()),
            computed: Computed::default(),
            ai_reviewed: Default::default(),
            ai_query: None,
            _subscriptions: subscriptions,
        };
        table.recompute(cx);
        table
    }

    pub fn source(&self) -> TableSource {
        self.source
    }

    pub fn computed(&self) -> &Computed {
        &self.computed
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn search_input(&self) -> &Entity<InputState> {
        &self.search
    }

    pub fn copy_menu_open(&self) -> bool {
        self.copy_menu_open
    }

    pub fn sorting(&self) -> Option<(Column, bool)> {
        self.sorting
    }

    /// Visible PR node IDs in order.
    pub fn visible_ids(&self) -> Vec<String> {
        self.computed
            .rows
            .iter()
            .map(|r| r.pr.node_id.clone())
            .collect()
    }

    fn filters(&self, store: &PrStore, viewer_login: &str) -> TableFilters {
        let settings = &store.settings;
        let reviews = self.source.is_reviews();
        TableFilters {
            direct_review_requests_only: reviews && settings.reviews_just_me,
            filter_bots: settings.filter_bots,
            hide_stacked: self.local_hide_stacked.unwrap_or(settings.hide_stacked),
            hide_drafts: self.local_hide_drafts.unwrap_or(settings.hide_drafts),
            hide_approved: self.hide_approved,
            hidden: if reviews {
                settings.hidden.clone()
            } else {
                Default::default()
            },
            viewer_login: if reviews {
                viewer_login.to_string()
            } else {
                String::new()
            },
        }
    }

    fn hide_stacked(&self, cx: &App) -> bool {
        self.local_hide_stacked
            .unwrap_or(self.state.read(cx).prs.settings.hide_stacked)
    }

    fn hide_drafts(&self, cx: &App) -> bool {
        self.local_hide_drafts
            .unwrap_or(self.state.read(cx).prs.settings.hide_drafts)
    }

    /// Rebuilds [`Self::computed`] and starts an auto-fill fetch when filters left the
    /// page short.
    fn recompute(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let store = &state.prs;
        let source = self.source;
        let viewer = state.viewer_login().to_string();
        let table_viewer = if source.is_reviews() {
            viewer.clone()
        } else {
            String::new()
        };
        let merged = source.merged_timestamp();

        let data = source.data(store, &viewer);
        let table_filters = self.filters(store, &viewer);
        let filtered = table_filters.apply(&data);

        let mut shown: Vec<PullRequest> = filtered
            .iter()
            .filter(|pr| matches_search(pr, &store.search, source.show_author(), merged))
            .cloned()
            .collect();
        if let Some((column, desc)) = self.sorting
            && let Some(column) = column.sort_key()
        {
            shown.sort_by(|a, b| {
                let ord = compare(column, a, b, merged);
                if desc { ord.reverse() } else { ord }
            });
        }

        let empty_names = Default::default();
        let priority_names = if source.is_reviews() {
            &store.settings.priority_names
        } else {
            &empty_names
        };
        let mut groups = if source.uses_teams() {
            filters::group_by_teams(&shown, &store.settings.teams, &table_viewer, priority_names)
        } else {
            vec![filters::PrGroup {
                label: String::new(),
                prs: shown,
            }]
        };
        if source.group_by_repo() {
            let ordered: Vec<PullRequest> = groups.into_iter().flat_map(|g| g.prs).collect();
            groups = filters::group_by_repo(&ordered);
        }

        let rules = &store.settings.flag_rules;
        let mut rows = Vec::new();
        let mut items = Vec::new();
        let mut row_items = Vec::new();
        for group in groups {
            if !group.label.is_empty() && !group.prs.is_empty() {
                items.push(Item::Separator(group.label.into()));
            }
            for pr in group.prs {
                row_items.push(items.len());
                items.push(Item::Row(rows.len()));
                rows.push(Row {
                    stacked_on: filters::stacked_on(&pr).map(str::to_string),
                    my_review: !table_viewer.is_empty()
                        && pr.reviews.iter().any(|r| r.author == table_viewer),
                    priority: !priority_names.is_empty()
                        && filters::is_priority(&pr, priority_names),
                    flagged: source.shows_flags() && flags::is_flagged(rules, &pr),
                    reasons: if source == TableSource::Flagged {
                        flags::flag_reasons(rules, &pr)
                    } else {
                        Vec::new()
                    },
                    pr,
                });
            }
        }

        let loading = source.is_loading(store);
        let page = match source.list_key(store) {
            Some(key) => {
                let pg = &store.list(key).page;
                PageView {
                    current_page: pg.current_page,
                    page_size: pg.page_size,
                    total_count: pg.total_count,
                    total_pages: pg.total_pages(),
                    has_next: pg.has_next_page,
                }
            }
            // Flagged shows everything on one page.
            None => PageView {
                current_page: 1,
                page_size: if data.is_empty() {
                    10
                } else {
                    data.len() as i64
                },
                total_count: data.len() as i64,
                total_pages: 1,
                has_next: false,
            },
        };

        let fetch_more = source.list_key(store).filter(|_| {
            store.error.is_none()
                && table_filters.should_fetch_more(
                    filtered.len(),
                    data.len(),
                    page.page_size.max(0) as usize,
                    page.has_next,
                    loading,
                )
        });

        self.computed = Computed {
            data,
            filtered,
            rows,
            items,
            row_items,
            loading,
            page,
            viewer_login: table_viewer,
        };
        self.refresh_ai_reviewed(cx);
        // `setListLength`: clamp the cursor when the list shrank.
        let len = self.computed.rows.len();
        if self.selected.is_some_and(|i| i >= len) {
            self.selected = len.checked_sub(1);
        }
        if let Some(key) = fetch_more {
            self.state
                .update(cx, |state, cx| state.append_list_page(key, cx));
        }
    }

    /// Reads, off the UI thread, which shown rows have a cached AI review, when the rows
    /// or the review revision changed.
    fn refresh_ai_reviewed(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (Some(core), revision) = (state.core.clone(), state.ai_reviews_revision) else {
            return;
        };
        let mut ids: Vec<String> = self
            .computed
            .rows
            .iter()
            .map(|row| row.pr.node_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        let key = (ids, revision);
        if self.ai_query.as_ref() == Some(&key) {
            return;
        }
        self.ai_query = Some(key.clone());
        let ids = key.0.clone();
        let task = cx.background_spawn(async move { core.db().ai_reviewed_at(&ids) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.ai_query.as_ref() != Some(&key) {
                    return;
                }
                match result {
                    Ok(found) => this.ai_reviewed = found,
                    Err(error) => crate::debug_log::report(
                        "table",
                        format!("ai reviews: {error}"),
                        crate::debug_log::LogLevel::Warn,
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// When the PR's cached AI review was made, if it has one.
    pub fn ai_reviewed_at(&self, node_id: &str) -> Option<review_deck_core::time::GoTime> {
        self.ai_reviewed.get(node_id).cloned()
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.recompute(cx);
        cx.notify();
    }

    fn reveal_selected(&self) {
        if let Some(item) = self.selected.and_then(|i| self.computed.row_items.get(i)) {
            self.scroll.scroll_to_item(*item, ScrollStrategy::Top);
        }
    }

    fn set_selected(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.selected = index;
        self.reveal_selected();
        cx.notify();
    }

    /// `moveSelection`: starts at an end, and moving past either end deselects.
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.computed.rows.len();
        if len == 0 {
            return;
        }
        let next = match self.selected {
            None if delta > 0 => Some(0),
            None => Some(len - 1),
            Some(i) => i.checked_add_signed(delta).filter(|next| *next < len),
        };
        self.set_selected(next, cx);
    }

    /// `getAllSelectedIndices`: picked rows plus the visual range, ascending.
    pub fn selected_indices(&self) -> Vec<usize> {
        let mut all = self.picked.clone();
        if let (Some(anchor), Some(cursor)) = (self.visual_anchor, self.selected) {
            all.extend(anchor.min(cursor)..=anchor.max(cursor));
        }
        all.into_iter().collect()
    }

    fn exit_visual(&mut self) {
        self.visual_anchor = None;
        self.picked.clear();
    }

    /// Rows to act on: the selection, else the cursor row. Also whether a selection was used.
    fn targets(&self) -> (Vec<PullRequest>, bool) {
        let indices = self.selected_indices();
        if !indices.is_empty() {
            let prs = indices
                .iter()
                .filter_map(|i| self.computed.rows.get(*i))
                .map(|r| r.pr.clone())
                .collect();
            return (prs, true);
        }
        let prs = self
            .selected
            .and_then(|i| self.computed.rows.get(i))
            .map(|r| vec![r.pr.clone()])
            .unwrap_or_default();
        (prs, false)
    }

    fn flash(&mut self, key: String, cx: &mut Context<Self>) {
        let generation = self.copied.as_ref().map_or(0, |(_, g)| g + 1);
        self.copied = Some((key, generation));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPY_FLASH).await;
            this.update(cx, |this, cx| {
                if this.copied.as_ref().is_some_and(|(_, g)| *g == generation) {
                    this.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn thresholds(&self, cx: &App) -> review_deck_core::services::PrSizeThresholds {
        self.state.read(cx).prs.settings.thresholds
    }

    /// The selected PRs (or the cursor row) that are open drafts `viewer` opened, which
    /// Mark Ready for Review applies to.
    pub fn ready_targets(&self, viewer: &str) -> Vec<PullRequest> {
        if viewer.is_empty() {
            return Vec::new();
        }
        let (prs, _) = self.targets();
        prs.into_iter()
            .filter(|pr| pr.is_draft && pr.state == "OPEN" && pr.author == viewer)
            .collect()
    }

    /// The selected PRs (or the cursor row) the row's merge button would merge.
    pub fn merge_targets(&self) -> Vec<PullRequest> {
        if !self.source.can_merge() {
            return Vec::new();
        }
        let (prs, _) = self.targets();
        prs.into_iter().filter(can_merge).collect()
    }

    /// The palette's bulk Mark Ready for Review, on [`Self::ready_targets`].
    fn mark_selected_ready(&mut self, cx: &mut Context<Self>) {
        let viewer = self.state.read(cx).viewer_login().to_owned();
        let prs = self.ready_targets(&viewer);
        self.run_bulk(
            prs,
            Bulk {
                done: "ready for review",
                verb: "Marked",
                failed: "Could not mark ready for review",
            },
            |core, pr| {
                core.pull_requests()
                    .mark_ready_for_review(&pr.node_id)
                    .map_err(|e| e.to_string())
            },
            cx,
        );
    }

    /// The palette's bulk merge: squash-merges each of [`Self::merge_targets`], as the
    /// row's merge button does.
    fn merge_selected(&mut self, cx: &mut Context<Self>) {
        let prs = self.merge_targets();
        self.run_bulk(
            prs,
            Bulk {
                done: "",
                verb: "Merged",
                failed: "Could not merge",
            },
            |core, pr| {
                core.pull_requests()
                    .merge_pr(&pr.node_id, "SQUASH")
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            cx,
        );
    }

    /// Runs `op` on each PR in turn (later ones still run when one fails), leaves visual
    /// mode, then reports in a toast and refreshes the lists.
    fn run_bulk(
        &mut self,
        prs: Vec<PullRequest>,
        text: Bulk,
        op: fn(&Core, &PullRequest) -> std::result::Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.state.read(cx).core.clone() else {
            return;
        };
        if prs.is_empty() {
            return;
        }
        self.exit_visual();
        cx.notify();
        let total = prs.len();
        let work = cx.background_spawn(async move {
            prs.iter()
                .filter_map(|pr| op(&core, pr).err().map(|e| format!("#{}: {e}", pr.number)))
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let errors = work.await;
            this.update(cx, |this, cx| {
                let (message, kind) = text.message(total - errors.len(), &errors);
                this.state.update(cx, |state, cx| {
                    state.toast(message, kind, cx);
                });
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `c`: copy the selection (or the cursor row) grouped by repo, then leave visual mode.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let (prs, _) = self.targets();
        if prs.is_empty() {
            return;
        }
        let text = format_prs(
            &prs,
            CopyGrouping::Repo,
            &self.thresholds(cx),
            Some(&self.computed.data),
        );
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.flash(COPY_ALL.into(), cx);
        self.exit_visual();
        cx.notify();
    }

    /// The Copy menu: every filtered row (`handleCopyAll`).
    fn copy_all(&mut self, grouping: CopyGrouping, cx: &mut Context<Self>) {
        self.copy_menu_open = false;
        let text = format_prs(
            &self.computed.filtered,
            grouping,
            &self.thresholds(cx),
            Some(&self.computed.data),
        );
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.flash(COPY_ALL.into(), cx);
    }

    fn copy_row(&mut self, pr: &PullRequest, cx: &mut Context<Self>) {
        let text = format_single_pr(pr, &self.thresholds(cx), None);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.flash(pr.node_id.clone(), cx);
    }

    /// `o`: open the selection (or the cursor row) on GitHub.
    fn open_in_browser(&mut self, cx: &mut Context<Self>) {
        let (prs, used_selection) = self.targets();
        for pr in &prs {
            cx.open_url(&pr.url);
        }
        if used_selection {
            self.exit_visual();
            cx.notify();
        }
    }

    fn open_detail(&mut self, node_id: String, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.navigate(Route::Detail { node_id }, cx)
        });
    }

    fn change_page(&mut self, direction: PageDirection, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let Some(key) = self.source.list_key(&state.prs) else {
            return;
        };
        let page = self.computed.page;
        let allowed = match direction {
            PageDirection::Next => page.has_next,
            PageDirection::Prev | PageDirection::First => page.current_page > 1,
        };
        if allowed {
            self.state
                .update(cx, |state, cx| state.go_to_list_page(key, direction, cx));
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let keys = self.source.refresh_keys(&self.state.read(cx).prs);
        if keys.is_empty() {
            return;
        }
        self.state.update(cx, |state, cx| {
            state.clear_list_error(cx);
            for key in keys {
                state.refresh_list(key, cx);
            }
        });
    }

    fn toggle_sort(&mut self, column: Column, cx: &mut Context<Self>) {
        let Some(key) = column.sort_key() else {
            return;
        };
        let first = key.first_sort_desc();
        self.sorting = match self.sorting {
            Some((c, desc)) if c == column && desc == first => Some((column, !first)),
            Some((c, _)) if c == column => None,
            _ => Some((column, first)),
        };
        self.refilter(cx);
    }

    fn toggle_drafts(&mut self, cx: &mut Context<Self>) {
        self.local_hide_drafts = Some(!self.hide_drafts(cx));
        self.refilter(cx);
    }

    fn toggle_stacked(&mut self, cx: &mut Context<Self>) {
        self.local_hide_stacked = Some(!self.hide_stacked(cx));
        self.refilter(cx);
    }

    fn toggle_approved(&mut self, cx: &mut Context<Self>) {
        if self.source.is_reviews() && !self.state.read(cx).viewer_login().is_empty() {
            self.hide_approved = !self.hide_approved;
            self.refilter(cx);
        }
    }

    fn hide(&mut self, node_id: String, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.hide_pr(&node_id, cx));
    }

    fn merge(&mut self, node_id: String, cx: &mut Context<Self>) {
        if self.merging.is_some() {
            return;
        }
        self.merging = Some(node_id.clone());
        let color = Palette::current(cx).muted;
        self.merge_activity
            .update(cx, |activity, cx| activity.set_active(true, color, cx));
        cx.notify();
        let keys = self.source.refresh_keys(&self.state.read(cx).prs);
        let table = cx.entity().downgrade();
        self.state.update(cx, |state, cx| {
            state.merge_from_list(
                node_id,
                keys,
                move |_, cx| {
                    table
                        .update(cx, |table, cx| {
                            table.merging = None;
                            table.merge_activity.update(cx, |activity, cx| {
                                activity.set_active(false, gpui::transparent_black(), cx)
                            });
                            cx.notify();
                        })
                        .ok();
                },
                cx,
            )
        });
    }

    fn scroll_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        // A short eased scroll, as `behavior: "smooth"`.
        let scroll = self.scroll.clone();
        cx.spawn(async move |this, cx| {
            const STEPS: usize = 6;
            for _ in 0..STEPS {
                {
                    let state = scroll.0.borrow();
                    let handle = &state.base_handle;
                    let offset = handle.offset();
                    let max = handle.max_offset().height;
                    let y = (offset.y - px(delta / STEPS as f32)).clamp(-max, px(0.));
                    handle.set_offset(point(offset.x, y));
                }
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
        })
        .detach();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.visual_anchor.is_some() || !self.picked.is_empty() {
            self.exit_visual();
            cx.notify();
        } else if self.search.read(cx).focus_handle(cx).is_focused(window) {
            self.focus.focus(window);
            cx.notify();
        } else {
            cx.propagate();
        }
    }
}

impl Focusable for PrTable {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// ---- Rendering ----

fn app_icon(icon: AppIcon, size: f32) -> Icon {
    Icon::default().path(icon.path()).size(px(size))
}

/// A hover tooltip (the web `title` attribute) on `el`.
fn with_tooltip(el: Div, id: String, text: String) -> Stateful<Div> {
    let text = SharedString::from(text);
    el.id(SharedString::from(id)).tooltip(move |window, cx| {
        gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
    })
}

/// `new Date(val).toLocaleString()` in an en-US locale: "11/20/2026, 3:04:05 PM".
pub fn local_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&chrono::Local)
        .format("%-m/%-d/%Y, %-I:%M:%S %p")
        .to_string()
}

fn named_icon(icon: IconName, size: f32) -> Icon {
    Icon::default().path(icon.path()).size(px(size))
}

/// The row's merge button applies: an open, mergeable PR that is approved or needs no
/// review.
fn can_merge(pr: &PullRequest) -> bool {
    !pr.is_draft
        && pr.state == "OPEN"
        && pr.mergeable == "MERGEABLE"
        && (pr.review_decision == "APPROVED" || pr.review_decision.is_empty())
}

/// A bulk action's toast text.
struct Bulk {
    /// After the count: "Marked 2 PRs ready for review".
    done: &'static str,
    verb: &'static str,
    /// When every PR failed.
    failed: &'static str,
}

impl Bulk {
    fn message(&self, done: usize, errors: &[String]) -> (String, ToastKind) {
        let plural = if done == 1 { "" } else { "s" };
        let summary = format!("{} {done} PR{plural} {}", self.verb, self.done)
            .trim_end()
            .to_string();
        match (done, errors.first()) {
            (_, None) => (summary, ToastKind::Success),
            (0, Some(error)) => (format!("{}: {error}", self.failed), ToastKind::Error),
            (_, Some(error)) => (
                format!("{summary}; {} failed: {error}", errors.len()),
                ToastKind::Error,
            ),
        }
    }
}

/// Tailwind `blue-500`, the visual-selection colour.
fn blue() -> Hsla {
    rgb(0x3b82f6).into()
}

fn yellow() -> Hsla {
    rgb(0xeab308).into()
}

fn purple() -> Hsla {
    rgb(0xa855f7).into()
}

fn staleness_color(at: DateTime<Utc>, p: Palette, dark: bool) -> Hsla {
    let hex = match (staleness(at, Utc::now()), dark) {
        (Staleness::VeryStale, false) => 0xef4444,
        (Staleness::VeryStale, true) => 0xf87171,
        (Staleness::Stale, false) => 0xf97316,
        (Staleness::Stale, true) => 0xfb923c,
        (Staleness::Aging, false) => 0xca8a04,
        (Staleness::Aging, true) => 0xfacc15,
        (Staleness::Fresh, _) => return p.muted,
    };
    rgb(hex).into()
}

/// A toolbar toggle (`Stacked hidden`, `Drafts hidden`, `Approved hidden`).
fn toggle_button(
    id: &'static str,
    on: bool,
    icon: AppIcon,
    label: &'static str,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .border_1()
        .px(px(10.))
        .py(px(6.))
        .text_size(px(TEXT_XS))
        .cursor_pointer()
        .map(|el| {
            if on {
                el.border_color(p.accent.opacity(0.5))
                    .bg(p.accent.opacity(0.1))
                    .text_color(p.accent)
                    .hover(move |s| s.bg(p.accent.opacity(0.2)))
            } else {
                el.border_color(p.border)
                    .text_color(p.muted)
                    .hover(move |s| s.bg(p.raised).text_color(p.text))
            }
        })
        .child(app_icon(icon, 14.))
        .child(label)
}

fn icon_button(id: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(gpui::ElementId::Name(id.clone()))
        .debug_selector(move || id.to_string())
        .flex_shrink_0()
        .rounded_sm()
        .p_1()
        .cursor_pointer()
        .text_color(p.muted)
}

impl PrTable {
    fn render_toolbar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let hide_stacked = self.hide_stacked(cx);
        let hide_drafts = self.hide_drafts(cx);
        let has_viewer = self.source.is_reviews() && !self.state.read(cx).viewer_login().is_empty();
        let copied_all = self.copied.as_ref().is_some_and(|(k, _)| k == COPY_ALL);
        let dark = badges::is_dark(cx);
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .max_w(px(384.))
                    .child(Input::new(&self.search).small()),
            )
            .child(
                toggle_button(
                    "toggle-stacked",
                    hide_stacked,
                    AppIcon::Layers,
                    if hide_stacked {
                        "Stacked hidden"
                    } else {
                        "Show all"
                    },
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_stacked(cx))),
            )
            .child(
                toggle_button(
                    "toggle-drafts",
                    hide_drafts,
                    AppIcon::PenLine,
                    if hide_drafts {
                        "Drafts hidden"
                    } else {
                        "Drafts"
                    },
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_drafts(cx))),
            )
            .when(has_viewer, |bar| {
                bar.child(
                    toggle_button(
                        "toggle-approved",
                        self.hide_approved,
                        AppIcon::CircleCheck,
                        if self.hide_approved {
                            "Approved hidden"
                        } else {
                            "Approved"
                        },
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_approved(cx))),
                )
            })
            .when(!self.computed.data.is_empty(), |bar| {
                let menu = self.copy_menu_open.then(|| {
                    let option = |id: &'static str, label: &'static str, grouping: CopyGrouping| {
                        div()
                            .id(id)
                            .debug_selector(move || id.to_string())
                            .px_3()
                            .py(px(6.))
                            .text_size(px(TEXT_XS))
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.raised))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.copy_all(grouping, cx)
                            }))
                            .child(label)
                    };
                    deferred(
                        div()
                            .absolute()
                            .top(px(32.))
                            .right_0()
                            .w(px(176.))
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(p.border)
                            .bg(p.panel)
                            .shadow_md()
                            .on_mouse_down_out(cx.listener(
                                |this, event: &MouseDownEvent, _, cx| {
                                    // The button toggles the menu itself.
                                    let on_button = this
                                        .copy_button_bounds
                                        .get()
                                        .is_some_and(|b| b.contains(&event.position));
                                    if !on_button {
                                        this.copy_menu_open = false;
                                        cx.notify();
                                    }
                                },
                            ))
                            .child(option("copy-none", "No grouping", CopyGrouping::None))
                            .child(option("copy-repo", "Group by repo", CopyGrouping::Repo))
                            .child(option("copy-size", "Group by size", CopyGrouping::Size)),
                    )
                    .with_priority(1)
                });
                bar.child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .child(
                            div()
                                .id("copy-menu")
                                .debug_selector(|| "copy-menu".into())
                                .relative()
                                .flex()
                                .items_center()
                                .gap_1()
                                .rounded_md()
                                .border_1()
                                .border_color(p.border)
                                .px(px(10.))
                                .py(px(6.))
                                .text_size(px(TEXT_XS))
                                .text_color(p.muted)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.raised).text_color(p.text))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.copy_menu_open = !this.copy_menu_open;
                                    cx.notify();
                                }))
                                .child(if copied_all {
                                    named_icon(IconName::Check, 14.)
                                        .text_color(badges::success_text(dark))
                                } else {
                                    named_icon(IconName::Copy, 14.)
                                })
                                .child("Copy")
                                .child(named_icon(IconName::ChevronDown, 12.))
                                .child({
                                    let slot = self.copy_button_bounds.clone();
                                    canvas(
                                        move |bounds, _, _| slot.set(Some(bounds)),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0()
                                }),
                        )
                        .children(menu),
                )
            })
    }

    fn render_selection_bar(&self, p: Palette) -> Option<Div> {
        let count = self.selected_indices().len();
        if count == 0 {
            return None;
        }
        let mode = if self.visual_anchor.is_some() {
            "VISUAL"
        } else {
            "SELECT"
        };
        let kbd = |key: &'static str| {
            div()
                .rounded_sm()
                .bg(blue().opacity(0.15))
                .px(px(4.))
                .py(px(1.))
                .font_family(CODE_FONT_FAMILY)
                .text_size(px(10.))
                .child(key)
        };
        Some(
            div()
                .debug_selector(|| "selection-bar".into())
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(blue().opacity(0.5))
                .bg(blue().opacity(0.1))
                .px_3()
                .py(px(6.))
                .text_size(px(TEXT_XS))
                .text_color(blue())
                .child(div().font_weight(FontWeight::MEDIUM).child(mode))
                .child(div().opacity(0.7).child(format!(
                    "{count} row{} selected",
                    if count == 1 { "" } else { "s" }
                )))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .opacity(0.5)
                        .text_color(p.text)
                        .child(kbd("c"))
                        .child("copy")
                        .child(div().mx_1().child("\u{00b7}"))
                        .child(kbd("Esc"))
                        .child("cancel"),
                ),
        )
    }

    fn actions_width(&self) -> f32 {
        (if self.source.is_reviews() { 30. } else { 0. })
            + (if self.source.can_merge() { 30. } else { 0. })
            + 40.
    }

    fn cell(&self, column: Column) -> Div {
        let base = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(6.))
            .px_3()
            .overflow_hidden();
        match column.width(self.actions_width()) {
            Some(width) => base.w(px(width)).flex_shrink_0(),
            None => base.flex_1().min_w(px(160.)),
        }
    }

    fn render_header(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let merged = self.source.merged_timestamp();
        div()
            .flex_shrink_0()
            .h(px(30.))
            .flex()
            .border_b_1()
            .border_color(p.border)
            .bg(p.raised.opacity(0.5))
            .text_size(px(TEXT_XS))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.muted)
            .children(columns(self.source).into_iter().map(|column| {
                let cell = self.cell(column);
                if !column.sortable() {
                    return cell.child(column.header(merged)).into_any_element();
                }
                let name = column.debug_name();
                cell.child(
                    div()
                        .id(SharedString::from(format!("sort-{name}")))
                        .debug_selector(move || format!("sort-{name}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.toggle_sort(column, cx)
                        }))
                        .child(column.header(merged))
                        .child(app_icon(AppIcon::ArrowUpDown, 12.)),
                )
                .into_any_element()
            }))
    }

    fn render_cell(
        &self,
        column: Column,
        index: usize,
        row: &Row,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pr = &row.pr;
        let dark = badges::is_dark(cx);
        let reviewing = self.state.read(cx).review_run(&pr.node_id).is_some();
        let merged = self.source.merged_timestamp();
        let mut cell = self.cell(column);
        if row.priority && column == Column::Number {
            cell = cell.child(named_icon(IconName::Star, 12.).text_color(yellow()));
        }
        let cell = match column {
            Column::Number => cell
                .gap_1()
                .font_family(CODE_FONT_FAMILY)
                .text_size(px(TEXT_XS))
                .text_color(p.muted)
                .child(format!("#{}", pr.number))
                .when_some(row.stacked_on.clone(), |el, base| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("stacked-{index}")))
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(format!("Stacked on {base}"))
                                    .build(window, cx)
                            })
                            .child(app_icon(AppIcon::Layers, 12.).text_color(purple())),
                    )
                })
                .when(reviewing, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("ai-reviewing-{index}")))
                            .debug_selector(move || format!("ai-reviewing-{index}"))
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("AI review running")
                                    .build(window, cx)
                            })
                            .child(
                                Icon::default()
                                    .path(IconName::LoaderCircle.path())
                                    .size_3()
                                    .text_color(purple()),
                            ),
                    )
                })
                .when_some(
                    self.ai_reviewed
                        .get(&pr.node_id)
                        .cloned()
                        .filter(|_| !reviewing),
                    |el, at| {
                        let tip = format!(
                            "AI review available ({})",
                            review_deck_core::services::format::time_ago(*at, chrono::Utc::now())
                        );
                        el.child(
                            div()
                                .id(SharedString::from(format!("ai-reviewed-{index}")))
                                .debug_selector(move || format!("ai-reviewed-{index}"))
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tip.clone())
                                        .build(window, cx)
                                })
                                .child(app_icon(AppIcon::Sparkles, 12.).text_color(purple())),
                        )
                    },
                )
                .when(row.my_review, |el| {
                    el.child(
                        div()
                            .id(SharedString::from(format!("reviewed-{index}")))
                            .tooltip(|window, cx| {
                                gpui_component::tooltip::Tooltip::new("Reviewed by me")
                                    .build(window, cx)
                            })
                            .child(
                                app_icon(AppIcon::CircleCheck, 12.)
                                    .text_color(badges::success_text(dark)),
                            ),
                    )
                }),
            Column::Title => cell.child(
                with_tooltip(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .child(pr.title.clone()),
                    format!("title-{index}"),
                    pr.title.clone(),
                )
                .min_w_0(),
            ),
            Column::Author => cell
                .when(!pr.author_avatar.is_empty(), |el| {
                    el.child(
                        img(SharedString::from(pr.author_avatar.clone()))
                            .size(px(16.))
                            .flex_shrink_0()
                            .rounded_full(),
                    )
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(TEXT_XS))
                        .text_color(p.muted)
                        .child(pr.author.clone()),
                ),
            Column::State => cell.child(badges::state_badge(
                &pr.state,
                pr.is_draft,
                pr.is_in_merge_queue,
                cx,
            )),
            Column::Size => cell
                .child(with_tooltip(
                    badges::size_badge(pr.additions, pr.deletions, &self.thresholds(cx), cx),
                    format!("size-{index}"),
                    format!("+{} / -{}", pr.additions, pr.deletions),
                ))
                .child(with_tooltip(
                    div()
                        .text_size(px(10.))
                        .text_color(p.muted)
                        .child(estimate_review_time(pr)),
                    format!("estimate-{index}"),
                    "Estimated review time".into(),
                )),
            Column::Diff => cell
                .gap_0()
                .font_family(CODE_FONT_FAMILY)
                .text_size(px(TEXT_XS))
                .child(
                    div()
                        .text_color(badges::success_text(dark))
                        .child(format!("+{}", pr.additions)),
                )
                .child(" / ")
                .child(
                    div()
                        .text_color(badges::danger_text(dark))
                        .child(format!("-{}", pr.deletions)),
                ),
            Column::Review => cell.child(badges::review_status_badge(&pr.review_decision, p, cx)),
            Column::Checks => {
                let status = ChecksStatus::of(&pr.checks_status, pr.state == "MERGED");
                cell.child(
                    div()
                        .id(SharedString::from(format!("checks-{index}")))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(status.title()).build(window, cx)
                        })
                        .child(badges::checks_icon(status, p, cx)),
                )
            }
            Column::Time => {
                let at = timestamp(pr, merged);
                let color = match at {
                    Some(at) if !merged => staleness_color(at, p, dark),
                    _ => p.muted,
                };
                let label = at.map(|at| time_ago(at, Utc::now())).unwrap_or_default();
                let el = div().text_size(px(TEXT_XS)).text_color(color).child(label);
                match at {
                    Some(at) => {
                        cell.child(with_tooltip(el, format!("time-{index}"), local_time(at)))
                    }
                    None => cell.child(el),
                }
            }
            Column::Reason if row.reasons.is_empty() => cell,
            Column::Reason => {
                let mut reasons = div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted);
                for (i, reason) in row.reasons.iter().enumerate() {
                    if i > 0 {
                        reasons = reasons.child(", ");
                    }
                    reasons = reasons.child(
                        div()
                            .flex_shrink_0()
                            .rounded_sm()
                            .bg(p.raised)
                            .px_1()
                            .py(px(2.))
                            .text_size(px(10.))
                            .font_family(CODE_FONT_FAMILY)
                            .child(reason.clone()),
                    );
                }
                cell.child(with_tooltip(
                    reasons.flex().items_center(),
                    format!("reason-{index}"),
                    row.reasons.join(", "),
                ))
            }
            Column::Actions => self.render_actions(index, row, p, dark, cell, cx),
        };
        cell.into_any_element()
    }

    fn render_actions(
        &self,
        index: usize,
        row: &Row,
        p: Palette,
        dark: bool,
        cell: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let pr = &row.pr;
        let can_merge = self.source.can_merge() && can_merge(pr);
        let merging = self.merging.as_deref() == Some(pr.node_id.as_str());
        let copied = self.copied.as_ref().is_some_and(|(k, _)| *k == pr.node_id);
        let tooltip = |text: &'static str| {
            move |window: &mut Window, cx: &mut App| {
                gpui_component::tooltip::Tooltip::new(text).build(window, cx)
            }
        };
        let node_id = pr.node_id.clone();
        let copy_pr = pr.clone();
        cell.gap(px(2.))
            .when(can_merge, |el| {
                let node_id = node_id.clone();
                el.child(
                    icon_button(format!("merge-{index}"), p)
                        .tooltip(tooltip("Squash and merge"))
                        .hover(move |s| s.text_color(purple()))
                        .when(self.merging.is_some(), |b| b.opacity(0.5))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.merge(node_id.clone(), cx);
                        }))
                        .child(if merging {
                            self.merge_activity.clone().into_any_element()
                        } else {
                            app_icon(AppIcon::GitMerge, 14.).into_any_element()
                        }),
                )
            })
            .when(self.source.is_reviews(), |el| {
                let node_id = node_id.clone();
                el.child(
                    icon_button(format!("hide-{index}"), p)
                        .tooltip(tooltip("Hide this PR"))
                        .hover(move |s| s.text_color(p.deleted))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.hide(node_id.clone(), cx);
                        }))
                        .child(app_icon(AppIcon::X, 14.)),
                )
            })
            .child(
                icon_button(format!("copy-{index}"), p)
                    .tooltip(tooltip("Copy PR link"))
                    .hover(move |s| s.text_color(p.text))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.copy_row(&copy_pr, cx);
                    }))
                    .child(if copied {
                        named_icon(IconName::Check, 14.).text_color(badges::success_text(dark))
                    } else {
                        named_icon(IconName::Copy, 14.)
                    }),
            )
    }

    fn render_item(&self, item_index: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match &self.computed.items[item_index] {
            Item::Separator(label) => {
                let glyph = if self.source.group_by_repo() {
                    AppIcon::FolderGit2
                } else {
                    AppIcon::Users
                };
                div()
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px_3()
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .bg(p.raised.opacity(0.4))
                    .text_size(px(TEXT_XS))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.muted)
                    .child(app_icon(glyph, 14.))
                    .child(label.clone())
                    .into_any_element()
            }
            Item::Row(index) => {
                let index = *index;
                let row = &self.computed.rows[index];
                let selected = self.selected == Some(index);
                let in_range = match (self.visual_anchor, self.selected) {
                    (Some(a), Some(c)) => (a.min(c)..=a.max(c)).contains(&index),
                    _ => false,
                };
                let highlighted = in_range || self.picked.contains(&index);
                let (ring, bg) = if highlighted {
                    (Some(blue()), Some(blue().opacity(0.15)))
                } else if selected {
                    (Some(p.accent), Some(p.selected))
                } else if row.flagged {
                    (Some(p.deleted.opacity(0.6)), Some(p.deleted.opacity(0.05)))
                } else {
                    (None, None)
                };
                let node_id = row.pr.node_id.clone();
                div()
                    .id(SharedString::from(format!("row-{index}")))
                    .debug_selector(move || format!("row-{index}"))
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.raised.opacity(0.3)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_detail(node_id.clone(), cx)
                    }))
                    .child(
                        // The `ring-1` highlight, inside the row's own border.
                        div()
                            .size_full()
                            .flex()
                            .border_1()
                            .border_color(ring.unwrap_or(gpui::transparent_black()))
                            .when_some(bg, |el, bg| el.bg(bg))
                            .children(
                                columns(self.source)
                                    .into_iter()
                                    .map(|column| self.render_cell(column, index, row, p, cx)),
                            ),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_footer(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let page = self.computed.page;
        let loading = self.computed.loading;
        let first = page.current_page <= 1;
        let last = !page.has_next;
        let pageable = self.source != TableSource::Flagged;
        let nav = |id: &'static str, icon: Icon, disabled: bool, direction: PageDirection| {
            icon_button(id, p)
                .when(disabled, |b| b.opacity(0.3).cursor_default())
                .when(!disabled, |b| {
                    b.hover(move |s| s.bg(p.raised).text_color(p.text))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if !disabled {
                        this.change_page(direction, cx);
                    }
                }))
                .child(icon)
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .text_color(p.muted)
                            .child("Rows"),
                    )
                    .children(PAGE_SIZE_OPTIONS.iter().map(|size| {
                        let size = *size;
                        let active = page.page_size == size;
                        div()
                            .id(SharedString::from(format!("page-size-{size}")))
                            .debug_selector(move || format!("page-size-{size}"))
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .map(|el| {
                                if active {
                                    el.bg(p.accent).text_color(p.panel)
                                } else {
                                    el.text_color(p.muted)
                                        .hover(move |s| s.bg(p.raised).text_color(p.text))
                                }
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let state = this.state.read(cx);
                                if let Some(key) =
                                    this.source.list_key(&state.prs).filter(|_| pageable)
                                {
                                    this.state.update(cx, |state, cx| {
                                        state.set_list_page_size(key, size, cx)
                                    });
                                }
                            }))
                            .child(size.to_string())
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(|| "page-indicator".into())
                            .mr_2()
                            .text_size(px(TEXT_XS))
                            .text_color(p.muted)
                            .child(if page.total_count > 0 {
                                format!(
                                    "Page {} of {} \u{00b7} {} total",
                                    page.current_page, page.total_pages, page.total_count
                                )
                            } else {
                                format!("Page {} of {}", page.current_page, page.total_pages)
                            }),
                    )
                    .child(nav(
                        "page-first",
                        app_icon(AppIcon::ChevronsLeft, 16.),
                        first || loading,
                        PageDirection::First,
                    ))
                    .child(nav(
                        "page-prev",
                        named_icon(IconName::ChevronLeft, 16.),
                        first || loading,
                        PageDirection::Prev,
                    ))
                    .child(nav(
                        "page-next",
                        named_icon(IconName::ChevronRight, 16.),
                        last || loading,
                        PageDirection::Next,
                    )),
            )
    }
}

impl Render for PrTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let empty_message = self.source.empty_message(&self.state.read(cx).prs);
        let loading = self.computed.loading;
        let body: AnyElement = if loading && self.computed.filtered.is_empty() {
            message_row("Loading...", p).into_any_element()
        } else if self.computed.items.is_empty() {
            message_row(empty_message, p).into_any_element()
        } else {
            uniform_list(
                "pr-rows",
                self.computed.items.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .map(|i| this.render_item(i, p, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .track_scroll(self.scroll.clone())
            .into_any_element()
        };
        // Handlers are attached only where the web table registered the callback
        // (`onRefresh`, `onHide`, `onToggleApproved`), so the command palette, which offers
        // what the focused screen handles, lists exactly those.
        let (can_refresh, can_hide, can_toggle_approved) = {
            let state = self.state.read(cx);
            let reviews = self.source.is_reviews();
            (
                !self.source.refresh_keys(&state.prs).is_empty(),
                reviews,
                reviews && !state.viewer_login().is_empty(),
            )
        };
        div()
            .debug_selector(|| "pr-table".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| {
                if !this.computed.rows.is_empty() {
                    this.set_selected(Some(0), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                let len = this.computed.rows.len();
                if len > 0 {
                    this.set_selected(Some(len - 1), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| {
                if let Some(row) = this.selected.and_then(|i| this.computed.rows.get(i)) {
                    let node_id = row.pr.node_id.clone();
                    this.open_detail(node_id, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenInBrowser, _, cx| this.open_in_browser(cx)))
            .on_action(
                cx.listener(|this, _: &NextPage, _, cx| this.change_page(PageDirection::Next, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PrevPage, _, cx| this.change_page(PageDirection::Prev, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.update(cx, |input, cx| input.focus(window, cx));
            }))
            .when(can_refresh, |el| {
                el.on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            })
            .on_action(cx.listener(|this, _: &ToggleVisual, _, cx| {
                // `toggleVisualMode`: anchor at the cursor, or the first row.
                if this.visual_anchor.take().is_none() {
                    let anchor = this
                        .selected
                        .or((!this.computed.rows.is_empty()).then_some(0));
                    if let Some(anchor) = anchor {
                        this.visual_anchor = Some(anchor);
                        this.selected = Some(anchor);
                    }
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &TogglePick, _, cx| {
                if let Some(i) = this.selected.filter(|i| *i < this.computed.rows.len())
                    && !this.picked.remove(&i)
                {
                    this.picked.insert(i);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| this.copy_selection(cx)))
            .on_action(
                cx.listener(|this, _: &MarkSelectedReady, _, cx| this.mark_selected_ready(cx)),
            )
            .on_action(cx.listener(|this, _: &MergeSelected, _, cx| this.merge_selected(cx)))
            .when(can_hide, |el| {
                el.on_action(cx.listener(|this, _: &HideSelected, _, cx| {
                    if let Some(row) = this.selected.and_then(|i| this.computed.rows.get(i)) {
                        let node_id = row.pr.node_id.clone();
                        this.hide(node_id, cx);
                    }
                }))
            })
            .on_action(cx.listener(|this, _: &ToggleDrafts, _, cx| this.toggle_drafts(cx)))
            .on_action(cx.listener(|this, _: &ToggleStacked, _, cx| this.toggle_stacked(cx)))
            .when(can_toggle_approved, |el| {
                el.on_action(
                    cx.listener(|this, _: &ToggleApproved, _, cx| this.toggle_approved(cx)),
                )
            })
            .on_action(cx.listener(|this, _: &Escape, window, cx| this.escape(window, cx)))
            .on_action(cx.listener(|this, _: &SubmitSearch, window, cx| {
                this.focus.focus(window);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ScrollDown, _, cx| this.scroll_by(SCROLL_STEP, cx)))
            .on_action(cx.listener(|this, _: &ScrollUp, _, cx| this.scroll_by(-SCROLL_STEP, cx)))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.render_toolbar(p, cx))
            .children(self.render_selection_bar(p))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(self.render_header(p, cx))
                    .child(body),
            )
            .when(!loading && !self.computed.filtered.is_empty(), |el| {
                el.child(self.render_footer(p, cx))
            })
    }
}

fn message_row(text: &'static str, p: Palette) -> Div {
    div()
        .debug_selector(|| "table-message".into())
        .px_3()
        .py_8()
        .flex()
        .justify_center()
        .text_size(px(TEXT_SM))
        .text_color(p.muted)
        .child(text)
}

/// Map of the shown rows by node ID, for tests and lookups.
pub fn rows_by_id(rows: &[Row]) -> HashMap<&str, &Row> {
    rows.iter().map(|r| (r.pr.node_id.as_str(), r)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_follow_the_page_props() {
        assert_eq!(
            columns(TableSource::MyOpen),
            [
                Column::Number,
                Column::Title,
                Column::State,
                Column::Size,
                Column::Diff,
                Column::Review,
                Column::Checks,
                Column::Time,
                Column::Actions
            ]
        );
        assert!(columns(TableSource::Reviews).contains(&Column::Author));
        assert!(columns(TableSource::Flagged).contains(&Column::Reason));
        assert!(!columns(TableSource::Reviews).contains(&Column::Reason));
        assert_eq!(Column::Time.header(true), "Merged");
        assert_eq!(Column::Diff.sort_key(), None);
    }
}
