//! The detail header: title and number, repo, author and times, state and size badges, the
//! branches, line counts, refresh state and the GitHub and workspace actions.

use chrono::Utc;
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, SharedString, Stateful, div, img,
    prelude::*, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, IconNamed};
use review_deck_core::github::models::PullRequest;
use review_deck_core::services::format::time_ago;

use super::view::PrDetail;
use crate::activity::BusyGlyph;
use crate::assets::AppIcon;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::badges::{self, ChecksStatus};
use crate::views::{TEXT_SM, TEXT_XS};

pub(super) fn icon(path: SharedString, size: f32) -> Icon {
    Icon::default().path(path).size(px(size))
}

/// A `kbd` hint.
pub(super) fn kbd(key: &'static str, color: Hsla, p: Palette) -> Div {
    div()
        .rounded_sm()
        .px(px(4.))
        .bg(p.raised)
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(10.))
        .text_color(color.opacity(0.7))
        .child(key)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionControl {
    Enabled,
    Disabled,
    Busy,
}

impl ActionControl {
    pub(super) fn new(disabled: bool, busy: bool) -> Self {
        if busy {
            Self::Busy
        } else if disabled {
            Self::Disabled
        } else {
            Self::Enabled
        }
    }
}

pub(super) fn action_glyph(glyph: SharedString, size: f32, busy: bool, color: Hsla) -> Div {
    div()
        .size(px(size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .map(|el| {
            if busy {
                el.child(BusyGlyph(color))
            } else {
                el.child(icon(glyph, size))
            }
        })
}

pub(super) fn action_contents(
    glyph: SharedString,
    size: f32,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    color: Hsla,
    p: Palette,
    busy: bool,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .when(busy, |el| el.opacity(0.6))
        .child(action_glyph(glyph, size, busy, color))
        .child(label.into())
        .when_some(shortcut, |el, key| el.child(kbd(key, color, p)))
}

/// A small outlined header button.
fn header_button(
    id: &'static str,
    glyph: SharedString,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    state: ActionControl,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .flex()
        .flex_shrink_0()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .px(px(10.))
        .py(px(5.))
        .text_size(px(TEXT_XS))
        .text_color(p.muted)
        .when(state == ActionControl::Disabled, |el| el.opacity(0.4))
        .when(state == ActionControl::Enabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(p.raised).text_color(p.text))
        })
        .child(action_contents(
            glyph,
            14.,
            label,
            shortcut,
            p.muted,
            p,
            state == ActionControl::Busy,
        ))
}

fn avatar(url: &str, login: &str, size: f32, p: Palette) -> AnyElement {
    if url.is_empty() {
        div()
            .size(px(size))
            .flex_shrink_0()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.selected)
            .text_size(px(size * 0.5))
            .font_weight(FontWeight::MEDIUM)
            .child(
                login
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default(),
            )
            .into_any_element()
    } else {
        img(SharedString::from(url.to_owned()))
            .size(px(size))
            .flex_shrink_0()
            .rounded_full()
            .into_any_element()
    }
}

pub(super) fn user_avatar(url: &str, login: &str, size: f32, p: Palette) -> AnyElement {
    avatar(url, login, size, p)
}

fn branch_chip(
    id: &'static str,
    name: String,
    p: Palette,
    cx: &mut Context<PrDetail>,
) -> Stateful<Div> {
    let copied = name.clone();
    div()
        .id(id)
        .debug_selector(move || id.to_string())
        .min_w_0()
        .truncate()
        .rounded_sm()
        .bg(p.raised)
        .px(px(6.))
        .py(px(2.))
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(TEXT_XS))
        .cursor_pointer()
        .hover(move |s| s.bg(p.selected))
        .tooltip(|window, cx| Tooltip::new("Copy branch name").build(window, cx))
        .on_click(
            cx.listener(move |this, _: &ClickEvent, _, cx| this.copy_text(copied.clone(), cx)),
        )
        .child(name)
}

/// "opened 3d ago · updated 1h ago · merged 2h ago by octocat".
pub fn timestamps_line(pr: &PullRequest) -> String {
    let now = Utc::now();
    let mut line = format!(
        "opened {} · updated {}",
        time_ago(*pr.created_at, now),
        time_ago(*pr.updated_at, now)
    );
    if let Some(merged) = pr.merged_at {
        line.push_str(&format!(" · merged {}", time_ago(*merged, now)));
        if !pr.merged_by.is_empty() {
            line.push_str(&format!(" by {}", pr.merged_by));
        }
    }
    line
}

impl PrDetail {
    pub(super) fn render_header(&self, pr: &PullRequest, cx: &mut Context<Self>) -> Div {
        let p = Palette::current(cx);
        let dark = badges::is_dark(cx);
        let merged = pr.state == "MERGED";

        let refresh = div()
            .id("detail-refresh")
            .debug_selector(|| "detail-refresh".into())
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_md()
            .px(px(8.))
            .py(px(4.))
            .text_size(px(TEXT_XS))
            .text_color(p.muted)
            .tooltip(|window, cx| Tooltip::new("Refresh PR data from GitHub").build(window, cx))
            .map(|el| {
                if self.refreshing {
                    el.opacity(0.6)
                } else {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(p.raised).text_color(p.text))
                }
            })
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)))
            .child(if self.refreshing {
                self.refresh_activity.clone().into_any_element()
            } else {
                icon(AppIcon::RefreshCw.path(), 13.).into_any_element()
            })
            .child(match self.last_refreshed {
                Some(at) => format!("Updated {}", time_ago(at, Utc::now())),
                None => "Refresh".to_owned(),
            })
            .child(kbd("R", p.muted, p));

        let title = div()
            .flex()
            .items_start()
            .gap_3()
            .child(
                div()
                    .debug_selector(|| "detail-title".into())
                    .flex_1()
                    .min_w_0()
                    .text_size(px(18.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::BOLD)
                    .child(div().child(pr.title.clone()))
                    .child(
                        div()
                            .ml_2()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(p.muted)
                            .child(format!("#{}", pr.number)),
                    )
                    .flex()
                    .flex_wrap()
                    .items_end(),
            )
            .child(refresh);

        let byline = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .text_size(px(TEXT_XS))
            .text_color(p.muted)
            .child(
                div()
                    .text_color(p.text)
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("{}/{}", pr.repo_owner, pr.repo_name)),
            )
            .child("·")
            .child(avatar(&pr.author_avatar, &pr.author, 18., p))
            .child(div().text_color(p.text).child(pr.author.clone()))
            .child(div().min_w_0().truncate().child(timestamps_line(pr)));

        let checks = ChecksStatus::of(&pr.checks_status, merged);
        let badges_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(badges::state_badge(
                &pr.state,
                pr.is_draft,
                pr.is_in_merge_queue,
                cx,
            ))
            .child(badges::review_status_badge(&pr.review_decision, p, cx))
            .child(
                div()
                    .id("detail-checks-status")
                    .tooltip(move |window, cx| Tooltip::new(checks.title()).build(window, cx))
                    .child(badges::checks_icon(checks, p, cx)),
            )
            .when(pr.mergeable == "CONFLICTING", |el| {
                el.child(
                    div()
                        .debug_selector(|| "detail-conflicts".into())
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded_full()
                        .px_2()
                        .py(px(2.))
                        .text_size(px(TEXT_XS))
                        .font_weight(FontWeight::MEDIUM)
                        .bg(badges::danger_text(dark).opacity(0.15))
                        .text_color(badges::danger_text(dark))
                        .child(icon(IconName::TriangleAlert.path(), 12.))
                        .child("Conflicts"),
                )
            })
            .child(badges::size_badge(
                pr.additions,
                pr.deletions,
                &self.settings.thresholds,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .text_size(px(TEXT_XS))
                    .font_family(CODE_FONT_FAMILY)
                    .child(
                        div()
                            .text_color(badges::success_text(dark))
                            .child(format!("+{}", pr.additions)),
                    )
                    .child(
                        div()
                            .text_color(badges::danger_text(dark))
                            .child(format!("−{}", pr.deletions)),
                    ),
            )
            .child(
                div()
                    .text_size(px(TEXT_XS))
                    .text_color(p.muted)
                    .child(format!(
                        "{} files · {} commits",
                        pr.changed_files, pr.commit_count
                    )),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .text_color(p.muted)
                    .child(icon(AppIcon::GitBranch.path(), 14.))
                    .child(branch_chip("detail-head-ref", pr.head_ref.clone(), p, cx))
                    .child(div().text_size(px(TEXT_SM)).child("→"))
                    .child(branch_chip("detail-base-ref", pr.base_ref.clone(), p, cx)),
            );

        let on_head = self.current_branch.as_deref() == Some(pr.head_ref.as_str());
        let gh = self.tools.is_some_and(|t| t.gh);
        let stack_available = pr.state == "OPEN";
        let stack_open = stack_available && self.stack.read(cx).is_open();
        let actions = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                header_button(
                    "detail-open-github",
                    IconName::ExternalLink.path(),
                    "Open in GitHub",
                    Some("o"),
                    ActionControl::Enabled,
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_in_github(cx))),
            )
            .child(
                header_button(
                    "detail-copy",
                    IconName::Copy.path(),
                    "Copy",
                    Some("c"),
                    ActionControl::Enabled,
                    p,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.copy_pr(cx))),
            )
            .children(self.render_resume_review(p, cx))
            .when(stack_available, |el| {
                el.child(
                    header_button(
                        "detail-review-stack",
                        AppIcon::GitBranch.path(),
                        "Review stack",
                        None,
                        ActionControl::Enabled,
                        p,
                    )
                    .when(stack_open, |el| el.bg(p.raised).text_color(p.text))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.stack.update(cx, |stack, cx| stack.toggle(cx));
                    })),
                )
            })
            // Workspace actions need the repo tracked with a local path.
            .when(self.local_path.is_some(), |el| {
                let label = if on_head {
                    format!("On {}", pr.head_ref)
                } else {
                    "Checkout".to_owned()
                };
                let tip: SharedString = if !gh {
                    "gh CLI not installed".into()
                } else if self.checking_out {
                    "Checking out...".into()
                } else if on_head {
                    format!("Already on {}", pr.head_ref).into()
                } else {
                    format!("Checkout {}", pr.head_ref).into()
                };
                let disabled = self.checking_out || !gh;
                el.child(
                    header_button(
                        "detail-checkout",
                        AppIcon::Download.path(),
                        label,
                        None,
                        ActionControl::new(!gh, self.checking_out),
                        p,
                    )
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .when(!disabled, |el| {
                        el.on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.checkout(cx)))
                    }),
                )
                .child(
                    header_button(
                        "detail-terminal",
                        AppIcon::Terminal.path(),
                        "Open Terminal",
                        None,
                        ActionControl::Enabled,
                        p,
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new("Open terminal at repo root").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_terminal(cx))),
                )
            })
            .when_some(self.refresh_error.clone(), |el, error| {
                el.child(
                    div()
                        .debug_selector(|| "detail-refresh-error".into())
                        .min_w_0()
                        .truncate()
                        .text_size(px(TEXT_XS))
                        .text_color(p.deleted)
                        .child(error),
                )
            });

        div()
            .debug_selector(|| "detail-header".into())
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .pt_3()
            .pb_3()
            .border_b_1()
            .border_color(p.border_subtle)
            .child(title)
            .child(byline)
            .child(badges_row)
            .child(actions)
            .when(stack_open, |el| el.child(self.stack.clone()))
    }
}
