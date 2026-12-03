//! Toast stack, mirroring `frontend/src/components/ui/Toast.tsx`.
//!
//! Toasts dismiss on a timer (4s by default); there is no exit animation.

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Entity, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px};
use gpui_component::{Icon, IconName, Sizable};

use crate::assets::AppIcon;
use crate::state::AppState;
use crate::theme::Palette;

pub const DEFAULT_DURATION: Duration = Duration::from_millis(4000);
const TOAST_WIDTH: f32 = 320.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
    Info,
}

pub type ToastAction = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub message: SharedString,
    pub kind: ToastKind,
    /// `None` keeps the toast until dismissed.
    pub duration: Option<Duration>,
    pub on_click: Option<ToastAction>,
}

#[derive(Default)]
pub struct Toasts {
    next_id: u64,
    items: Vec<Toast>,
}

impl Toasts {
    pub fn items(&self) -> &[Toast] {
        &self.items
    }

    pub fn push(
        &mut self,
        message: impl Into<SharedString>,
        kind: ToastKind,
        duration: Option<Duration>,
        on_click: Option<ToastAction>,
    ) -> u64 {
        self.next_id += 1;
        self.items.push(Toast {
            id: self.next_id,
            message: message.into(),
            kind,
            duration,
            on_click,
        });
        self.next_id
    }

    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|toast| toast.id != id);
        self.items.len() != before
    }
}

/// Bottom-right overlay of every visible toast.
pub fn toast_stack(state: &Entity<AppState>, cx: &App) -> impl IntoElement {
    let p = Palette::current(cx);
    let toasts = state.read(cx).toasts.items().to_vec();
    div()
        .absolute()
        .bottom(px(16.))
        .right(px(16.))
        .flex()
        .flex_col()
        .gap_2()
        .children(
            toasts
                .into_iter()
                .map(|toast| toast_item(toast, state.clone(), p)),
        )
}

fn toast_item(toast: Toast, state: Entity<AppState>, p: Palette) -> impl IntoElement {
    let (icon, color) = match toast.kind {
        ToastKind::Success => (Icon::new(IconName::CircleCheck), p.added_mark),
        ToastKind::Error => (Icon::new(AppIcon::CircleAlert), p.deleted_mark),
        ToastKind::Info => (Icon::new(IconName::Info), p.info),
    };
    let id = toast.id;
    let clickable = toast.on_click.clone();
    let dismiss_state = state.clone();
    div()
        .id(("toast", id))
        .debug_selector(move || format!("toast-{id}"))
        .w(px(TOAST_WIDTH))
        .flex()
        .items_start()
        .gap_2()
        .px_3()
        .py(px(10.))
        .rounded_lg()
        .border_1()
        .border_color(p.border)
        .bg(p.panel)
        .shadow_lg()
        .when_some(clickable, move |el, action| {
            el.cursor_pointer()
                .hover(move |style| style.bg(p.raised))
                .on_click(move |_, window, cx| {
                    action(window, cx);
                    state.update(cx, |state, cx| state.dismiss_toast(id, cx));
                })
        })
        .child(
            icon.small()
                .text_color(color)
                .mt(px(2.))
                .flex_shrink_0(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(p.text)
                        .child(toast.message.clone()),
                )
                .when(toast.on_click.is_some(), |el| {
                    el.child(
                        div()
                            .mt(px(2.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child("Click to view"),
                    )
                }),
        )
        .child(
            div()
                .id(("toast-dismiss", id))
                .flex_shrink_0()
                .p(px(2.))
                .rounded_sm()
                .text_color(p.muted)
                .hover(move |style| style.text_color(p.text))
                .font_weight(FontWeight::MEDIUM)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    dismiss_state.update(cx, |state, cx| state.dismiss_toast(id, cx));
                })
                .child(Icon::new(IconName::Close).xsmall()),
        )
}
