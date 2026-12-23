//! The debug console, as `frontend/src/components/layout/DebugPanel.tsx`: a full-window
//! overlay toggled with backtick that lists [`crate::debug_log`] entries with level
//! filters, a text filter, copy, clear and auto-scroll. Escape closes it.

use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    FontWeight, Hsla, IntoElement, KeyBinding, ListAlignment, ListState, Subscription, Task,
    Window, actions, div, list, prelude::*, px, rgb, rgba,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, IconNamed, Sizable};

use crate::assets::AppIcon;
use crate::debug_log::{DebugEntry, LogLevel, format_timestamp};
use crate::state::AppState;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::views::TEXT_XS;

pub const KEY_CONTEXT: &str = "DebugPanel";
const COPIED_FOR: Duration = Duration::from_secs(2);
/// Rows laid out beyond the viewport.
const OVERDRAW: f32 = 200.;

actions!(debug_panel, [ToggleDebugPanel, CloseDebugPanel]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        // A global vim key in the web app, inert while typing.
        KeyBinding::new("`", ToggleDebugPanel, Some("Root && !Input")),
        KeyBinding::new("escape", CloseDebugPanel, Some(KEY_CONTEXT)),
    ]);
}

fn warn_color() -> Hsla {
    rgb(0xeab308).into()
}

fn error_color() -> Hsla {
    rgb(0xf87171).into()
}

pub struct DebugPanel {
    state: Entity<AppState>,
    focus: FocusHandle,
    search: Entity<InputState>,
    /// `None` shows every level.
    filter: Option<LogLevel>,
    copied: bool,
    copied_reset: Option<Task<()>>,
    auto_scroll: bool,
    /// Clear empties the view until the next entry arrives, which shows the buffer again
    /// (the web panel cleared its copy, then re-read the buffer on the next entry).
    cleared_at: Option<u64>,
    /// Ids (see [`entry_id`]) of the entries passing the filters, oldest first. Kept in
    /// step with the log as entries arrive, so rendering clones nothing but visible rows.
    visible: Vec<u64>,
    /// The filters `visible` was built for, and the last entry id it has seen.
    built_for: Option<(Option<LogLevel>, String, Option<u64>)>,
    seen: u64,
    /// The virtualised rows; bottom-aligned, so it follows new entries while scrolled to
    /// the end.
    list: ListState,
    _subscriptions: Vec<Subscription>,
}

/// An entry's position in the log since it was created: entry `i` of the buffer has id
/// `seq - len + i`.
fn entry_id(seq: u64, len: usize, index: usize) -> u64 {
    seq - len as u64 + index as u64
}

impl DebugPanel {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter logs..."));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.refresh(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh(cx);
                }
            }),
        ];
        let list = ListState::new(0, ListAlignment::Bottom, px(OVERDRAW));
        // As the web panel: scrolling up stops following, reaching the end resumes it.
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |event, _, cx| {
            let follow = !event.is_scrolled;
            let _ = this.update(cx, |this, cx| {
                if this.auto_scroll != follow {
                    this.auto_scroll = follow;
                    cx.notify();
                }
            });
        });
        let mut panel = Self {
            state,
            focus: cx.focus_handle(),
            search,
            filter: None,
            copied: false,
            copied_reset: None,
            auto_scroll: true,
            cleared_at: None,
            visible: Vec::new(),
            built_for: None,
            seen: 0,
            list,
            _subscriptions: subscriptions,
        };
        panel.refresh(cx);
        panel
    }

    fn passes(&self, entry: &DebugEntry, search: &str) -> bool {
        self.filter.is_none_or(|level| entry.level == level)
            && (search.is_empty()
                || entry.tag.to_lowercase().contains(search)
                || entry.detail.to_lowercase().contains(search))
    }

    /// Brings `visible` and the list up to date with the log and the filters.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let search = self.search.read(cx).value().to_lowercase();
        let key = (self.filter, search.clone(), self.cleared_at);
        let state = self.state.read(cx);
        let log = &state.debug_log;
        let (seq, entries) = (log.seq(), log.entries());
        if seq == self.seen && self.built_for.as_ref() == Some(&key) {
            return;
        }
        let first = entry_id(seq, entries.len(), 0);
        let cleared = self.cleared_at == Some(seq);
        let rebuild = self.built_for.as_ref() != Some(&key);
        let (dropped, added) = if rebuild || cleared {
            self.visible = if cleared {
                Vec::new()
            } else {
                (0..entries.len())
                    .filter(|&i| self.passes(&entries[i], &search))
                    .map(|i| first + i as u64)
                    .collect()
            };
            (None, 0)
        } else {
            // Entries only leave from the front and arrive at the back.
            let dropped = self.visible.partition_point(|&id| id < first);
            self.visible.drain(..dropped);
            let new_from = self.seen.max(first);
            let before = self.visible.len();
            for id in new_from..seq {
                let entry = &entries[(id - first) as usize];
                if self.passes(entry, &search) {
                    self.visible.push(id);
                }
            }
            (Some(dropped), self.visible.len() - before)
        };
        self.seen = seq;
        self.built_for = Some(key);

        match dropped {
            // Following the end: a reset leaves a bottom-aligned list at the end.
            _ if self.auto_scroll => self.list.reset(self.visible.len()),
            None => self.list.reset(self.visible.len()),
            Some(dropped) => {
                // Keep the reader's place: pin the position if it is still the end, then
                // splice so the rows on screen stay put.
                let old = self.list.item_count();
                if old > 0 {
                    let top = self.list.logical_scroll_top();
                    if top.item_ix >= old {
                        self.list.scroll_to_reveal_item(old - 1);
                    }
                }
                self.list.splice(old..old, added);
                self.list.splice(0..dropped, 0);
            }
        }
        cx.notify();
    }

    fn render_entry(&self, ix: usize, cx: &App) -> AnyElement {
        let log = &self.state.read(cx).debug_log;
        let entries = log.entries();
        let first = entry_id(log.seq(), entries.len(), 0);
        let entry = self
            .visible
            .get(ix)
            .and_then(|&id| id.checked_sub(first))
            .and_then(|i| entries.get(i as usize));
        match entry {
            Some(entry) => Self::render_row(entry, Palette::current(cx)).into_any_element(),
            None => div().into_any_element(),
        }
    }

    pub fn search(&self) -> &Entity<InputState> {
        &self.search
    }

    pub fn set_filter(&mut self, filter: Option<LogLevel>, cx: &mut Context<Self>) {
        self.filter = filter;
        self.refresh(cx);
    }

    /// The entries the panel holds (after Clear, none until the next one arrives).
    fn entries<'a>(&self, state: &'a AppState) -> impl Iterator<Item = &'a DebugEntry> {
        let cleared = self.cleared_at == Some(state.debug_log.seq());
        state.debug_log.entries().iter().filter(move |_| !cleared)
    }

    /// Entries passing the level and text filters, as listed.
    pub fn visible(&self, cx: &App) -> Vec<DebugEntry> {
        let log = &self.state.read(cx).debug_log;
        let first = entry_id(log.seq(), log.entries().len(), 0);
        self.visible
            .iter()
            .filter_map(|&id| log.entries().get((id - first) as usize).cloned())
            .collect()
    }

    /// Whether the list is following new entries.
    pub fn auto_scroll(&self) -> bool {
        self.auto_scroll
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.cleared_at = Some(self.state.read(cx).debug_log.seq());
        self.refresh(cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.state.read(cx).debug_log.format();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = true;
        self.copied_reset = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.set_debug_panel_open(false, cx));
    }

    fn toolbar_button(id: &'static str, p: Palette, active: bool) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_1()
            .rounded_sm()
            .px_2()
            .py(px(2.))
            .text_size(px(11.))
            .cursor_pointer()
            .map(|el| {
                if active {
                    el.bg(p.raised).text_color(p.text)
                } else {
                    el.text_color(p.muted)
                        .hover(move |s| s.bg(p.raised).text_color(p.text))
                }
            })
    }

    fn render_row(entry: &DebugEntry, p: Palette) -> impl IntoElement {
        let (badge_bg, badge_fg, detail_fg, row_bg) = match entry.level {
            LogLevel::Debug => (p.raised, p.muted, p.text, None),
            LogLevel::Warn => (
                warn_color().opacity(0.15),
                warn_color(),
                warn_color(),
                Some(warn_color().opacity(0.05)),
            ),
            LogLevel::Error => (
                rgba(0xef444426).into(),
                error_color(),
                error_color(),
                Some(Hsla::from(rgb(0xef4444)).opacity(0.08)),
            ),
        };
        div()
            .flex()
            .items_start()
            .border_b_1()
            .border_color(p.border.opacity(0.3))
            .hover(move |s| s.bg(p.raised.opacity(0.5)))
            .when_some(row_bg, |el, bg| el.bg(bg))
            .py(px(2.))
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .text_color(p.muted.opacity(0.6))
                    .whitespace_nowrap()
                    .child(format_timestamp(entry.at)),
            )
            .child(
                div().flex_shrink_0().px_2().child(
                    div()
                        .rounded_sm()
                        .px_1()
                        .bg(badge_bg)
                        .text_color(badge_fg)
                        .text_size(px(10.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(entry.level.badge()),
                ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.accent)
                    .child(entry.tag.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .text_color(detail_fg)
                    .child(entry.detail.clone()),
            )
    }
}

impl Focusable for DebugPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DebugPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let state = self.state.read(cx);
        let mut total = 0;
        let mut counts = LogLevel::ALL.map(|level| (level, 0usize));
        for entry in self.entries(state) {
            total += 1;
            if let Some((_, n)) = counts.iter_mut().find(|(l, _)| *l == entry.level) {
                *n += 1;
            }
        }

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(p.border)
            .px_4()
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Debug Console"),
                    )
                    .child(
                        div()
                            .debug_selector(|| "debug-count".into())
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(format!("{total} entries")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Self::toolbar_button("debug-copy", p, false)
                            .text_size(px(TEXT_XS))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy(cx)))
                            .map(|el| {
                                if self.copied {
                                    el.child(
                                        Icon::new(IconName::CircleCheck)
                                            .xsmall()
                                            .text_color(p.added),
                                    )
                                    .child("Copied")
                                } else {
                                    el.child(Icon::new(IconName::Copy).xsmall()).child("Copy")
                                }
                            }),
                    )
                    .child(
                        Self::toolbar_button("debug-clear", p, false)
                            .debug_selector(|| "debug-clear".into())
                            .text_size(px(TEXT_XS))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.clear(cx)))
                            .child(Icon::default().path(AppIcon::Trash2.path()).xsmall())
                            .child("Clear"),
                    )
                    .child(
                        Self::toolbar_button("debug-close", p, false)
                            .p_1()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx)))
                            .child(Icon::new(IconName::Close).small()),
                    ),
            );

        let filters = [None]
            .into_iter()
            .chain(LogLevel::ALL.map(Some))
            .map(|level| {
                let id: &'static str = match level {
                    None => "debug-filter-all",
                    Some(LogLevel::Debug) => "debug-filter-debug",
                    Some(LogLevel::Warn) => "debug-filter-warn",
                    Some(LogLevel::Error) => "debug-filter-error",
                };
                let count = level
                    .and_then(|l| counts.iter().find(|(c, _)| *c == l))
                    .map(|(_, n)| *n)
                    .unwrap_or_default();
                let count_color = match level {
                    Some(LogLevel::Error) => error_color(),
                    Some(LogLevel::Warn) => warn_color(),
                    _ => p.muted,
                };
                Self::toolbar_button(id, p, self.filter == level)
                    .font_weight(FontWeight::MEDIUM)
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.set_filter(level, cx)),
                    )
                    .child(level.map_or("All", LogLevel::label))
                    .when(level.is_some() && count > 0, |el| {
                        el.child(
                            div()
                                .ml_1()
                                .text_color(count_color)
                                .child(count.to_string()),
                        )
                    })
            })
            .collect::<Vec<_>>();

        let auto_scroll = self.auto_scroll;
        let toolbar = div()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(p.border)
            .px_4()
            .py(px(6.))
            .child(div().flex().items_center().gap_1().children(filters))
            .child(
                div()
                    .flex_1()
                    .text_size(px(TEXT_XS))
                    .child(Input::new(&self.search).xsmall()),
            )
            .child(
                Self::toolbar_button("debug-autoscroll", p, auto_scroll)
                    .debug_selector(|| "debug-autoscroll".into())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.auto_scroll = !this.auto_scroll;
                        if this.auto_scroll {
                            // Back to the end, following again.
                            this.list.reset(this.visible.len());
                        }
                        cx.notify();
                    }))
                    .child(if auto_scroll {
                        "Auto-scroll on"
                    } else {
                        "Auto-scroll off"
                    }),
            );

        let rows: AnyElement = if self.visible.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .child(if total == 0 {
                    "No log entries yet"
                } else {
                    "No entries match the current filter"
                })
                .into_any_element()
        } else {
            list(
                self.list.clone(),
                cx.processor(|this, ix, _, cx| this.render_entry(ix, cx)),
            )
            .size_full()
            .into_any_element()
        };

        div()
            .id("debug-panel")
            .debug_selector(|| "debug-panel".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &CloseDebugPanel, _, cx| this.close(cx)))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.background.opacity(0.95))
            .text_color(p.text)
            .occlude()
            .child(header)
            .child(toolbar)
            .child(
                div()
                    .id("debug-entries")
                    .flex_1()
                    .min_h_0()
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(TEXT_XS))
                    .child(rows),
            )
    }
}
