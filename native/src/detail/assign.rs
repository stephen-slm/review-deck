//! The reviewer and label pickers (`ReviewerAssign.tsx`, `LabelAssign.tsx`).
//!
//! Each picker is a search box over a cached list. The reviewer picker reads the first
//! tracked org's cached members, syncing them once when the cache is empty, and requests a
//! review from the chosen user. The label picker reads the repo's cached labels, fetching them
//! when none are cached, and toggles a label on the PR.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FontWeight, KeyBinding, SharedString,
    Subscription, Window, actions, div, img, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, IconNamed};
use review_deck_core::github::models::{Label, User};
use review_deck_core::services::Core;

use crate::theme::Palette;
use crate::ui::badges;
use crate::views::{TEXT_XS, card_bg};

const KEY_CONTEXT: &str = "DetailPicker";
/// `visibleMembers = filteredMembers.slice(0, 20)`.
const MAX_MEMBERS: usize = 20;
pub const PICKER_WIDTH: f32 = 264.;

actions!(
    detail_picker,
    [NextOption, PreviousOption, ChooseOption, ClosePicker]
);

pub fn bind_keys(cx: &mut App) {
    let input = Some("DetailPicker > Input");
    cx.bind_keys([
        KeyBinding::new("down", NextOption, input),
        KeyBinding::new("up", PreviousOption, input),
        KeyBinding::new("ctrl-n", NextOption, input),
        KeyBinding::new("ctrl-p", PreviousOption, input),
        KeyBinding::new("enter", ChooseOption, input),
        KeyBinding::new("escape", ClosePicker, input),
        KeyBinding::new("escape", ClosePicker, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerEvent {
    /// A review was requested from this login.
    ReviewerRequested(String),
    /// `label` was added (`applied`) or removed.
    LabelToggled {
        label: Label,
        applied: bool,
    },
    Close,
}

/// Runs `work` off the main thread and applies its result to the picker.
fn spawn<P: 'static, T: Send + 'static>(
    cx: &mut Context<P>,
    work: impl FnOnce() -> T + Send + 'static,
    apply: impl FnOnce(&mut P, T, &mut Context<P>) + 'static,
) {
    let task = cx.background_spawn(async move { work() });
    cx.spawn(async move |this, cx| {
        let value = task.await;
        this.update(cx, |this, cx| {
            apply(this, value, cx);
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn search_input(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

/// The search row shared by both pickers.
fn search_row(input: &Entity<InputState>, p: Palette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(p.border)
        .px_2()
        .py(px(4.))
        .child(
            Icon::new(IconName::Search)
                .size(px(14.))
                .text_color(p.muted),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(input).appearance(false).cleanable(true)),
        )
}

fn panel(p: Palette) -> gpui::Div {
    div()
        .w(px(PICKER_WIDTH))
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(p.panel)
        .shadow_md()
        .text_size(px(13.))
}

fn notice(text: impl Into<SharedString>, p: Palette) -> gpui::Div {
    div()
        .py_4()
        .flex()
        .justify_center()
        .text_size(px(TEXT_XS))
        .text_color(p.muted)
        .child(text.into())
}

fn error_row(error: Option<&String>, p: Palette) -> Option<gpui::Div> {
    error.map(|error| {
        div()
            .debug_selector(|| "picker-error".into())
            .border_t_1()
            .border_color(p.border)
            .px_2()
            .py(px(6.))
            .text_size(px(TEXT_XS))
            .text_color(p.deleted)
            .child(error.clone())
    })
}

// ---- Reviewers ------------------------------------------------------------------------------

pub struct ReviewerPicker {
    input: Entity<InputState>,
    core: Option<Arc<Core>>,
    pr_node_id: String,
    org: Option<String>,
    current: Vec<String>,
    members: Vec<User>,
    loading: bool,
    assigning: bool,
    error: Option<String>,
    cursor: usize,
    /// `syncTriggered`: the empty-cache sync runs once per picker.
    synced: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for ReviewerPicker {}

impl ReviewerPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = search_input("Search users...", window, cx);
        let subscriptions = vec![cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = None;
                this.cursor = 0;
                cx.notify();
            }
        })];
        Self {
            input,
            core: None,
            pr_node_id: String::new(),
            org: None,
            current: Vec::new(),
            members: Vec::new(),
            loading: false,
            assigning: false,
            error: None,
            cursor: 0,
            synced: false,
            _subscriptions: subscriptions,
        }
    }

    /// Opens on `pr_node_id`: clears the search, focuses it and loads the org's members.
    pub fn open(
        &mut self,
        core: Arc<Core>,
        pr_node_id: String,
        org: Option<String>,
        current: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pr_node_id = pr_node_id;
        self.current = current;
        self.error = None;
        self.cursor = 0;
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.org = org.clone();
        self.core = Some(core.clone());
        let Some(org) = org else {
            self.members.clear();
            cx.notify();
            return;
        };
        self.loading = true;
        let sync = !self.synced;
        self.synced = true;
        spawn(
            cx,
            move || {
                let prs = core.pull_requests();
                let members = prs.get_org_members(&org).unwrap_or_default();
                if members.is_empty() && sync && prs.sync_org_members(&org).is_ok() {
                    return prs.get_org_members(&org).unwrap_or_default();
                }
                members
            },
            |this, members, _| {
                this.loading = false;
                this.members = members;
            },
        );
        cx.notify();
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Members matching the search by login or name, without current reviewers, at most 20.
    pub fn visible(&self, cx: &App) -> Vec<User> {
        let query = self.input.read(cx).value().to_lowercase();
        self.members
            .iter()
            .filter(|user| !self.current.contains(&user.login))
            .filter(|user| {
                query.is_empty()
                    || user.login.to_lowercase().contains(&query)
                    || user.name.to_lowercase().contains(&query)
            })
            .take(MAX_MEMBERS)
            .cloned()
            .collect()
    }

    pub fn is_assigning(&self) -> bool {
        self.assigning
    }

    fn assign(&mut self, user: User, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.assigning {
            return;
        }
        self.assigning = true;
        self.error = None;
        let pr = self.pr_node_id.clone();
        let id = user.node_id.clone();
        spawn(
            cx,
            move || {
                core.pull_requests()
                    .request_reviews(&pr, &[id], &[])
                    .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.assigning = false;
                match result {
                    Ok(()) => cx.emit(PickerEvent::ReviewerRequested(user.login)),
                    Err(error) => this.error = Some(error),
                }
            },
        );
        cx.notify();
    }

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.visible(cx).len();
        if count > 0 {
            self.cursor = (self.cursor as isize + delta).clamp(0, count as isize - 1) as usize;
            cx.notify();
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if let Some(user) = self.visible(cx).get(self.cursor).cloned() {
            self.assign(user, cx);
        }
    }
}

impl Render for ReviewerPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let visible = self.visible(cx);
        let cursor = self.cursor.min(visible.len().saturating_sub(1));
        let assigning = self.assigning;
        let body = if self.loading {
            notice("Loading members...", p).into_any_element()
        } else if visible.is_empty() {
            notice(
                if self.org.is_none() {
                    "Track an organization in Settings to assign reviewers"
                } else if self.members.is_empty() {
                    "No cached members. Syncing..."
                } else {
                    "No matching users"
                },
                p,
            )
            .into_any_element()
        } else {
            div()
                .children(visible.into_iter().enumerate().map(|(index, user)| {
                    let login = user.login.clone();
                    div()
                        .id(SharedString::from(format!("reviewer-option-{login}")))
                        .debug_selector(move || format!("reviewer-option-{login}"))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_sm()
                        .px_2()
                        .py(px(6.))
                        .when(index == cursor, |el| el.bg(p.selected))
                        .when(assigning, |el| el.opacity(0.5))
                        .when(!assigning, |el| {
                            el.cursor_pointer().hover(move |s| s.bg(p.raised))
                        })
                        .when(!user.avatar_url.is_empty(), |el| {
                            el.child(
                                img(SharedString::from(user.avatar_url.clone()))
                                    .size(px(20.))
                                    .rounded_full(),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().child(user.login.clone()))
                                .when(!user.name.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .truncate()
                                            .text_size(px(TEXT_XS))
                                            .text_color(p.muted)
                                            .child(user.name.clone()),
                                    )
                                }),
                        )
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.assign(user.clone(), cx)
                        }))
                }))
                .into_any_element()
        };
        panel(p)
            .debug_selector(|| "reviewer-picker".into())
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &NextOption, _, cx| this.move_cursor(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousOption, _, cx| this.move_cursor(-1, cx)))
            .on_action(cx.listener(|this, _: &ChooseOption, _, cx| this.choose(cx)))
            .on_action(cx.listener(|_, _: &ClosePicker, _, cx| cx.emit(PickerEvent::Close)))
            .child(search_row(&self.input, p))
            .child(
                div()
                    .id("reviewer-options")
                    .max_h(px(192.))
                    .overflow_y_scroll()
                    .p_1()
                    .child(body),
            )
            .children(error_row(self.error.as_ref(), p))
    }
}

// ---- Labels ---------------------------------------------------------------------------------

pub struct LabelPicker {
    input: Entity<InputState>,
    core: Option<Arc<Core>>,
    pr_node_id: String,
    repo: (String, String),
    labels: Vec<Label>,
    applied: HashSet<String>,
    loading: bool,
    toggling: Option<String>,
    error: Option<String>,
    cursor: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for LabelPicker {}

impl LabelPicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = search_input("Search labels...", window, cx);
        let subscriptions = vec![cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.error = None;
                this.cursor = 0;
                cx.notify();
            }
        })];
        Self {
            input,
            core: None,
            pr_node_id: String::new(),
            repo: Default::default(),
            labels: Vec::new(),
            applied: HashSet::new(),
            loading: false,
            toggling: None,
            error: None,
            cursor: 0,
            _subscriptions: subscriptions,
        }
    }

    /// Opens on a PR: clears the search, focuses it and loads the repo's labels (cached, or
    /// fetched when the cache is empty, as `syncLabels`).
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &mut self,
        core: Arc<Core>,
        pr_node_id: String,
        owner: String,
        repo: String,
        applied: &[Label],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_repo = self.repo == (owner.clone(), repo.clone()) && !self.labels.is_empty();
        self.pr_node_id = pr_node_id;
        self.applied = applied.iter().map(|l| l.id.clone()).collect();
        self.error = None;
        self.cursor = 0;
        self.core = Some(core.clone());
        self.repo = (owner.clone(), repo.clone());
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        if !same_repo {
            self.labels.clear();
            self.loading = true;
            spawn(
                cx,
                move || {
                    let cached = core
                        .settings()
                        .get_cached_repo_labels(&owner, &repo)
                        .unwrap_or_default();
                    if !cached.is_empty() {
                        return Ok(cached);
                    }
                    core.pull_requests()
                        .get_repo_labels(&owner, &repo)
                        .map_err(|e| e.to_string())
                },
                |this, result, _| {
                    this.loading = false;
                    match result {
                        Ok(labels) => this.labels = labels,
                        Err(error) => this.error = Some(error),
                    }
                },
            );
        }
        cx.notify();
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    /// Labels whose name contains the search, case-insensitively.
    pub fn visible(&self, cx: &App) -> Vec<Label> {
        let query = self.input.read(cx).value().to_lowercase();
        self.labels
            .iter()
            .filter(|label| query.is_empty() || label.name.to_lowercase().contains(&query))
            .cloned()
            .collect()
    }

    pub fn is_applied(&self, id: &str) -> bool {
        self.applied.contains(id)
    }

    pub fn toggle(&mut self, label: Label, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.toggling.is_some() {
            return;
        }
        let applied = !self.applied.contains(&label.id);
        self.toggling = Some(label.id.clone());
        self.error = None;
        let pr = self.pr_node_id.clone();
        let ids = [label.id.clone()];
        spawn(
            cx,
            move || {
                let prs = core.pull_requests();
                if applied {
                    prs.add_labels(&pr, &ids)
                } else {
                    prs.remove_labels(&pr, &ids)
                }
                .map_err(|e| e.to_string())
            },
            move |this, result, cx| {
                this.toggling = None;
                match result {
                    Ok(()) => {
                        if applied {
                            this.applied.insert(label.id.clone());
                        } else {
                            this.applied.remove(&label.id);
                        }
                        cx.emit(PickerEvent::LabelToggled { label, applied });
                    }
                    Err(error) => this.error = Some(error),
                }
            },
        );
        cx.notify();
    }

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.visible(cx).len();
        if count > 0 {
            self.cursor = (self.cursor as isize + delta).clamp(0, count as isize - 1) as usize;
            cx.notify();
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if let Some(label) = self.visible(cx).get(self.cursor).cloned() {
            self.toggle(label, cx);
        }
    }
}

impl Render for LabelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let visible = self.visible(cx);
        let cursor = self.cursor.min(visible.len().saturating_sub(1));
        let body = if self.loading || (self.labels.is_empty() && self.error.is_none()) {
            notice("Loading labels...", p).into_any_element()
        } else if visible.is_empty() {
            notice("No matching labels", p).into_any_element()
        } else {
            div()
                .children(visible.into_iter().enumerate().map(|(index, label)| {
                    let applied = self.applied.contains(&label.id);
                    let toggling = self.toggling.as_deref() == Some(label.id.as_str());
                    let name = label.name.clone();
                    div()
                        .id(SharedString::from(format!("label-option-{name}")))
                        .debug_selector(move || format!("label-option-{name}"))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded_sm()
                        .px_2()
                        .py(px(6.))
                        .when(index == cursor, |el| el.bg(p.selected))
                        .when(toggling, |el| el.opacity(0.5))
                        .when(!toggling, |el| {
                            el.cursor_pointer().hover(move |s| s.bg(p.raised))
                        })
                        .child(
                            div()
                                .size(px(16.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(toggling, |el| {
                                    el.child(
                                        Icon::new(IconName::LoaderCircle)
                                            .size(px(12.))
                                            .text_color(p.muted),
                                    )
                                })
                                .when(applied && !toggling, |el| {
                                    el.child(
                                        Icon::default()
                                            .path(IconName::Check.path())
                                            .size(px(14.))
                                            .text_color(p.accent),
                                    )
                                }),
                        )
                        .child(badges::label_badge(&label))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.toggle(label.clone(), cx)
                        }))
                }))
                .into_any_element()
        };
        panel(p)
            .debug_selector(|| "label-picker".into())
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &NextOption, _, cx| this.move_cursor(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousOption, _, cx| this.move_cursor(-1, cx)))
            .on_action(cx.listener(|this, _: &ChooseOption, _, cx| this.choose(cx)))
            .on_action(cx.listener(|_, _: &ClosePicker, _, cx| cx.emit(PickerEvent::Close)))
            .child(search_row(&self.input, p))
            .child(
                div()
                    .id("label-options")
                    .max_h(px(192.))
                    .overflow_y_scroll()
                    .p_1()
                    .child(body),
            )
            .children(error_row(self.error.as_ref(), p))
    }
}

/// A rail section title row (`SidebarSection`'s `h4`) with an optional trailing control.
pub fn section_title(title: &'static str, p: Palette) -> gpui::Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.muted)
        .child(title.to_uppercase())
}

/// `rounded-lg border bg-card p-2.5`.
pub fn section_card(p: Palette) -> gpui::Div {
    div()
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(card_bg(p))
        .p(px(10.))
        .flex()
        .flex_col()
        .gap_2()
}
