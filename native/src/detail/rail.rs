//! The right rail: actions, reviewers, checks, labels, flags, assignees, commits and
//! timestamps (`ReviewersSidebar.tsx`, `ChecksTab.tsx`, the `Detail*Button` components and
//! PRDetailPage's sidebar sections).

use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{IconName, IconNamed};
use review_deck_core::github::models::{CheckRun, PrCommit, PullRequest};
use review_deck_core::services::format::time_ago;

use super::assign::{section_card, section_title};
use super::header::{icon, kbd, user_avatar};
use super::view::{
    Overlay, PrDetail, Section, latest_reviews, merge_blocker, pending_requests, viewer_approved,
};
use crate::assets::AppIcon;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::badges;
use crate::views::{TEXT_SM, TEXT_XS};

pub const RAIL_WIDTH: f32 = 300.;

/// Where a check run sits in `ChecksTab`'s ordering and which icon it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Failed,
    Pending,
    Passed,
    /// `ACTION_REQUIRED` and unknown conclusions.
    Other,
}

const IN_PROGRESS: [&str; 4] = ["IN_PROGRESS", "QUEUED", "PENDING", "WAITING"];

impl CheckState {
    pub fn of(run: &CheckRun) -> Self {
        if IN_PROGRESS.contains(&run.status.as_str()) || run.conclusion.is_empty() {
            return Self::Pending;
        }
        match run.conclusion.as_str() {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => Self::Passed,
            "FAILURE" | "TIMED_OUT" | "CANCELLED" | "STARTUP_FAILURE" => Self::Failed,
            _ => Self::Other,
        }
    }
}

/// Failures first, then pending, then passed (then anything else), keeping GitHub's order
/// within each group.
pub fn sorted_checks(runs: &[CheckRun]) -> Vec<&CheckRun> {
    let mut sorted: Vec<&CheckRun> = runs.iter().collect();
    sorted.sort_by_key(|run| match CheckState::of(run) {
        CheckState::Failed => 0,
        CheckState::Pending => 1,
        CheckState::Passed => 2,
        CheckState::Other => 3,
    });
    sorted
}

/// The status text: the conclusion (or status) lowercased with its first `_` as a space,
/// each word capitalised (`capitalize`).
pub fn check_label(run: &CheckRun) -> String {
    let raw = if run.conclusion.is_empty() {
        &run.status
    } else {
        &run.conclusion
    };
    raw.to_lowercase()
        .replacen('_', " ", 1)
        .split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Tailwind tones for the action buttons: (border, light text, dark text).
#[derive(Clone, Copy)]
enum Tone {
    Green,
    Red,
    Blue,
}

impl Tone {
    fn border(self) -> Hsla {
        c(match self {
            Self::Green => 0x16a34a,
            Self::Red => 0xdc2626,
            Self::Blue => 0x2563eb,
        })
    }

    fn colors(self, dark: bool) -> (Hsla, Hsla) {
        (self.border(), self.text(dark))
    }

    fn text(self, dark: bool) -> Hsla {
        c(match (self, dark) {
            (Self::Green, false) => 0x15803d,
            (Self::Green, true) => 0x86efac,
            (Self::Red, false) => 0xb91c1c,
            (Self::Red, true) => 0xfca5a5,
            (Self::Blue, false) => 0x1d4ed8,
            (Self::Blue, true) => 0x93c5fd,
        })
    }
}

/// A full-width outlined action button.
fn action_button(
    id: &'static str,
    glyph: SharedString,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    (border, text): (Hsla, Hsla),
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded_md()
        .border_1()
        .border_color(border)
        .px_3()
        .py(px(7.))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text)
        .map(|el| {
            if disabled {
                el.opacity(0.4)
            } else {
                el.cursor_pointer()
                    .hover(move |s| s.bg(border.opacity(0.2)))
            }
        })
        .child(icon(glyph, 16.))
        .child(label.into())
        .when_some(shortcut, |el, key| el.child(kbd(key, text, p)))
}

/// A filled status block ("Approved", "In merge queue").
fn status_block(id: &'static str, label: &'static str, bg: Hsla, fg: Hsla) -> Div {
    div()
        .debug_selector(move || id.to_string())
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded_md()
        .px_3()
        .py(px(7.))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
        .child(icon(AppIcon::CircleCheckBig.path(), 16.))
        .child(label)
}

fn inline_error(id: &'static str, error: &Option<String>, p: Palette) -> Option<Div> {
    error.as_ref().map(|error| {
        div()
            .debug_selector(move || id.to_string())
            .text_size(px(TEXT_XS))
            .text_color(p.deleted)
            .child(error.clone())
    })
}

fn muted_line(text: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(TEXT_XS))
        .text_color(p.muted)
        .child(text.into())
}

/// A small icon button in a section title row.
fn title_button(
    id: &'static str,
    glyph: SharedString,
    key: &'static str,
    tip: &'static str,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .items_center()
        .gap_1()
        .rounded_sm()
        .p(px(2.))
        .text_color(p.muted)
        .cursor_pointer()
        .hover(move |s| s.text_color(p.text).bg(p.raised))
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
        .child(icon(glyph, 14.))
        .child(kbd(key, p.muted, p))
}

/// A rail section the page can scroll to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RailSection {
    Actions,
    Reviewers,
    Checks,
    Labels,
    Flags,
    Assignees,
    Commits,
    Timestamps,
}

impl PrDetail {
    fn rail_sections(&self, pr: &PullRequest) -> Vec<RailSection> {
        let open = pr.state == "OPEN";
        let reviews = self.reviews();
        let latest = latest_reviews(&reviews);
        let has_reviewers =
            !latest.is_empty() || !pending_requests(&pr.review_requests, &latest).is_empty();
        let mut sections = Vec::new();
        if open {
            sections.push(RailSection::Actions);
        }
        if has_reviewers || open {
            sections.push(RailSection::Reviewers);
        }
        sections.push(RailSection::Checks);
        sections.push(RailSection::Labels);
        if !self.flag_reasons().is_empty() {
            sections.push(RailSection::Flags);
        }
        if !pr.assignees.is_empty() {
            sections.push(RailSection::Assignees);
        }
        sections.push(RailSection::Commits);
        sections.push(RailSection::Timestamps);
        sections
    }

    /// The rail child holding `section`, for scrolling it into view.
    pub(super) fn rail_index(&self, section: Section) -> Option<usize> {
        let pr = self.pr.as_ref()?;
        let target = match section {
            Section::Checks => RailSection::Checks,
            Section::Commits => RailSection::Commits,
            _ => return None,
        };
        self.rail_sections(pr).iter().position(|s| *s == target)
    }

    pub(super) fn render_rail(&self, pr: &PullRequest, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = Palette::current(cx);
        let sections = self.rail_sections(pr);
        let children: Vec<AnyElement> = sections
            .iter()
            .map(|section| {
                let card = match section {
                    RailSection::Actions => self.render_actions_card(pr, p, cx),
                    RailSection::Reviewers => self.render_reviewers(pr, p, cx),
                    RailSection::Checks => self.render_checks(pr, p, cx),
                    RailSection::Labels => self.render_labels(pr, p, cx),
                    RailSection::Flags => self.render_flags(p),
                    RailSection::Assignees => self.render_assignees(pr, p),
                    RailSection::Commits => self.render_commits(pr, p, cx),
                    RailSection::Timestamps => render_timestamps(pr, p),
                };
                let focused = matches!(
                    (section, self.section),
                    (RailSection::Checks, Section::Checks)
                        | (RailSection::Commits, Section::Commits)
                );
                card.when(focused, |el| el.border_color(p.accent))
                    .into_any_element()
            })
            .collect();
        div()
            .id("detail-rail")
            .debug_selector(|| "detail-rail".into())
            .w(px(RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(p.border_subtle)
            .overflow_y_scroll()
            .track_scroll(&self.rail_scroll)
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .children(children)
    }

    fn render_actions_card(&self, pr: &PullRequest, p: Palette, cx: &mut Context<Self>) -> Div {
        let dark = badges::is_dark(cx);
        let own = self.is_own_pr(cx);
        let viewer = self.viewer_login(cx).to_owned();
        let a = &self.actions;

        let approve = if a.approved || viewer_approved(&pr.reviews, &viewer) {
            status_block(
                "detail-approved",
                "Approved",
                if dark {
                    c(0x14532d).opacity(0.4)
                } else {
                    c(0xdcfce7)
                },
                Tone::Green.text(dark),
            )
            .into_any_element()
        } else {
            let disabled = a.approving || own;
            let tip = if own {
                "You cannot approve your own pull request"
            } else {
                "Approve this pull request"
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    action_button(
                        "detail-approve",
                        IconName::ThumbsUp.path(),
                        if a.approving {
                            "Approving..."
                        } else {
                            "Approve"
                        },
                        (!a.approving).then_some("A"),
                        Tone::Green.colors(dark),
                        disabled,
                        p,
                    )
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .when(!disabled, |el| {
                        el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.approve(cx)))
                    }),
                )
                .children(inline_error("detail-approve-error", &a.approve_error, p))
                .into_any_element()
        };

        let request_open = self.overlay == Some(Overlay::RequestChanges);
        let request = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                action_button(
                    "detail-request-changes",
                    IconName::CircleX.path(),
                    if a.requesting_changes {
                        "Submitting..."
                    } else {
                        "Request Changes"
                    },
                    (!request_open).then_some("d"),
                    Tone::Red.colors(dark),
                    own,
                    p,
                )
                .tooltip(move |window, cx| {
                    Tooltip::new(if own {
                        "You cannot request changes on your own pull request"
                    } else {
                        "Request changes on this pull request"
                    })
                    .build(window, cx)
                })
                .when(!own, |el| {
                    el.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.click_overlay_trigger(Overlay::RequestChanges, window, cx)
                    }))
                }),
            )
            .when(!request_open, |el| {
                el.children(inline_error("detail-request-error", &a.request_error, p))
            });

        let ready = pr.is_draft.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    action_button(
                        "detail-ready",
                        AppIcon::Circle.path(),
                        if a.marking_ready {
                            "Marking ready..."
                        } else {
                            "Ready for Review"
                        },
                        None,
                        Tone::Blue.colors(dark),
                        a.marking_ready,
                        p,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new("Mark this draft PR as ready for review").build(window, cx)
                    })
                    .when(!a.marking_ready, |el| {
                        el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.mark_ready(cx)))
                    }),
                )
                .children(inline_error("detail-ready-error", &a.ready_error, p))
        });

        let merge = if self.in_merge_queue() {
            status_block(
                "detail-merge-queued",
                "In merge queue",
                if dark {
                    c(0x1e3a8a).opacity(0.4)
                } else {
                    c(0xdbeafe)
                },
                Tone::Blue.text(dark),
            )
            .into_any_element()
        } else {
            let blocker = merge_blocker(pr);
            let disabled = blocker.is_some() || a.merging;
            let tip: &'static str = blocker.unwrap_or("Squash and merge");
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .id("detail-merge")
                        .debug_selector(|| "detail-merge".into())
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(6.))
                        .w_full()
                        .py(px(7.))
                        .rounded_md()
                        .bg(c(0x16a34a))
                        .text_color(c(0xffffff))
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                        .map(|el| {
                            if disabled {
                                el.opacity(0.4)
                            } else {
                                el.cursor_pointer().hover(|s| s.bg(c(0x15803d))).on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.merge(cx)),
                                )
                            }
                        })
                        .child(icon(AppIcon::GitMerge.path(), 16.))
                        .child(if a.merging {
                            "Merging..."
                        } else {
                            "Squash and merge"
                        })
                        .when(!a.merging, |el| el.child(kbd("m", c(0xffffff), p))),
                )
                .children(inline_error("detail-merge-error", &a.merge_error, p))
                .into_any_element()
        };

        let close = (pr.state == "OPEN").then(|| {
            let label = if a.closing {
                "Closing..."
            } else if a.close_armed {
                "Click again to close"
            } else {
                "Close pull request"
            };
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    action_button(
                        "detail-close",
                        IconName::CircleX.path(),
                        label,
                        None,
                        if a.close_armed {
                            Tone::Red.colors(dark)
                        } else {
                            (p.border, p.muted)
                        },
                        a.closing,
                        p,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new("Close without merging (click twice)").build(window, cx)
                    })
                    .when(!a.closing, |el| {
                        el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_pr(cx)))
                    }),
                )
                .children(inline_error("detail-close-error", &a.close_error, p))
        });

        section_card(p)
            .child(section_title("Actions", p))
            .child(approve)
            .child(request)
            .children(ready)
            .child(merge)
            .children(close)
    }

    fn render_reviewers(&self, pr: &PullRequest, p: Palette, cx: &mut Context<Self>) -> Div {
        let dark = badges::is_dark(cx);
        let reviews = self.reviews();
        let latest = latest_reviews(&reviews);
        let pending = pending_requests(&pr.review_requests, &latest);
        let open = pr.state == "OPEN";
        let rows = latest
            .iter()
            .map(|review| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(user_avatar(&review.author_avatar, &review.author, 20., p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_SM))
                            .child(review.author.clone()),
                    )
                    .child(badges::review_state_badge(&review.state, cx))
                    .into_any_element()
            })
            .chain(pending.iter().map(|request| {
                let team = request.reviewer_type == "team";
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        icon(
                            if team {
                                AppIcon::Users.path()
                            } else {
                                IconName::User.path()
                            },
                            20.,
                        )
                        .text_color(p.muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_SM))
                            .text_color(p.muted)
                            .child(request.reviewer.clone()),
                    )
                    .child(
                        div()
                            .rounded_full()
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(10.))
                            .font_weight(FontWeight::MEDIUM)
                            .bg(if dark {
                                c(0x78350f).opacity(0.6)
                            } else {
                                c(0xfef3c7)
                            })
                            .text_color(if dark { c(0xfde68a) } else { c(0x92400e) })
                            .child("Pending"),
                    )
                    .into_any_element()
            }))
            .collect::<Vec<_>>();
        section_card(p)
            .debug_selector(|| "detail-reviewers".into())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("Reviewers", p))
                    .when(open, |el| {
                        el.child(
                            title_button(
                                "detail-assign-reviewer",
                                AppIcon::UserPlus.path(),
                                "a",
                                "Assign reviewer",
                                p,
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.click_overlay_trigger(Overlay::Reviewers, window, cx)
                                },
                            )),
                        )
                    }),
            )
            .when(rows.is_empty(), |el| {
                el.child(muted_line("No reviewers yet", p))
            })
            .children(rows)
    }

    fn render_checks(&self, pr: &PullRequest, p: Palette, cx: &mut Context<Self>) -> Div {
        let dark = badges::is_dark(cx);
        let merged = pr.state == "MERGED";
        let card = section_card(p).debug_selector(|| "detail-checks".into());
        let runs = match (&self.checks.value, &self.checks.error) {
            (_, Some(error)) if self.checks.value.is_none() => {
                return card.child(section_title("Checks", p)).child(
                    div()
                        .text_size(px(TEXT_XS))
                        .text_color(p.deleted)
                        .child(format!("Failed to load checks: {error}")),
                );
            }
            (Some(runs), _) => runs,
            (None, _) => {
                return card
                    .child(section_title("Checks", p))
                    .child(muted_line("Loading checks...", p));
            }
        };
        if runs.is_empty() {
            return card
                .child(section_title("Checks", p))
                .child(muted_line("No check runs found for this pull request.", p));
        }
        let count = |state: CheckState| runs.iter().filter(|r| CheckState::of(r) == state).count();
        let (failed, pending, passed) = (
            count(CheckState::Failed),
            count(CheckState::Pending),
            count(CheckState::Passed),
        );
        let amber = c(if dark { 0xfcd34d } else { 0xf59e0b });
        let summary = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .text_size(px(TEXT_XS))
            .when(failed > 0, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(badges::danger_text(dark))
                        .child(icon(IconName::CircleX.path(), 14.))
                        .child(format!("{failed} failed")),
                )
            })
            .when(pending > 0, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(amber)
                        .child(icon(IconName::LoaderCircle.path(), 14.))
                        .child(format!("{pending} pending")),
                )
            })
            .when(passed > 0, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(badges::success_text(dark))
                        .child(icon(AppIcon::CircleCheckBig.path(), 14.))
                        .child(format!("{passed} passed")),
                )
            });
        let selected = self.selected_in(Section::Checks);
        let rows = sorted_checks(runs)
            .into_iter()
            .enumerate()
            .map(|(index, run)| {
                let state = CheckState::of(run);
                let (glyph, color) = match state {
                    CheckState::Pending if merged => (AppIcon::Circle.path(), p.muted),
                    CheckState::Pending => (IconName::LoaderCircle.path(), amber),
                    CheckState::Passed => {
                        (AppIcon::CircleCheckBig.path(), badges::success_text(dark))
                    }
                    CheckState::Failed => (IconName::CircleX.path(), badges::danger_text(dark)),
                    CheckState::Other if run.conclusion == "ACTION_REQUIRED" => {
                        (AppIcon::Circle.path(), amber)
                    }
                    CheckState::Other => (AppIcon::Circle.path(), p.muted),
                };
                let url = run.details_url.clone();
                div()
                    .id(("detail-check", index))
                    .debug_selector(move || format!("detail-check-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .px(px(6.))
                    .py(px(4.))
                    .when(selected == Some(index), |el| el.bg(p.raised))
                    .when(!url.is_empty(), |el| {
                        el.cursor_pointer()
                            .hover(move |s| s.bg(p.raised))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    })
                    .child(icon(glyph, 14.).text_color(color))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(TEXT_XS))
                            .child(run.name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(check_label(run)),
                    )
                    .when(!run.details_url.is_empty(), |el| {
                        el.child(icon(IconName::ExternalLink.path(), 12.).text_color(p.muted))
                    })
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        card.child(section_title("Checks", p))
            .child(summary)
            .child(div().flex().flex_col().children(rows))
    }

    fn render_labels(&self, pr: &PullRequest, p: Palette, cx: &mut Context<Self>) -> Div {
        section_card(p)
            .debug_selector(|| "detail-labels".into())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("Labels", p))
                    .child(
                        title_button(
                            "detail-assign-label",
                            AppIcon::Tag.path(),
                            "b",
                            "Add or remove labels",
                            p,
                        )
                        .on_click(cx.listener(
                            |this, _: &ClickEvent, window, cx| {
                                this.click_overlay_trigger(Overlay::Labels, window, cx)
                            },
                        )),
                    ),
            )
            .child(if pr.labels.is_empty() {
                muted_line("No labels", p)
            } else {
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(pr.labels.iter().map(badges::label_badge))
            })
    }

    fn render_flags(&self, p: Palette) -> Div {
        section_card(p)
            .debug_selector(|| "detail-flags".into())
            .child(section_title("Flagged", p))
            .children(self.flag_reasons().iter().map(|reason| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(icon(IconName::TriangleAlert.path(), 12.).text_color(c(0xef4444)))
                    .child(crate::views::code(reason, TEXT_XS, p))
            }))
    }

    fn render_assignees(&self, pr: &PullRequest, p: Palette) -> Div {
        section_card(p)
            .child(section_title("Assignees", p))
            .children(pr.assignees.iter().map(|user| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(user_avatar(&user.avatar_url, &user.login, 20., p))
                    .child(div().text_size(px(TEXT_SM)).child(if user.name.is_empty() {
                        user.login.clone()
                    } else {
                        user.name.clone()
                    }))
            }))
    }

    /// The `j`/`k` row of `section` while it is focused.
    fn selected_in(&self, section: Section) -> Option<usize> {
        (self.section == section)
            .then_some(self.selected_row)
            .flatten()
    }

    fn render_commits(&self, pr: &PullRequest, p: Palette, cx: &mut Context<Self>) -> Div {
        let dark = badges::is_dark(cx);
        let count = self
            .commits
            .value
            .as_ref()
            .map_or(pr.commit_count, |c| c.len() as i64);
        let card = section_card(p)
            .debug_selector(|| "detail-commits".into())
            .child(
                section_title("Commits", p)
                    .child(format!(" ({count})"))
                    .flex(),
            );
        match (&self.commits.value, &self.commits.error) {
            (None, Some(error)) => card.child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(p.deleted)
                    .child(error.clone()),
            ),
            (None, None) => card.child(muted_line("Loading commits...", p)),
            (Some(commits), _) if commits.is_empty() => {
                card.child(muted_line("No commits found.", p))
            }
            (Some(commits), _) => {
                card.children(commits.iter().enumerate().map(|(index, commit)| {
                    let selected = self.selected_in(Section::Commits) == Some(index);
                    commit_row(index, commit, &pr.url, selected, dark, p)
                }))
            }
        }
    }

    /// The popovers and the request-changes box, over the rail's top edge.
    pub(super) fn render_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let overlay = self.overlay?;
        let p = Palette::current(cx);
        let body = match overlay {
            Overlay::Reviewers => self.reviewer_picker.clone().into_any_element(),
            Overlay::Labels => self.label_picker.clone().into_any_element(),
            Overlay::RequestChanges => self.render_request_box(p, window, cx),
        };
        Some(
            gpui::deferred(
                div()
                    .absolute()
                    .top(px(12.))
                    .right(px(12.))
                    .occlude()
                    .on_mouse_down_out(
                        cx.listener(|this, _, window, cx| this.dismiss_overlay(window, cx)),
                    )
                    .child(body),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn render_request_box(&self, p: Palette, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let a = &self.actions;
        let empty = self.request_input.read(cx).value().trim().is_empty();
        let disabled = a.requesting_changes || empty;
        let modifier = if cfg!(target_os = "macos") {
            "\u{2318}"
        } else {
            "Ctrl"
        };
        div()
            .debug_selector(|| "request-changes-box".into())
            .key_context("RequestChangesBox")
            .w(px(RAIL_WIDTH - 24.))
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.panel)
            .shadow_md()
            .child(
                div()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(TEXT_XS))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.muted)
                            .child("Describe the changes needed"),
                    )
                    .child(Input::new(&self.request_input).h(px(96.)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child(
                                        div()
                                            .rounded_sm()
                                            .bg(p.raised)
                                            .px(px(4.))
                                            .font_family(CODE_FONT_FAMILY)
                                            .child(format!("{modifier}+Enter")),
                                    )
                                    .child("to submit"),
                            )
                            .child(
                                div()
                                    .id("request-changes-submit")
                                    .debug_selector(|| "request-changes-submit".into())
                                    .rounded_md()
                                    .px_3()
                                    .py(px(5.))
                                    .bg(c(0xdc2626))
                                    .text_color(c(0xffffff))
                                    .text_size(px(TEXT_XS))
                                    .font_weight(FontWeight::MEDIUM)
                                    .map(|el| {
                                        if disabled {
                                            el.opacity(0.4)
                                        } else {
                                            el.cursor_pointer()
                                                .hover(|s| s.bg(c(0xb91c1c)))
                                                .on_click(cx.listener(
                                                    |this, _: &ClickEvent, window, cx| {
                                                        this.submit_request_changes(window, cx)
                                                    },
                                                ))
                                        }
                                    })
                                    .child(if a.requesting_changes {
                                        "Submitting..."
                                    } else {
                                        "Submit Review"
                                    }),
                            ),
                    ),
            )
            .when_some(a.request_error.clone(), |el, error| {
                el.child(
                    div()
                        .debug_selector(|| "detail-request-error".into())
                        .border_t_1()
                        .border_color(p.border)
                        .px_3()
                        .py(px(6.))
                        .text_size(px(TEXT_XS))
                        .text_color(p.deleted)
                        .child(error),
                )
            })
            .into_any_element()
    }
}

fn commit_row(
    index: usize,
    commit: &PrCommit,
    pr_url: &str,
    selected: bool,
    dark: bool,
    p: Palette,
) -> AnyElement {
    let url = format!("{pr_url}/commits/{}", commit.oid);
    let author = if commit.author_login.is_empty() {
        commit.author_name.clone()
    } else {
        commit.author_login.clone()
    };
    let body = commit
        .message
        .strip_prefix(commit.message_headline.as_str())
        .unwrap_or_default()
        .trim()
        .to_owned();
    let sha: String = commit.oid.chars().take(7).collect();
    div()
        .id(("detail-commit", index))
        .debug_selector(move || format!("detail-commit-{index}"))
        .flex()
        .items_start()
        .gap_2()
        .rounded_md()
        .px(px(6.))
        .py(px(4.))
        .when(selected, |el| el.bg(p.raised))
        .cursor_pointer()
        .hover(move |s| s.bg(p.raised))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .child(
            div()
                .mt(px(2.))
                .child(user_avatar(&commit.author_avatar, &author, 18., p)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(2)
                        .child(commit.message_headline.clone()),
                )
                .when(!body.is_empty(), |el| {
                    el.child(
                        div()
                            .rounded_sm()
                            .bg(p.raised.opacity(0.5))
                            .px(px(4.))
                            .py(px(2.))
                            .font_family(CODE_FONT_FAMILY)
                            .text_size(px(10.))
                            .text_color(p.muted)
                            .line_clamp(3)
                            .child(body),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(div().min_w_0().truncate().child(author))
                        .child("·")
                        .child(
                            div()
                                .rounded_sm()
                                .bg(p.raised)
                                .px(px(3.))
                                .font_family(CODE_FONT_FAMILY)
                                .text_size(px(10.))
                                .child(sha),
                        )
                        .child("·")
                        .child(time_ago(*commit.committed_date, Utc::now()))
                        .child(div().flex_1())
                        .when(commit.additions > 0, |el| {
                            el.child(
                                div()
                                    .text_color(badges::success_text(dark))
                                    .child(format!("+{}", commit.additions)),
                            )
                        })
                        .when(commit.deletions > 0, |el| {
                            el.child(
                                div()
                                    .text_color(badges::danger_text(dark))
                                    .child(format!("-{}", commit.deletions)),
                            )
                        }),
                ),
        )
        .into_any_element()
}

fn render_timestamps(pr: &PullRequest, p: Palette) -> Div {
    let now = Utc::now();
    let row = |glyph: SharedString, label: &'static str, at: chrono::DateTime<Utc>| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(TEXT_XS))
            .text_color(p.muted)
            .child(icon(glyph, 13.))
            .child(format!("{label}:"))
            .child(div().flex_1())
            .child(div().text_color(p.text).child(time_ago(at, now)))
    };
    section_card(p)
        .child(section_title("Timestamps", p))
        .child(row(AppIcon::Clock.path(), "Created", *pr.created_at))
        .child(row(AppIcon::RefreshCw.path(), "Updated", *pr.updated_at))
        .when_some(pr.merged_at, |el, at| {
            el.child(row(AppIcon::Tag.path(), "Merged", *at))
        })
        .when(pr.merged_at.is_none(), |el| {
            el.when_some(pr.closed_at, |el, at| {
                el.child(row(AppIcon::Tag.path(), "Closed", *at))
            })
        })
}
