//! Palettes and the GPUI Component theme, adapted from Peeker's native app.
//!
//! The Go/React app stores `theme` as "system", "light" or "dark". Native maps "dark" to
//! Nord and adds Ayu as an extra dark choice.

pub mod ayu;
pub mod light;
pub mod nord;

use std::sync::{Arc, LazyLock};

use gpui::{App, Font, FontFeatures, Global, Hsla, Window, WindowAppearance, font, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};

pub const UI_FONT_FAMILY: &str = "Inter";
pub const CODE_FONT_FAMILY: &str = "JetBrains Mono";
pub const UI_TEXT_SIZE: f32 = 13.;
pub const CODE_TEXT_SIZE: f32 = 12.;
pub const PANE_RADIUS: f32 = 10.;
pub const PANE_GAP: f32 = 12.;

pub static CODE_FONT: LazyLock<Font> = LazyLock::new(|| {
    let mut font = font(CODE_FONT_FAMILY);
    font.features = FontFeatures(Arc::new(vec![("calt".into(), 1), ("liga".into(), 1)]));
    font
});

/// The user's appearance choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Nord,
    Ayu,
}

impl Appearance {
    pub const ALL: [Self; 4] = [Self::System, Self::Light, Self::Nord, Self::Ayu];

    /// Reads the shared `theme` setting; unknown values follow the system.
    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" | "nord" => Self::Nord,
            "ayu" => Self::Ayu,
            _ => Self::System,
        }
    }

    /// The `theme` setting value, kept compatible with the Go/React app.
    pub fn setting_value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Nord => "dark",
            Self::Ayu => "ayu",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Nord => "Nord",
            Self::Ayu => "Ayu",
        }
    }

    pub fn color_theme(self, system_light: bool) -> ColorTheme {
        match self {
            Self::Light => ColorTheme::Light,
            Self::Nord => ColorTheme::Nord,
            Self::Ayu => ColorTheme::Ayu,
            Self::System if system_light => ColorTheme::Light,
            Self::System => ColorTheme::Nord,
        }
    }
}

/// The palette actually painted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorTheme {
    #[default]
    Nord,
    Ayu,
    Light,
}

/// The painted theme, readable from any render function.
#[derive(Clone, Copy, Default)]
pub struct ActiveTheme(pub ColorTheme);

impl Global for ActiveTheme {}

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub canvas: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub code_muted: Hsla,
    pub border: Hsla,
    pub border_subtle: Hsla,
    pub accent: Hsla,
    pub selected: Hsla,
    pub selected_added: Hsla,
    pub selected_deleted: Hsla,
    pub added_mark: Hsla,
    pub deleted_mark: Hsla,
    pub warning_mark: Hsla,
    pub added_on_soft: Hsla,
    pub deleted_on_soft: Hsla,
    pub added: Hsla,
    pub added_bg: Hsla,
    pub deleted: Hsla,
    pub diff_removed: Hsla,
    pub deleted_bg: Hsla,
    pub info: Hsla,
}

impl Palette {
    pub fn current(cx: &App) -> Self {
        Self::new(
            cx.try_global::<ActiveTheme>()
                .copied()
                .unwrap_or_default()
                .0,
        )
    }

    pub fn new(theme: ColorTheme) -> Self {
        let c = |value| rgb(value).into();
        match theme {
            ColorTheme::Light => Self {
                background: c(light::BACKGROUND),
                canvas: c(light::CANVAS),
                panel: c(light::BACKGROUND),
                raised: c(light::MUTED),
                text: c(light::FOREGROUND),
                muted: c(light::MUTED_FOREGROUND),
                code_muted: c(light::DIFF_MUTED),
                border: c(light::BORDER),
                border_subtle: c(light::BORDER_SUBTLE),
                accent: c(light::PRIMARY_TEXT),
                selected: rgba(light::SELECTED_INACTIVE).into(),
                selected_added: c(light::SUCCESS_ON_SOLID),
                selected_deleted: c(light::DANGER_ON_SOLID),
                added_mark: c(light::SUCCESS_MARK),
                deleted_mark: c(light::DANGER_MARK),
                warning_mark: c(light::WARNING_MARK),
                added_on_soft: c(light::SUCCESS_ON_SOFT),
                deleted_on_soft: c(light::DANGER_ON_SOFT),
                added: c(light::SUCCESS_TEXT),
                added_bg: c(light::DIFF_ADDED_BG),
                deleted: c(light::DANGER_TEXT),
                diff_removed: c(light::DIFF_REMOVED),
                deleted_bg: c(light::DIFF_REMOVED_BG),
                info: c(light::INFO_TEXT),
            },
            ColorTheme::Ayu => Self {
                background: c(ayu::BACKGROUND),
                canvas: c(ayu::RECESSED),
                panel: c(ayu::BACKGROUND),
                raised: Hsla::from(rgb(ayu::BACKGROUND))
                    .blend(Hsla::from(rgb(ayu::FOREGROUND)).opacity(0.05)),
                text: c(ayu::FOREGROUND),
                muted: c(ayu::MUTED),
                code_muted: c(ayu::COMMENT),
                border: c(ayu::BORDER),
                border_subtle: c(ayu::BORDER_SUBTLE),
                accent: c(ayu::ACCENT),
                selected: Hsla::from(rgb(ayu::BACKGROUND))
                    .blend(Hsla::from(rgb(ayu::FOREGROUND)).opacity(0.1)),
                selected_added: c(ayu::SAFE_ON_SOLID),
                selected_deleted: c(ayu::DANGER_ON_SOLID),
                added_mark: c(ayu::ADDED),
                deleted_mark: c(ayu::REMOVED),
                warning_mark: c(ayu::TYPE),
                added_on_soft: c(ayu::ADDED),
                deleted_on_soft: c(ayu::REMOVED),
                added: c(ayu::ADDED),
                added_bg: c(ayu::ADDED_BG),
                deleted: c(ayu::REMOVED),
                diff_removed: c(ayu::REMOVED),
                deleted_bg: c(ayu::REMOVED_BG),
                info: c(ayu::FUNCTION),
            },
            ColorTheme::Nord => Self {
                background: c(nord::BACKGROUND),
                canvas: c(nord::RECESSED),
                panel: c(nord::BACKGROUND),
                raised: Hsla::from(rgb(nord::BACKGROUND))
                    .blend(Hsla::from(rgb(nord::FOREGROUND)).opacity(0.05)),
                text: c(nord::FOREGROUND),
                muted: c(nord::MUTED),
                code_muted: c(nord::COMMENT),
                border: c(nord::BORDER),
                border_subtle: c(nord::BORDER_SUBTLE),
                accent: c(nord::ACCENT),
                selected: Hsla::from(rgb(nord::BACKGROUND))
                    .blend(Hsla::from(rgb(nord::FOREGROUND)).opacity(0.1)),
                selected_added: c(nord::SAFE_ON_SOLID),
                selected_deleted: c(nord::DANGER_ON_SOLID),
                added_mark: c(nord::ADDED),
                deleted_mark: c(nord::TAG),
                warning_mark: c(nord::TYPE),
                added_on_soft: c(nord::ADDED_ON_SOFT),
                deleted_on_soft: c(nord::REMOVED_ON_SOFT),
                added: c(nord::ADDED),
                added_bg: c(nord::ADDED_BG),
                deleted: c(nord::TAG),
                diff_removed: c(nord::REMOVED),
                deleted_bg: c(nord::REMOVED_BG),
                info: c(nord::FUNCTION),
            },
        }
    }
}

/// Paints `theme` into GPUI Component's global theme and records it as active.
pub fn apply_theme(color_theme: ColorTheme, window: &mut Window, cx: &mut App) {
    cx.set_global(ActiveTheme(color_theme));
    Theme::change(
        if color_theme == ColorTheme::Light {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
        Some(window),
        cx,
    );
    let p = Palette::new(color_theme);
    let theme = Theme::global_mut(cx);
    theme.font_size = px(UI_TEXT_SIZE);
    theme.font_family = UI_FONT_FAMILY.into();
    theme.radius = px(5.);
    theme.mono_font_family = CODE_FONT_FAMILY.into();
    theme.colors.background = p.background;
    theme.colors.foreground = p.text;
    theme.colors.border = p.border;
    theme.colors.input = p.border;
    theme.colors.muted = p.raised;
    theme.colors.muted_foreground = p.muted;
    theme.colors.primary = p.accent;
    theme.colors.primary_foreground = p.background;
    theme.colors.secondary = p.raised;
    theme.colors.secondary_foreground = p.text;
    theme.colors.secondary_hover = p.selected;
    theme.colors.secondary_active = p.selected;
    theme.colors.accent = p.selected;
    theme.colors.accent_foreground = p.text;
    theme.colors.ring = p.accent;
    theme.colors.caret = p.accent;
    theme.colors.selection = p.accent.opacity(0.25);
    theme.colors.primary_hover = p.accent.blend(p.text.opacity(0.12));
    theme.colors.primary_active = theme.colors.primary_hover;
    theme.colors.popover = p.panel;
    theme.colors.popover_foreground = p.text;
    theme.colors.list = p.panel;
    theme.colors.list_hover = p.raised;
    theme.colors.list_active = p.selected;
    theme.colors.list_active_border = p.accent;
    theme.colors.scrollbar = p.panel;
    theme.colors.scrollbar_thumb = p.text.opacity(0.15);
    theme.colors.scrollbar_thumb_hover = p.text.opacity(0.25);
    theme.colors.danger = p.deleted_mark;
    theme.colors.danger_hover = p.deleted_mark.blend(p.text.opacity(0.12));
    theme.colors.danger_active = theme.colors.danger_hover;
    theme.colors.danger_foreground = p.background;
    theme.colors.success = p.added_mark;
    theme.colors.success_foreground = p.background;
    theme.colors.success_hover = p.added_mark.blend(p.text.opacity(0.12));
    theme.colors.success_active = theme.colors.success_hover;
    theme.colors.info = p.accent;
    theme.colors.info_foreground = p.background;
    theme.colors.info_hover = theme.colors.primary_hover;
    theme.colors.info_active = theme.colors.primary_active;
    theme.colors.link = p.accent;
    theme.colors.link_hover = theme.colors.primary_hover;
    theme.colors.link_active = theme.colors.primary_active;
    theme.colors.title_bar = p.canvas;
    theme.colors.title_bar_border = p.border_subtle;
    if color_theme == ColorTheme::Light {
        let c = |value| Hsla::from(rgb(value));
        theme.colors.primary = c(light::PRIMARY);
        theme.colors.primary_hover = c(light::PRIMARY_HOVER);
        theme.colors.primary_active = c(light::PRIMARY_HOVER);
        theme.colors.primary_foreground = c(light::PRIMARY_FOREGROUND);
        theme.colors.secondary = rgba(light::SECONDARY).into();
        theme.colors.secondary_hover = rgba(light::HOVER).into();
        theme.colors.input = rgba(light::INPUT).into();
        theme.colors.ring = rgba(light::RING).into();
        theme.colors.popover = p.background;
        theme.colors.popover_foreground = p.text;
        theme.colors.list = p.background;
        theme.colors.list_hover = rgba(light::HOVER).into();
        theme.colors.list_active = p.selected;
        theme.colors.scrollbar_thumb = rgba(light::SCROLLBAR_THUMB).into();
        theme.colors.scrollbar_thumb_hover = rgba(light::SCROLLBAR_THUMB_HOVER).into();
        theme.colors.danger = c(light::DANGER);
        theme.colors.danger_hover = c(light::DANGER_HOVER);
        theme.colors.danger_active = c(light::DANGER_HOVER);
        theme.colors.danger_foreground = c(light::PRIMARY_FOREGROUND);
        theme.colors.success = c(light::SUCCESS);
        theme.colors.info = c(light::INFO);
        theme.colors.link = c(light::INFO_TEXT);
    }
}

pub fn system_is_light(window: &Window) -> bool {
    matches!(
        window.appearance(),
        WindowAppearance::Light | WindowAppearance::VibrantLight
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_theme_setting_round_trips_and_maps_dark_to_nord() {
        assert_eq!(Appearance::from_setting("dark"), Appearance::Nord);
        assert_eq!(Appearance::from_setting("light"), Appearance::Light);
        assert_eq!(Appearance::from_setting("system"), Appearance::System);
        assert_eq!(Appearance::from_setting(""), Appearance::System);
        for appearance in Appearance::ALL {
            assert_eq!(
                Appearance::from_setting(appearance.setting_value()),
                appearance
            );
        }
        assert_eq!(Appearance::System.color_theme(true), ColorTheme::Light);
        assert_eq!(Appearance::System.color_theme(false), ColorTheme::Nord);
        assert_eq!(Appearance::Ayu.color_theme(true), ColorTheme::Ayu);
    }
}
