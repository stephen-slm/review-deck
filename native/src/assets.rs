//! Embedded fonts and icons.
//!
//! Fonts are registered with GPUI's text system so the UI never depends on what is installed.
//! Icons the GPUI Component bundle lacks are served from `app-icons/`; every other path falls
//! through to `gpui_component_assets`.

use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};
use gpui_component::IconNamed;

const FONTS: [&[u8]; 5] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-SemiBold.ttf"),
];

const APP_ICONS: [(&str, &[u8]); 2] = [
    (
        "app-icons/git-pull-request.svg",
        include_bytes!("../assets/icons/git-pull-request.svg"),
    ),
    (
        "app-icons/circle-alert.svg",
        include_bytes!("../assets/icons/circle-alert.svg"),
    ),
];

pub fn register_fonts(cx: &mut App) {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|bytes| Cow::Borrowed(*bytes)).collect())
        .expect("bundled interface and code fonts are valid");
}

/// Review Deck's icons ahead of GPUI Component's bundled set.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = APP_ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_component_assets::Assets.list(path)?;
        names.extend(
            APP_ICONS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}

/// Icons served from [`Assets`] rather than GPUI Component's set.
#[derive(Clone, Copy)]
pub enum AppIcon {
    GitPullRequest,
    /// Lucide `AlertCircle`, the React toast's error icon.
    CircleAlert,
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        match self {
            Self::GitPullRequest => "app-icons/git-pull-request.svg".into(),
            Self::CircleAlert => "app-icons/circle-alert.svg".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icons_resolve_and_bundled_icons_fall_through() {
        let assets = Assets;
        for icon in [AppIcon::GitPullRequest, AppIcon::CircleAlert] {
            assert!(assets.load(&icon.path()).unwrap().is_some());
        }
        assert!(assets.load("icons/eye.svg").unwrap().is_some());
    }
}
