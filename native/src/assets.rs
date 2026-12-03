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

const APP_ICONS: [(&str, &[u8]); 41] = [
    (
        "app-icons/reply.svg",
        include_bytes!("../assets/icons/reply.svg"),
    ),
    (
        "app-icons/send.svg",
        include_bytes!("../assets/icons/send.svg"),
    ),
    (
        "app-icons/file-code.svg",
        include_bytes!("../assets/icons/file-code.svg"),
    ),
    (
        "app-icons/git-pull-request.svg",
        include_bytes!("../assets/icons/git-pull-request.svg"),
    ),
    (
        "app-icons/circle-alert.svg",
        include_bytes!("../assets/icons/circle-alert.svg"),
    ),
    (
        "app-icons/key-round.svg",
        include_bytes!("../assets/icons/key-round.svg"),
    ),
    (
        "app-icons/log-out.svg",
        include_bytes!("../assets/icons/log-out.svg"),
    ),
    (
        "app-icons/refresh-cw.svg",
        include_bytes!("../assets/icons/refresh-cw.svg"),
    ),
    (
        "app-icons/settings-2.svg",
        include_bytes!("../assets/icons/settings-2.svg"),
    ),
    (
        "app-icons/sparkles.svg",
        include_bytes!("../assets/icons/sparkles.svg"),
    ),
    (
        "app-icons/timer.svg",
        include_bytes!("../assets/icons/timer.svg"),
    ),
    (
        "app-icons/file-text.svg",
        include_bytes!("../assets/icons/file-text.svg"),
    ),
    (
        "app-icons/type.svg",
        include_bytes!("../assets/icons/type.svg"),
    ),
    (
        "app-icons/ruler.svg",
        include_bytes!("../assets/icons/ruler.svg"),
    ),
    (
        "app-icons/trash-2.svg",
        include_bytes!("../assets/icons/trash-2.svg"),
    ),
    // PR tables and status badges.
    (
        "app-icons/layers.svg",
        include_bytes!("../assets/icons/layers.svg"),
    ),
    (
        "app-icons/git-merge.svg",
        include_bytes!("../assets/icons/git-merge.svg"),
    ),
    (
        "app-icons/folder-git-2.svg",
        include_bytes!("../assets/icons/folder-git-2.svg"),
    ),
    (
        "app-icons/users.svg",
        include_bytes!("../assets/icons/users.svg"),
    ),
    (
        "app-icons/pen-line.svg",
        include_bytes!("../assets/icons/pen-line.svg"),
    ),
    (
        "app-icons/arrow-up-down.svg",
        include_bytes!("../assets/icons/arrow-up-down.svg"),
    ),
    (
        "app-icons/chevrons-left.svg",
        include_bytes!("../assets/icons/chevrons-left.svg"),
    ),
    (
        "app-icons/list-ordered.svg",
        include_bytes!("../assets/icons/list-ordered.svg"),
    ),
    (
        "app-icons/file-pen.svg",
        include_bytes!("../assets/icons/file-pen.svg"),
    ),
    (
        "app-icons/circle-dot.svg",
        include_bytes!("../assets/icons/circle-dot.svg"),
    ),
    (
        "app-icons/circle.svg",
        include_bytes!("../assets/icons/circle.svg"),
    ),
    (
        "app-icons/clock.svg",
        include_bytes!("../assets/icons/clock.svg"),
    ),
    (
        "app-icons/message-square.svg",
        include_bytes!("../assets/icons/message-square.svg"),
    ),
    (
        "app-icons/circle-check-big.svg",
        include_bytes!("../assets/icons/circle-check-big.svg"),
    ),
    (
        "app-icons/circle-check.svg",
        include_bytes!("../assets/icons/circle-check.svg"),
    ),
    ("app-icons/x.svg", include_bytes!("../assets/icons/x.svg")),
    (
        "app-icons/git-branch.svg",
        include_bytes!("../assets/icons/git-branch.svg"),
    ),
    (
        "app-icons/git-commit-horizontal.svg",
        include_bytes!("../assets/icons/git-commit-horizontal.svg"),
    ),
    (
        "app-icons/tag.svg",
        include_bytes!("../assets/icons/tag.svg"),
    ),
    (
        "app-icons/user-plus.svg",
        include_bytes!("../assets/icons/user-plus.svg"),
    ),
    (
        "app-icons/download.svg",
        include_bytes!("../assets/icons/download.svg"),
    ),
    (
        "app-icons/terminal.svg",
        include_bytes!("../assets/icons/terminal.svg"),
    ),
    (
        "app-icons/compass.svg",
        include_bytes!("../assets/icons/compass.svg"),
    ),
    (
        "app-icons/keyboard.svg",
        include_bytes!("../assets/icons/keyboard.svg"),
    ),
    (
        "app-icons/monitor.svg",
        include_bytes!("../assets/icons/monitor.svg"),
    ),
    (
        "app-icons/message-square-warning.svg",
        include_bytes!("../assets/icons/message-square-warning.svg"),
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
    KeyRound,
    LogOut,
    RefreshCw,
    Settings2,
    Sparkles,
    Timer,
    FileText,
    Type,
    Ruler,
    Trash2,
    Layers,
    GitMerge,
    FolderGit2,
    Users,
    PenLine,
    ArrowUpDown,
    ChevronsLeft,
    ListOrdered,
    FilePen,
    CircleDot,
    Circle,
    Clock,
    MessageSquare,
    CircleCheckBig,
    CircleCheck,
    X,
    GitBranch,
    GitCommit,
    Tag,
    UserPlus,
    Download,
    Terminal,
    Compass,
    Keyboard,
    Monitor,
    MessageSquareWarning,
    Reply,
    Send,
    FileCode,
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        match self {
            Self::GitPullRequest => "app-icons/git-pull-request.svg".into(),
            Self::CircleAlert => "app-icons/circle-alert.svg".into(),
            Self::KeyRound => "app-icons/key-round.svg".into(),
            Self::LogOut => "app-icons/log-out.svg".into(),
            Self::RefreshCw => "app-icons/refresh-cw.svg".into(),
            Self::Settings2 => "app-icons/settings-2.svg".into(),
            Self::Sparkles => "app-icons/sparkles.svg".into(),
            Self::Timer => "app-icons/timer.svg".into(),
            Self::FileText => "app-icons/file-text.svg".into(),
            Self::Type => "app-icons/type.svg".into(),
            Self::Ruler => "app-icons/ruler.svg".into(),
            Self::Trash2 => "app-icons/trash-2.svg".into(),
            Self::Layers => "app-icons/layers.svg".into(),
            Self::GitMerge => "app-icons/git-merge.svg".into(),
            Self::FolderGit2 => "app-icons/folder-git-2.svg".into(),
            Self::Users => "app-icons/users.svg".into(),
            Self::PenLine => "app-icons/pen-line.svg".into(),
            Self::ArrowUpDown => "app-icons/arrow-up-down.svg".into(),
            Self::ChevronsLeft => "app-icons/chevrons-left.svg".into(),
            Self::ListOrdered => "app-icons/list-ordered.svg".into(),
            Self::FilePen => "app-icons/file-pen.svg".into(),
            Self::CircleDot => "app-icons/circle-dot.svg".into(),
            Self::Circle => "app-icons/circle.svg".into(),
            Self::Clock => "app-icons/clock.svg".into(),
            Self::MessageSquare => "app-icons/message-square.svg".into(),
            Self::CircleCheckBig => "app-icons/circle-check-big.svg".into(),
            Self::CircleCheck => "app-icons/circle-check.svg".into(),
            Self::X => "app-icons/x.svg".into(),
            Self::GitBranch => "app-icons/git-branch.svg".into(),
            Self::GitCommit => "app-icons/git-commit-horizontal.svg".into(),
            Self::Tag => "app-icons/tag.svg".into(),
            Self::UserPlus => "app-icons/user-plus.svg".into(),
            Self::Download => "app-icons/download.svg".into(),
            Self::Terminal => "app-icons/terminal.svg".into(),
            Self::Compass => "app-icons/compass.svg".into(),
            Self::Keyboard => "app-icons/keyboard.svg".into(),
            Self::Monitor => "app-icons/monitor.svg".into(),
            Self::MessageSquareWarning => "app-icons/message-square-warning.svg".into(),
            Self::Reply => "app-icons/reply.svg".into(),
            Self::Send => "app-icons/send.svg".into(),
            Self::FileCode => "app-icons/file-code.svg".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icons_resolve_and_bundled_icons_fall_through() {
        let assets = Assets;
        for icon in [
            AppIcon::GitPullRequest,
            AppIcon::CircleAlert,
            AppIcon::KeyRound,
            AppIcon::Trash2,
        ] {
            assert!(assets.load(&icon.path()).unwrap().is_some());
        }
        assert!(assets.load("icons/eye.svg").unwrap().is_some());
    }
}
