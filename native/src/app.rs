//! The window's root view: sidebar, routed content and toasts.

use gpui::{
    App, ClickEvent, Menu, MenuItem, Context, Div, Entity, FocusHandle, FontWeight, IntoElement, KeyBinding,
    SharedString, Subscription, Window, WindowControlArea, actions, div, img, prelude::*, px,
};
use gpui_component::{Icon, IconName, IconNamed, Sizable, tooltip::Tooltip};

use crate::assets::AppIcon;
use crate::route::Route;
use crate::state::AppState;
use crate::theme::{
    self, CODE_FONT_FAMILY, ColorTheme, PANE_GAP, PANE_RADIUS, Palette, UI_FONT_FAMILY,
    UI_TEXT_SIZE,
};
use crate::ui::{self, PANE_HEADER_HEIGHT, markdown, toast};

/// The macOS titlebar strip that hosts the traffic lights, as the React app's 38px spacer.
pub const TITLEBAR_HEIGHT: f32 = 38.;
const SIDEBAR_WIDTH: f32 = 224.;
const KEY_CONTEXT: &str = "Root";

actions!(
    review_deck,
    [Quit, GoBack, OpenMyPrs, OpenReviews, OpenFlagged, OpenSettings]
);

pub fn bind_keys(cx: &mut App) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    // As the React `vim()` wrapper, navigation keys stay inert while a text input has focus.
    let navigation = Some("Root && !Input");
    cx.bind_keys([
        KeyBinding::new(&format!("{modifier}-q"), Quit, None),
        KeyBinding::new("backspace", GoBack, navigation),
        KeyBinding::new(&format!("{modifier}-1"), OpenMyPrs, navigation),
        KeyBinding::new(&format!("{modifier}-2"), OpenReviews, navigation),
        KeyBinding::new(&format!("{modifier}-3"), OpenFlagged, navigation),
        KeyBinding::new(&format!("{modifier}-4"), OpenSettings, navigation),
    ]);
    // Global, so Cmd+Q works with nothing focused and from dialogs.
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus(vec![Menu {
        name: "Review Deck".into(),
        items: vec![MenuItem::action("Quit Review Deck", Quit)],
    }]);
}

struct NavItem {
    route: Route,
    label: &'static str,
    icon: SharedString,
    badge: Badge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Badge {
    None,
    MyPrs,
    Reviews,
    Flagged,
}

fn nav_items() -> [NavItem; 4] {
    [
        NavItem {
            route: Route::MyPrs,
            label: "My PRs",
            icon: AppIcon::GitPullRequest.path(),
            badge: Badge::MyPrs,
        },
        NavItem {
            route: Route::Reviews,
            label: "Reviews",
            icon: IconName::Eye.path(),
            badge: Badge::Reviews,
        },
        NavItem {
            route: Route::Flagged,
            label: "Flagged",
            icon: IconName::TriangleAlert.path(),
            badge: Badge::Flagged,
        },
        NavItem {
            route: Route::Settings,
            label: "Settings",
            icon: IconName::Settings.path(),
            badge: Badge::None,
        },
    ]
}

pub struct Root {
    state: Entity<AppState>,
    focus: FocusHandle,
    painted: Option<ColorTheme>,
    placeholder: Option<(Route, markdown::Markdown)>,
    _subscriptions: Vec<Subscription>,
}

impl Root {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let subscriptions = vec![
            cx.observe_window_appearance(window, |this, window, cx| this.sync_theme(window, cx)),
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.sync_theme(window, cx);
                this.sync_placeholder(cx);
                cx.notify();
            }),
        ];
        let mut root = Self {
            state,
            focus,
            painted: None,
            placeholder: None,
            _subscriptions: subscriptions,
        };
        root.sync_theme(window, cx);
        root.sync_placeholder(cx);
        root
    }

    pub fn state(&self) -> &Entity<AppState> {
        &self.state
    }

    /// Markdown is parsed when the route changes, never while rendering.
    fn sync_placeholder(&mut self, cx: &mut Context<Self>) {
        let route = self.state.read(cx).route().clone();
        if self.placeholder.as_ref().is_none_or(|(r, _)| *r != route) {
            let parsed = markdown::Markdown::parse(&placeholder(&route));
            self.placeholder = Some((route, parsed));
        }
    }

    fn sync_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = self
            .state
            .read(cx)
            .appearance
            .color_theme(theme::system_is_light(window));
        if self.painted != Some(theme) {
            self.painted = Some(theme);
            theme::apply_theme(theme, window, cx);
            cx.notify();
        }
    }

    fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.navigate(route, cx));
    }

    fn render_sidebar(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let state = self.state.read(cx);
        let current = state.route().clone();
        let signed_in = state.viewer.is_some();
        let badges = state.badges;
        let viewer = state.viewer.clone();
        let shortcut_modifier = if cfg!(target_os = "macos") {
            "\u{2318}"
        } else {
            "Ctrl+"
        };

        let nav = nav_items()
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let active = item.route == current;
                let count = match item.badge {
                    Badge::None => 0,
                    Badge::MyPrs => badges.my_prs,
                    Badge::Reviews => badges.reviews,
                    Badge::Flagged => badges.flagged,
                };
                let (badge_bg, badge_fg) = match item.badge {
                    Badge::Flagged => (p.deleted_mark.opacity(0.2), p.deleted),
                    Badge::Reviews => (p.warning_mark.opacity(0.2), p.warning_mark),
                    _ => (p.raised, p.text),
                };
                let route = item.route.clone();
                div()
                    .id(SharedString::from(format!("nav-{}", item.label)))
                    .debug_selector(move || format!("nav-{index}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded_md()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .map(|el| {
                        if active {
                            el.bg(p.selected).text_color(p.text)
                        } else {
                            el.text_color(p.muted)
                                .hover(move |style| style.bg(p.raised).text_color(p.text))
                        }
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.navigate(route.clone(), cx)
                    }))
                    .child(Icon::default().path(item.icon).size_4())
                    .child(div().flex_1().child(item.label))
                    .when(signed_in && count > 0, |el| {
                        el.child(
                            div()
                                .rounded_full()
                                .px(px(6.))
                                .py(px(2.))
                                .text_size(px(10.))
                                .line_height(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .bg(badge_bg)
                                .text_color(badge_fg)
                                .child(count.to_string()),
                        )
                    })
                    .child(
                        div()
                            .rounded_sm()
                            .px(px(4.))
                            .py(px(1.))
                            .bg(p.raised)
                            .font_family(CODE_FONT_FAMILY)
                            .text_size(px(10.))
                            .text_color(p.muted.opacity(0.6))
                            .child(format!("{shortcut_modifier}{}", index + 1)),
                    )
            })
            .collect::<Vec<_>>();

        let footer = match viewer {
            Some(viewer) => {
                let initial = viewer
                    .login
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                let avatar = match viewer.avatar_url {
                    Some(url) => img(SharedString::from(url))
                        .size(px(24.))
                        .rounded_full()
                        .into_any_element(),
                    None => div()
                        .size(px(24.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(p.selected)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(initial)
                        .into_any_element(),
                };
                let settings_active = current == Route::Settings;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(avatar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(viewer.login),
                    )
                    .child(
                        div()
                            .id("footer-settings")
                            .tooltip(|window, cx| {
                                Tooltip::new("Global Settings").build(window, cx)
                            })
                            .p_1()
                            .rounded_md()
                            .cursor_pointer()
                            .map(|el| {
                                if settings_active {
                                    el.bg(p.selected).text_color(p.text)
                                } else {
                                    el.text_color(p.muted)
                                        .hover(move |s| s.bg(p.raised).text_color(p.text))
                                }
                            })
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.navigate(Route::Settings, cx)
                            }))
                            .child(Icon::new(IconName::Settings).small()),
                    )
                    .into_any_element()
            }
            None => div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child("Not connected")
                .into_any_element(),
        };

        div()
            .debug_selector(|| "sidebar".into())
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .rounded(px(PANE_RADIUS))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.panel)
            .overflow_hidden()
            .child(
                div()
                    .id("sidebar-title")
                    .h(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .on_click(|event, window, _| {
                        if event.click_count() == 2 {
                            window.titlebar_double_click();
                        }
                    })
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text)
                            .child("Review Deck"),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p(px(6.))
                    .children(nav),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .p_2()
                    .child(footer),
            )
    }

    fn render_content(
        &mut self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let route = self.state.read(cx).route().clone();
        let body = self
            .placeholder
            .as_ref()
            .map(|(_, md)| markdown::render_markdown(md, "route-placeholder", window, cx));
        div()
            .debug_selector(|| "content".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(PANE_RADIUS))
            .border_1()
            .border_color(p.border_subtle)
            .bg(p.panel)
            .overflow_hidden()
            .child(
                div()
                    .h(px(PANE_HEADER_HEIGHT))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(p.border_subtle)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(route.title()),
            )
            .child(
                div()
                    .id("content-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .children(body)
                    .child(ui::empty_state(
                        "Not yet ported",
                        format!("Replaces the React route {}", route.web_path()),
                        p.muted,
                    )),
            )
    }
}

fn placeholder(route: &Route) -> String {
    match route {
        Route::Onboarding => "Connect **Review Deck** to GitHub to see your pull requests \
            and review requests."
            .into(),
        Route::MyPrs => "Pull requests you have opened.".into(),
        Route::Reviews => "Pull requests waiting for your review, and ones you have reviewed."
            .into(),
        Route::Flagged => "Review requests that match your flag rules.".into(),
        Route::Settings => "Account, theme, repositories and flag rules.".into(),
        Route::Detail { node_id } => format!("Pull request `{node_id}`."),
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let sidebar = self.render_sidebar(p, cx);
        let content = self.render_content(p, window, cx);
        div()
            .debug_selector(|| "root".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &GoBack, _, cx| {
                this.state.update(cx, |state, cx| state.go_back(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenMyPrs, _, cx| this.navigate(Route::MyPrs, cx)))
            .on_action(
                cx.listener(|this, _: &OpenReviews, _, cx| this.navigate(Route::Reviews, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenFlagged, _, cx| this.navigate(Route::Flagged, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenSettings, _, cx| this.navigate(Route::Settings, cx)),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.canvas)
            .text_color(p.text)
            .text_size(px(UI_TEXT_SIZE))
            .font_family(UI_FONT_FAMILY)
            .child(
                div()
                    .id("titlebar")
                    .h(px(TITLEBAR_HEIGHT))
                    .flex_shrink_0()
                    .w_full()
                    .window_control_area(WindowControlArea::Drag)
                    .on_click(|event, window, _| {
                        if event.click_count() == 2 {
                            window.titlebar_double_click();
                        }
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(PANE_GAP))
                    .px(px(PANE_GAP))
                    .pb(px(PANE_GAP))
                    .child(sidebar)
                    .child(content),
            )
            .child(toast::toast_stack(&self.state, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn open(cx: &mut TestAppContext) -> (Entity<Root>, &mut VisualTestContext) {
        cx.update(crate::initialize_ui);
        cx.add_window_view(|window, cx| {
            let state = cx.new(|_| AppState::in_memory());
            Root::new(state, window, cx)
        })
    }

    fn route(root: &Entity<Root>, cx: &mut VisualTestContext) -> Route {
        cx.update(|_, cx| root.read(cx).state().read(cx).route().clone())
    }

    #[gpui::test]
    fn shortcuts_switch_tabs_and_backspace_walks_history(cx: &mut TestAppContext) {
        let (root, cx) = open(cx);
        assert_eq!(route(&root, cx), Route::Onboarding);
        cx.simulate_keystrokes("cmd-2");
        assert_eq!(route(&root, cx), Route::Reviews);
        cx.simulate_keystrokes("cmd-3 cmd-4");
        assert_eq!(route(&root, cx), Route::Settings);
        cx.update(|_, cx| {
            root.read(cx).state().clone().update(cx, |state, cx| {
                state.navigate(
                    Route::Detail {
                        node_id: "PR_kw".into(),
                    },
                    cx,
                )
            })
        });
        cx.simulate_keystrokes("backspace");
        assert_eq!(route(&root, cx), Route::Settings);
        cx.simulate_keystrokes("backspace backspace backspace");
        assert_eq!(route(&root, cx), Route::Onboarding);
        cx.simulate_keystrokes("backspace");
        assert_eq!(route(&root, cx), Route::Onboarding);
        cx.simulate_keystrokes("cmd-1");
        assert_eq!(route(&root, cx), Route::MyPrs);
    }

    #[gpui::test]
    fn clicking_the_sidebar_navigates(cx: &mut TestAppContext) {
        let (root, cx) = open(cx);
        cx.run_until_parked();
        let flagged = cx
            .debug_bounds("nav-2")
            .expect("sidebar renders the Flagged item");
        cx.simulate_click(flagged.center(), gpui::Modifiers::none());
        assert_eq!(route(&root, cx), Route::Flagged);
    }

    struct InputHost {
        input: Entity<gpui_component::input::InputState>,
        backs: usize,
        tabs: usize,
    }

    impl Render for InputHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context(KEY_CONTEXT)
                .on_action(cx.listener(|this, _: &GoBack, _, _| this.backs += 1))
                .on_action(cx.listener(|this, _: &OpenReviews, _, _| this.tabs += 1))
                .child(gpui_component::input::Input::new(&self.input))
        }
    }

    #[gpui::test]
    fn text_inputs_keep_backspace_and_shortcuts_for_editing(cx: &mut TestAppContext) {
        cx.update(crate::initialize_ui);
        let host = std::rc::Rc::new(std::cell::RefCell::new(None));
        let slot = host.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let input = cx.new(|cx| gpui_component::input::InputState::new(window, cx));
            input.update(cx, |input, cx| input.focus(window, cx));
            let view = cx.new(|_| InputHost {
                input,
                backs: 0,
                tabs: 0,
            });
            *slot.borrow_mut() = Some(view.clone());
            gpui_component::Root::new(view, window, cx)
        });
        let host = host.borrow().clone().unwrap();
        cx.simulate_keystrokes("a b backspace cmd-2");
        cx.update(|_, cx| {
            let host = host.read(cx);
            assert_eq!(host.input.read(cx).value(), "a");
            assert_eq!((host.backs, host.tabs), (0, 0));
        });
    }
}
