//! PR status chips: `StateBadge`, `ReviewStatusBadge`, `ReviewStateBadge`,
//! `ChecksStatusIcon`, `PRSizeBadge` and `LabelBadge` from `frontend/src/components/pr`.
//!
//! Colours are the Tailwind shades those components used, light and dark.

use gpui::{App, Div, FontWeight, Hsla, IntoElement, SharedString, div, prelude::*, px, rgb, rgba};
use gpui_component::{Icon, IconName, IconNamed};
use review_deck_core::github::models::Label;
use review_deck_core::services::PrSizeThresholds;

use crate::assets::AppIcon;
use crate::theme::{ActiveTheme, ColorTheme, Palette};
use crate::ui::pr_size::badge_colors;

/// Whether the painted theme is dark (Tailwind's `dark:` variants).
pub fn is_dark(cx: &App) -> bool {
    cx.try_global::<ActiveTheme>()
        .is_none_or(|t| t.0 != ColorTheme::Light)
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// `hex` at `alpha` (Tailwind's `/60`).
fn ca(hex: u32, alpha: f32) -> Hsla {
    c(hex).opacity(alpha)
}

/// Light `bg-*-100 text-*-800`, dark `bg-*-900/60 text-*-200` pairs.
struct Tone {
    light: (u32, u32),
    dark: (u32, f32, u32),
}

impl Tone {
    fn colors(&self, dark: bool) -> (Hsla, Hsla) {
        if dark {
            (ca(self.dark.0, self.dark.1), c(self.dark.2))
        } else {
            (c(self.light.0), c(self.light.1))
        }
    }
}

const GREEN: Tone = Tone {
    light: (0xdcfce7, 0x166534),
    dark: (0x14532d, 0.6, 0xbbf7d0),
};
const BLUE: Tone = Tone {
    light: (0xdbeafe, 0x1e40af),
    dark: (0x1e3a8a, 0.6, 0xbfdbfe),
};
const SLATE: Tone = Tone {
    light: (0xe2e8f0, 0x1e293b),
    dark: (0x1e293b, 0.7, 0xe2e8f0),
};
const MERGED: Tone = Tone {
    light: (0xe0e7ff, 0x3730a3),
    dark: (0x581c87, 0.6, 0xe9d5ff),
};
const RED: Tone = Tone {
    light: (0xfee2e2, 0x991b1b),
    dark: (0x7f1d1d, 0.6, 0xfecaca),
};
const AMBER: Tone = Tone {
    light: (0xfef3c7, 0x92400e),
    dark: (0x78350f, 0.6, 0xfde68a),
};

/// Tailwind `green-600`/`dark:green-300` and friends, for icon-and-text statuses.
pub fn success_text(dark: bool) -> Hsla {
    c(if dark { 0x86efac } else { 0x16a34a })
}
pub fn danger_text(dark: bool) -> Hsla {
    c(if dark { 0xfca5a5 } else { 0xdc2626 })
}
fn warning_text(dark: bool) -> Hsla {
    c(if dark { 0xfcd34d } else { 0xd97706 })
}

fn pill(tone: &Tone, dark: bool) -> Div {
    let (bg, fg) = tone.colors(dark);
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_1()
        .rounded_full()
        .px_2()
        .py(px(2.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
}

fn icon(path: SharedString, size: f32) -> Icon {
    Icon::default().path(path).size(px(size))
}

/// `StateBadge`: Queued, Draft, Merged, Closed or Open.
pub fn state_badge(state: &str, is_draft: bool, in_merge_queue: bool, cx: &App) -> Div {
    let dark = is_dark(cx);
    let (tone, glyph, label): (&Tone, SharedString, &str) = if in_merge_queue {
        (&BLUE, AppIcon::ListOrdered.path(), "Queued")
    } else if is_draft {
        (&SLATE, AppIcon::FilePen.path(), "Draft")
    } else {
        match state {
            "MERGED" => (&MERGED, AppIcon::GitMerge.path(), "Merged"),
            "CLOSED" => (&RED, AppIcon::CircleDot.path(), "Closed"),
            _ => (&GREEN, AppIcon::GitPullRequest.path(), "Open"),
        }
    };
    pill(tone, dark).child(icon(glyph, 12.)).child(label)
}

/// `ReviewStatusBadge`: the PR's review decision.
pub fn review_status_badge(decision: &str, p: Palette, cx: &App) -> Div {
    let dark = is_dark(cx);
    let (color, glyph, label) = match decision {
        "APPROVED" => (
            success_text(dark),
            AppIcon::CircleCheckBig.path(),
            "Approved",
        ),
        "CHANGES_REQUESTED" => (danger_text(dark), IconName::CircleX.path(), "Changes"),
        "REVIEW_REQUIRED" => (warning_text(dark), AppIcon::Clock.path(), "Pending"),
        _ => (p.muted, AppIcon::MessageSquare.path(), "None"),
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(12.))
        .text_color(color)
        .child(icon(glyph, 14.))
        .child(label)
}

/// `ReviewStateBadge`: one review's state, as a small pill.
pub fn review_state_badge(state: &str, cx: &App) -> Div {
    let dark = is_dark(cx);
    let (tone, label) = match state {
        "APPROVED" => (&GREEN, "Approved"),
        "CHANGES_REQUESTED" => (&RED, "Changes requested"),
        "COMMENTED" => (&SLATE, "Commented"),
        "DISMISSED" => (&SLATE, "Dismissed"),
        "PENDING" => (&AMBER, "Pending"),
        other => (&SLATE, other),
    };
    let (bg, fg) = tone.colors(dark);
    div()
        .flex_shrink_0()
        .rounded_full()
        .px(px(6.))
        .py(px(2.))
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
        .child(label.to_string())
}

/// What `ChecksStatusIcon` shows; a merged PR's pending checks read as none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChecksStatus {
    Passing,
    Failing,
    Running,
    None,
}

impl ChecksStatus {
    pub fn of(status: &str, is_merged: bool) -> Self {
        match status {
            "SUCCESS" => Self::Passing,
            "FAILURE" | "ERROR" => Self::Failing,
            "PENDING" if !is_merged => Self::Running,
            _ => Self::None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Passing => "Checks passing",
            Self::Failing => "Checks failing",
            Self::Running => "Checks running",
            Self::None => "No checks",
        }
    }
}

/// `ChecksStatusIcon`.
pub fn checks_icon(status: ChecksStatus, p: Palette, cx: &App) -> gpui::AnyElement {
    let dark = is_dark(cx);
    match status {
        ChecksStatus::Passing => icon(AppIcon::CircleCheckBig.path(), 16.)
            .text_color(success_text(dark))
            .into_any_element(),
        ChecksStatus::Failing => icon(IconName::CircleX.path(), 16.)
            .text_color(danger_text(dark))
            .into_any_element(),
        // The web icon spun; a still one avoids frame-rate redraws for every running row.
        ChecksStatus::Running => icon(IconName::LoaderCircle.path(), 16.)
            .text_color(c(if dark { 0xfcd34d } else { 0xf59e0b }))
            .into_any_element(),
        ChecksStatus::None => icon(AppIcon::Circle.path(), 16.)
            .text_color(p.muted)
            .into_any_element(),
    }
}

/// `PRSizeBadge`: the size bucket for the PR's line counts.
pub fn size_badge(additions: i64, deletions: i64, thresholds: &PrSizeThresholds, cx: &App) -> Div {
    let label = thresholds.label(additions, deletions);
    let (bg, fg) = badge_colors(label, is_dark(cx));
    div()
        .flex_shrink_0()
        .rounded_sm()
        .px(px(6.))
        .py(px(2.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(bg)
        .text_color(fg)
        .child(label.as_str())
}

/// `LabelBadge`: a GitHub label in its own colour, with readable text.
pub fn label_badge(label: &Label) -> Div {
    let base = div()
        .flex_shrink_0()
        .rounded_full()
        .px_2()
        .py(px(2.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .child(label.name.clone());
    match parse_hex_color(&label.color) {
        Some(rgba_hex) => {
            let bg: Hsla = rgba(rgba_hex).into();
            let channel = |shift: u32| f64::from((rgba_hex >> shift) & 0xff) / 255.0;
            let luminance = 0.299 * channel(24) + 0.587 * channel(16) + 0.114 * channel(8);
            let fg = if luminance > 0.5 {
                c(0x24292f)
            } else {
                c(0xffffff)
            };
            base.bg(bg).text_color(fg).border_1().border_color(bg)
        }
        None => base,
    }
}

/// A CSS hex colour (`#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, `#` optional) as `0xrrggbbaa`.
fn parse_hex_color(color: &str) -> Option<u32> {
    let hex = color.trim_start_matches('#');
    if !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let expanded: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|ch| [ch, ch]).collect(),
        6 | 8 => hex.to_string(),
        _ => return None,
    };
    let value = u32::from_str_radix(&expanded, 16).ok()?;
    Some(if expanded.len() == 6 {
        (value << 8) | 0xff
    } else {
        value
    })
}

#[cfg(test)]
mod tests {
    use super::{ChecksStatus, parse_hex_color};

    #[test]
    fn label_colors_accept_css_hex_forms() {
        assert_eq!(parse_hex_color("d73a4a"), Some(0xd73a4aff));
        assert_eq!(parse_hex_color("#fff"), Some(0xffffffff));
        assert_eq!(parse_hex_color("0f08"), Some(0x00ff0088));
        assert_eq!(parse_hex_color("11223344"), Some(0x11223344));
        assert_eq!(parse_hex_color(""), None);
        assert_eq!(parse_hex_color("zzzzzz"), None);
        assert_eq!(parse_hex_color("12345"), None);
    }

    #[test]
    fn merged_prs_do_not_spin() {
        assert_eq!(ChecksStatus::of("PENDING", false), ChecksStatus::Running);
        assert_eq!(ChecksStatus::of("PENDING", true), ChecksStatus::None);
        assert_eq!(ChecksStatus::of("ERROR", true), ChecksStatus::Failing);
        assert_eq!(ChecksStatus::of("", false), ChecksStatus::None);
    }
}
