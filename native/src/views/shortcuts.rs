//! The `?` keyboard shortcut overlay (`frontend/src/components/layout/ShortcutHintBar.tsx`):
//! the shortcuts for the current page, then the global ones. `?`, Escape or a click outside
//! closes it.

use gpui::{
    App, Context, FocusHandle, Focusable, FontWeight, IntoElement, KeyBinding, MouseButton, Window,
    actions, div, prelude::*, px,
};

use crate::route::Route;
use crate::theme::{CODE_FONT_FAMILY, Palette};

pub const KEY_CONTEXT: &str = "ShortcutOverlay";
const WIDTH: f32 = 448.;

actions!(shortcuts, [ToggleShortcuts, CloseShortcuts]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        // `Shift+?` through the `vim()` wrapper: inert while a text input has focus.
        KeyBinding::new("?", ToggleShortcuts, Some("Root && !Input")),
        KeyBinding::new("escape", CloseShortcuts, Some(KEY_CONTEXT)),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hint {
    pub keys: &'static str,
    pub label: &'static str,
}

const fn hint(keys: &'static str, label: &'static str) -> Hint {
    Hint { keys, label }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HintGroup {
    pub title: &'static str,
    pub hints: &'static [Hint],
}

// The web list said "⌘+1-5", but only four sidebar routes ever had shortcuts.
pub const GLOBAL_HINTS: &[Hint] = &[
    hint("\u{2318}K", "command palette"),
    hint("\u{2318}+1-4", "switch sidebar tabs"),
    hint("Shift+J/K", "smooth scroll"),
    hint("`", "debug console"),
    hint("?", "toggle this popup"),
];

pub const LIST_HINTS: &[Hint] = &[
    hint("j/k", "navigate rows"),
    hint("Enter/l", "open PR"),
    hint("o", "open in GitHub"),
    hint("/", "focus search"),
    hint("gg/G", "jump to top/bottom"),
    hint("n/N", "next/prev page"),
    hint("R", "refresh"),
    hint("v", "visual select"),
    hint("Space", "toggle pick"),
    hint("c", "copy selection"),
    hint("t", "toggle drafts"),
    hint("s", "toggle stacked"),
    hint("f", "toggle approved"),
];

pub const REVIEW_REQUEST_HINTS: &[Hint] = &[hint("x", "hide review request")];

pub const MY_PRS_HINTS: &[Hint] = &[hint("1/2", "Open / Recently Merged tab")];

pub const DETAIL_HINTS: &[Hint] = &[
    hint("1-4", "Walkthrough / Files / Conversation / AI review"),
    hint("5/6", "checks / commits in the rail"),
    hint("7", "activity"),
    hint("h/l", "prev/next tab"),
    hint("j/k", "scroll / navigate items"),
    hint("Space", "toggle expand file"),
    hint("Enter", "open / generate"),
    hint("D", "generate AI description"),
    hint("E", "generate AI review (shown on tab 4)"),
    hint("H", "generate AI title"),
    hint("gg", "jump to top"),
    hint("Backspace", "go back"),
    hint("R", "refresh"),
    hint("r", "resolve thread"),
    hint("u", "unresolve thread"),
    hint("o", "open in GitHub"),
    hint("a", "assign reviewer"),
    hint("b", "assign label"),
    hint("m", "merge"),
    hint("A", "approve"),
    hint("d", "request changes"),
];

/// The Files tab: the tree on the left, the diff on the right.
pub const FILES_HINTS: &[Hint] = &[
    hint("j/k", "next/prev hunk (tree: next/prev file)"),
    hint("Shift+J/K", "next/prev file"),
    hint("Ctrl+D/U", "half page down/up"),
    hint("\u{2193}/\u{2191}", "scroll a few lines"),
    hint("gg/G", "top/bottom of the diff"),
    hint("h/l", "focus tree/diff"),
    hint("Shift+F", "toggle diff focus"),
    hint("\u{2190}/\u{2192}", "tree: collapse/expand folder"),
    hint("z/Space", "fold file"),
];

pub const SETTINGS_HINTS: &[Hint] = &[
    hint("j/k", "scroll page"),
    hint("h/l", "prev/next tab"),
    hint("1-4", "switch settings tab"),
];

/// `getHintGroupsForPath`. Flagged and onboarding matched no page and show only the global
/// shortcuts.
pub fn hint_groups(route: &Route) -> Vec<HintGroup> {
    let global = HintGroup {
        title: "Global",
        hints: GLOBAL_HINTS,
    };
    let list = HintGroup {
        title: "List Navigation",
        hints: LIST_HINTS,
    };
    match route {
        Route::Detail { .. } => vec![
            HintGroup {
                title: "PR Detail",
                hints: DETAIL_HINTS,
            },
            HintGroup {
                title: "Files",
                hints: FILES_HINTS,
            },
            global,
        ],
        Route::Reviews => vec![
            list,
            HintGroup {
                title: "Review Requests",
                hints: REVIEW_REQUEST_HINTS,
            },
            global,
        ],
        Route::MyPrs => vec![
            list,
            HintGroup {
                title: "My PRs",
                hints: MY_PRS_HINTS,
            },
            global,
        ],
        Route::Settings => vec![
            HintGroup {
                title: "Settings",
                hints: SETTINGS_HINTS,
            },
            global,
        ],
        Route::Flagged | Route::Onboarding => vec![global],
    }
}

/// The overlay. Its owner closes it on [`CloseShortcuts`] and [`ToggleShortcuts`], which
/// bubble up from here, and on [`ShortcutsOverlay::on_dismiss`] clicks outside.
pub struct ShortcutsOverlay {
    route: Route,
    focus: FocusHandle,
}

impl Focusable for ShortcutsOverlay {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ShortcutsOverlay {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        Self { route, focus }
    }

    pub fn route(&self) -> &Route {
        &self.route
    }
}

impl Render for ShortcutsOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let groups = hint_groups(&self.route).into_iter().map(|group| {
            div()
                .child(
                    div()
                        .mb(px(6.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.muted)
                        .child(group.title.to_uppercase()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .children(group.hints.iter().map(|hint| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .py(px(2.))
                                .child(div().text_size(px(13.)).child(hint.label))
                                .child(
                                    div()
                                        .min_w(px(48.))
                                        .rounded_sm()
                                        .bg(p.raised)
                                        .px_2()
                                        .py(px(2.))
                                        .flex()
                                        .justify_center()
                                        .font_family(CODE_FONT_FAMILY)
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(hint.keys),
                                )
                        })),
                )
        });

        div()
            .id("shortcut-overlay")
            .debug_selector(|| "shortcut-overlay".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::black().opacity(0.4))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| {
                    window.dispatch_action(Box::new(CloseShortcuts), cx)
                }),
            )
            .child(
                div()
                    .id("shortcut-overlay-panel")
                    .w(px(WIDTH))
                    .rounded_xl()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .text_color(p.text)
                    .shadow_2xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .border_b_1()
                            .border_color(p.border)
                            .px_5()
                            .py_3()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Keyboard Shortcuts"),
                            )
                            .child(
                                div()
                                    .rounded_sm()
                                    .bg(p.raised)
                                    .px(px(6.))
                                    .py(px(1.))
                                    .font_family(CODE_FONT_FAMILY)
                                    .text_size(px(10.))
                                    .text_color(p.muted)
                                    .child("? to close"),
                            ),
                    )
                    .child(
                        div()
                            .id("shortcut-overlay-body")
                            .max_h(px(540.))
                            .overflow_y_scroll()
                            .px_5()
                            .py_3()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .children(groups),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(route: Route) -> Vec<&'static str> {
        hint_groups(&route).iter().map(|g| g.title).collect()
    }

    #[test]
    fn each_route_lists_its_page_shortcuts_then_the_global_ones() {
        assert_eq!(
            titles(Route::Detail {
                node_id: "PR_1".into()
            }),
            ["PR Detail", "Files", "Global"]
        );
        assert_eq!(
            titles(Route::Reviews),
            ["List Navigation", "Review Requests", "Global"]
        );
        assert_eq!(
            titles(Route::MyPrs),
            ["List Navigation", "My PRs", "Global"]
        );
        assert_eq!(titles(Route::Settings), ["Settings", "Global"]);
        assert_eq!(titles(Route::Flagged), ["Global"]);
        assert_eq!(titles(Route::Onboarding), ["Global"]);
    }

    #[test]
    fn hint_lists_match_the_web_overlay() {
        assert_eq!(LIST_HINTS.len(), 13);
        // The web overlay's one "1-6 switch tab" is three lines for the tabs and rail.
        assert_eq!(DETAIL_HINTS.len(), 21);
        assert_eq!(
            DETAIL_HINTS[0],
            hint("1-4", "Walkthrough / Files / Conversation / AI review")
        );
        assert_eq!(GLOBAL_HINTS[0], hint("\u{2318}K", "command palette"));
        assert_eq!(REVIEW_REQUEST_HINTS, [hint("x", "hide review request")]);
        assert_eq!(
            SETTINGS_HINTS.iter().map(|h| h.keys).collect::<Vec<_>>(),
            ["j/k", "h/l", "1-4"]
        );
    }
}
