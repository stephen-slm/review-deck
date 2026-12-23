//! The Cmd+K command palette (`frontend/src/components/layout/CommandPalette.tsx`).
//!
//! The palette lists the same sections as the web one, in the same order: Navigation,
//! Actions, Filters (list pages), PR Actions, Workspace and AI (PR detail), Theme, then
//! Pull Requests matching the query across every loaded list, and "Add repository...". Like
//! the web palette it matches by case-insensitive substring on a command's label or
//! category, and ranks PRs exact number, number prefix, title prefix, title match, then
//! most recently updated.
//!
//! # Page commands
//!
//! The web pages registered callbacks with `vimStore.registerActions`, and the palette
//! offered a command only when its callback was registered. Here a page registers a command
//! by handling its GPUI action: when the palette opens it asks the window which of the
//! [page actions](PageCommand) the focused screen handles
//! ([`Window::is_action_available`]), and running a command focuses that screen again and
//! dispatches the action to it. So a view gains a palette command by adding the matching
//! `.on_action(...)` to its element (conditionally, if the command only sometimes applies),
//! with no registration call.
//!
//! The list tables already handle `views::table::{Refresh, FocusSearch, CopySelection,
//! ToggleDrafts, ToggleStacked, ToggleApproved, HideSelected}`. The PR detail page handles
//! `detail::view::{Refresh, CopyPr, OpenInGitHub, Approve, RequestChanges, Merge,
//! AssignReviewer, AssignLabel}`. For the AI commands it handles, once they exist:
//!
//! ```ignore
//! .on_action(cx.listener(|this, _: &palette::GenerateTitle, _, cx| this.generate_title(cx)))
//! .on_action(cx.listener(|this, _: &palette::GenerateDescription, _, cx| ...))
//! .on_action(cx.listener(|this, _: &palette::GenerateReview, _, cx| ...))
//! ```
//!
//! [`bind_keys`] already binds Shift+H, Shift+D and Shift+E to them on the detail page, as
//! `useVimNavigation.ts` did, so the handlers are all the detail page adds; register them
//! only while the command applies (the web page registered `onGenerate` and
//! `onGenerateTitle` only with a local clone, `gh` and `codex`). The workspace commands and
//! Mark Ready for Review call [`PrDetail`]'s `checkout`, `open_terminal` and `mark_ready`
//! directly, as the web palette called the services directly.

use gpui::{
    Action, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyBinding, MouseButton, PathPromptOptions, ScrollHandle, SharedString,
    Subscription, Window, actions, div, img, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, IconNamed};
use review_deck_core::github::models::PullRequest;

use crate::assets::AppIcon;
use crate::detail::{PrDetail, view as detail};
use crate::prs::ListKey;
use crate::route::Route;
use crate::state::AppState;
use crate::theme::{Appearance, CODE_FONT_FAMILY, Palette};
use crate::ui::badges;
use crate::views::table;

pub const KEY_CONTEXT: &str = "CommandPalette";
/// `MAX_PR_RESULTS`.
pub const MAX_PR_RESULTS: usize = 10;
const WIDTH: f32 = 512.;

actions!(
    palette,
    [
        /// Cmd+K: open, or close when open.
        TogglePalette,
        ClosePalette,
        NextCommand,
        PreviousCommand,
        RunCommand,
        /// Shift+D on the PR detail page (`onGenerate`).
        GenerateDescription,
        /// Shift+H on the PR detail page (`onGenerateTitle`).
        GenerateTitle,
        /// Shift+E on the PR detail page (`onGenerateReview`).
        GenerateReview
    ]
);

pub fn bind_keys(cx: &mut App) {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let input = Some("CommandPalette > Input");
    let detail = Some("PrDetail && !Input");
    cx.bind_keys([
        // `$mod+k` fired even from text inputs.
        KeyBinding::new(&format!("{modifier}-k"), TogglePalette, Some("Root")),
        KeyBinding::new("escape", ClosePalette, Some(KEY_CONTEXT)),
        KeyBinding::new("escape", ClosePalette, input),
        KeyBinding::new("down", NextCommand, input),
        KeyBinding::new("up", PreviousCommand, input),
        KeyBinding::new("tab", NextCommand, input),
        KeyBinding::new("shift-tab", PreviousCommand, input),
        KeyBinding::new("enter", RunCommand, input),
        KeyBinding::new("shift-d", GenerateDescription, detail),
        KeyBinding::new("shift-h", GenerateTitle, detail),
        KeyBinding::new("shift-e", GenerateReview, detail),
    ]);
}

/// `modKey`.
fn mod_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "\u{2318}"
    } else {
        "Ctrl+"
    }
}

// ---- Commands -----------------------------------------------------------------------------------

/// What a command does when run. The palette closes first.
pub enum CommandKind {
    Navigate(Route),
    GoBack,
    /// A page action, dispatched to the focused screen.
    Dispatch(Box<dyn Action>),
    ShowShortcuts,
    /// `fetchAll(orgs, true, reviewsJustMe)`.
    ForceRefresh,
    SignOut,
    UnhideAll,
    Theme(Appearance),
    Checkout,
    OpenTerminal,
    MarkReady,
    ClosePr,
    OpenPr(String),
    AddRepo,
}

impl Clone for CommandKind {
    fn clone(&self) -> Self {
        match self {
            Self::Navigate(route) => Self::Navigate(route.clone()),
            Self::GoBack => Self::GoBack,
            Self::Dispatch(action) => Self::Dispatch(action.boxed_clone()),
            Self::ShowShortcuts => Self::ShowShortcuts,
            Self::ForceRefresh => Self::ForceRefresh,
            Self::SignOut => Self::SignOut,
            Self::UnhideAll => Self::UnhideAll,
            Self::Theme(appearance) => Self::Theme(*appearance),
            Self::Checkout => Self::Checkout,
            Self::OpenTerminal => Self::OpenTerminal,
            Self::MarkReady => Self::MarkReady,
            Self::ClosePr => Self::ClosePr,
            Self::OpenPr(node_id) => Self::OpenPr(node_id.clone()),
            Self::AddRepo => Self::AddRepo,
        }
    }
}

impl std::fmt::Debug for CommandKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dispatch(action) => write!(f, "Dispatch({})", action.name()),
            Self::Navigate(route) => write!(f, "Navigate({route:?})"),
            Self::Theme(appearance) => write!(f, "Theme({appearance:?})"),
            Self::OpenPr(node_id) => write!(f, "OpenPr({node_id})"),
            Self::GoBack => f.write_str("GoBack"),
            Self::ShowShortcuts => f.write_str("ShowShortcuts"),
            Self::ForceRefresh => f.write_str("ForceRefresh"),
            Self::SignOut => f.write_str("SignOut"),
            Self::UnhideAll => f.write_str("UnhideAll"),
            Self::Checkout => f.write_str("Checkout"),
            Self::OpenTerminal => f.write_str("OpenTerminal"),
            Self::MarkReady => f.write_str("MarkReady"),
            Self::ClosePr => f.write_str("ClosePr"),
            Self::AddRepo => f.write_str("AddRepo"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Command {
    pub id: SharedString,
    pub label: SharedString,
    /// Empty for none.
    pub shortcut: SharedString,
    pub category: &'static str,
    pub icon: SharedString,
    pub kind: CommandKind,
}

impl Command {
    fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        shortcut: impl Into<SharedString>,
        category: &'static str,
        icon: impl IconNamed,
        kind: CommandKind,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: shortcut.into(),
            category,
            icon: icon.path(),
            kind,
        }
    }
}

/// A command a screen offers by handling its action (`ActionCallbacks`). Candidates are
/// tried in order; the first one the screen handles is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageCommand {
    Refresh,
    FocusSearch,
    Copy,
    ToggleDrafts,
    ToggleStacked,
    ToggleApproved,
    Hide,
    OpenExternal,
    Approve,
    RequestChanges,
    Merge,
    AssignReviewer,
    AssignLabel,
    GenerateTitle,
    GenerateDescription,
    GenerateReview,
}

impl PageCommand {
    pub const ALL: [Self; 16] = [
        Self::Refresh,
        Self::FocusSearch,
        Self::Copy,
        Self::ToggleDrafts,
        Self::ToggleStacked,
        Self::ToggleApproved,
        Self::Hide,
        Self::OpenExternal,
        Self::Approve,
        Self::RequestChanges,
        Self::Merge,
        Self::AssignReviewer,
        Self::AssignLabel,
        Self::GenerateTitle,
        Self::GenerateDescription,
        Self::GenerateReview,
    ];

    /// The actions that provide this command, list page first.
    pub fn candidates(self) -> Vec<Box<dyn Action>> {
        match self {
            Self::Refresh => vec![Box::new(table::Refresh), Box::new(detail::Refresh)],
            Self::FocusSearch => vec![Box::new(table::FocusSearch)],
            Self::Copy => vec![Box::new(table::CopySelection), Box::new(detail::CopyPr)],
            Self::ToggleDrafts => vec![Box::new(table::ToggleDrafts)],
            Self::ToggleStacked => vec![Box::new(table::ToggleStacked)],
            Self::ToggleApproved => vec![Box::new(table::ToggleApproved)],
            Self::Hide => vec![Box::new(table::HideSelected)],
            Self::OpenExternal => vec![Box::new(detail::OpenInGitHub)],
            Self::Approve => vec![Box::new(detail::Approve)],
            Self::RequestChanges => vec![Box::new(detail::RequestChanges)],
            Self::Merge => vec![Box::new(detail::Merge)],
            Self::AssignReviewer => vec![Box::new(detail::AssignReviewer)],
            Self::AssignLabel => vec![Box::new(detail::AssignLabel)],
            Self::GenerateTitle => vec![Box::new(GenerateTitle)],
            Self::GenerateDescription => vec![Box::new(GenerateDescription)],
            Self::GenerateReview => vec![Box::new(GenerateReview)],
        }
    }
}

/// The PR shown on the detail page, for the Workspace and Mark Ready commands.
#[derive(Clone, Debug, Default)]
pub struct DetailContext {
    pub head_ref: String,
    pub is_draft: bool,
    /// `state == "OPEN"`: Close applies.
    pub is_open: bool,
    pub author: String,
    /// A tracked repo with a local path matches the PR's repo.
    pub has_local_clone: bool,
}

/// Everything `buildCommands` read.
pub struct CommandContext<'a> {
    pub route: Route,
    /// `isAuthenticated`.
    pub signed_in: bool,
    pub viewer_login: String,
    pub appearance: Appearance,
    pub hidden_count: usize,
    /// The detail page's PR, when it is loaded (`findPRByNodeId`).
    pub detail: Option<DetailContext>,
    /// On a list: the selected PRs (or the cursor row) that are the viewer's open drafts.
    pub ready_drafts: usize,
    /// On a list: the selected PRs (or the cursor row) the row's merge button would merge.
    pub mergeable: usize,
    /// The action the focused screen handles for a page command, if any.
    pub page_action: &'a dyn Fn(PageCommand) -> Option<Box<dyn Action>>,
}

pub const NAVIGATION: &str = "Navigation";
pub const ACTIONS: &str = "Actions";
pub const FILTERS: &str = "Filters";
pub const PR_ACTIONS: &str = "PR Actions";
pub const WORKSPACE: &str = "Workspace";
pub const AI: &str = "AI";
pub const THEME: &str = "Theme";

/// `buildCommands`: every command available on the current page, in display order.
pub fn build_commands(ctx: &CommandContext) -> Vec<Command> {
    let mut cmds = Vec::new();
    let m = mod_key();
    let on_detail = matches!(ctx.route, Route::Detail { .. });
    let on_list = matches!(ctx.route, Route::MyPrs | Route::Reviews | Route::Flagged);
    let page = |command: PageCommand| (ctx.page_action)(command).map(CommandKind::Dispatch);

    // ---- Navigation ----
    // `/settings` redirects to `/global-settings`, so both settings commands open Settings.
    let nav = [
        ("Go to My PRs", Route::MyPrs, "/my-prs", format!("{m}1")),
        (
            "Go to Reviews",
            Route::Reviews,
            "/review-requests",
            format!("{m}2"),
        ),
        (
            "Go to Flagged PRs",
            Route::Flagged,
            "/flagged",
            format!("{m}3"),
        ),
        (
            "Go to Repo Settings",
            Route::Settings,
            "/settings",
            format!("{m}4"),
        ),
        (
            "Go to Global Settings",
            Route::Settings,
            "/global-settings",
            String::new(),
        ),
    ];
    for (label, route, path, shortcut) in nav {
        cmds.push(Command::new(
            format!("nav:{path}"),
            label,
            shortcut,
            NAVIGATION,
            AppIcon::Compass,
            CommandKind::Navigate(route),
        ));
    }
    cmds.push(Command::new(
        "nav:back",
        "Go Back",
        "Backspace",
        NAVIGATION,
        IconName::ArrowLeft,
        CommandKind::GoBack,
    ));

    // ---- Global actions ----
    // Which page commands exist is up to the screen's handlers: the Flagged table handles
    // no Refresh, and only Reviews handles Hide and Toggle Approved, as `PRTable` got
    // `onRefresh`, `onHide` and `onToggleApproved` only there.
    if let Some(kind) = page(PageCommand::Refresh) {
        cmds.push(Command::new(
            "action:refresh",
            "Refresh",
            "R",
            ACTIONS,
            AppIcon::RefreshCw,
            kind,
        ));
    }
    if let Some(kind) = page(PageCommand::FocusSearch) {
        cmds.push(Command::new(
            "action:focus-search",
            "Focus Search / Filter",
            "/",
            ACTIONS,
            IconName::Search,
            kind,
        ));
    }
    cmds.push(Command::new(
        "action:show-shortcuts",
        "Show Keyboard Shortcuts",
        "?",
        ACTIONS,
        AppIcon::Keyboard,
        CommandKind::ShowShortcuts,
    ));
    if ctx.signed_in {
        cmds.push(Command::new(
            "action:force-refresh",
            "Force Refresh All Data",
            "",
            ACTIONS,
            AppIcon::RefreshCw,
            CommandKind::ForceRefresh,
        ));
    }
    if let Some(kind) = page(PageCommand::Copy) {
        cmds.push(Command::new(
            "action:copy",
            "Copy PR to Clipboard",
            "c",
            ACTIONS,
            IconName::Copy,
            kind,
        ));
    }
    if ctx.signed_in {
        cmds.push(Command::new(
            "action:sign-out",
            "Sign Out",
            "",
            ACTIONS,
            AppIcon::LogOut,
            CommandKind::SignOut,
        ));
    }

    // ---- Filter toggles (list pages only) ----
    if on_list {
        if let Some(kind) = page(PageCommand::ToggleDrafts) {
            cmds.push(Command::new(
                "filter:drafts",
                "Toggle Draft PRs",
                "t",
                FILTERS,
                AppIcon::PenLine,
                kind,
            ));
        }
        if let Some(kind) = page(PageCommand::ToggleStacked) {
            cmds.push(Command::new(
                "filter:stacked",
                "Toggle Stacked PRs",
                "s",
                FILTERS,
                AppIcon::Layers,
                kind,
            ));
        }
        if let Some(kind) = page(PageCommand::ToggleApproved) {
            cmds.push(Command::new(
                "filter:approved",
                "Toggle Approved by Me",
                "f",
                FILTERS,
                AppIcon::CircleCheck,
                kind,
            ));
        }
        if let Some(kind) = page(PageCommand::Hide) {
            cmds.push(Command::new(
                "filter:hide",
                "Hide Selected PR",
                "x",
                FILTERS,
                AppIcon::X,
                kind,
            ));
        }
        if ctx.ready_drafts > 0 {
            let plural = if ctx.ready_drafts == 1 { "" } else { "s" };
            cmds.push(Command::new(
                "pr:mark-selected-ready",
                format!("Mark {} Draft{plural} Ready for Review", ctx.ready_drafts),
                "",
                PR_ACTIONS,
                AppIcon::CircleDot,
                CommandKind::Dispatch(Box::new(table::MarkSelectedReady)),
            ));
        }
        if ctx.mergeable > 0 {
            let plural = if ctx.mergeable == 1 { "" } else { "s" };
            cmds.push(Command::new(
                "pr:merge-selected",
                format!("Squash and Merge {} PR{plural}", ctx.mergeable),
                "",
                PR_ACTIONS,
                AppIcon::GitMerge,
                CommandKind::Dispatch(Box::new(table::MergeSelected)),
            ));
        }
        if ctx.hidden_count > 0 {
            cmds.push(Command::new(
                "filter:unhide-all",
                format!("Unhide All PRs ({} hidden)", ctx.hidden_count),
                "",
                FILTERS,
                IconName::EyeOff,
                CommandKind::UnhideAll,
            ));
        }
    }

    // ---- PR detail ----
    if on_detail {
        let pr_items: [(&str, &str, SharedString, PageCommand); 6] = [
            (
                "Open in GitHub",
                "o",
                IconName::ExternalLink.path(),
                PageCommand::OpenExternal,
            ),
            (
                "Approve PR",
                "A",
                AppIcon::CircleCheckBig.path(),
                PageCommand::Approve,
            ),
            (
                "Request Changes",
                "d",
                AppIcon::MessageSquareWarning.path(),
                PageCommand::RequestChanges,
            ),
            (
                "Merge PR",
                "m",
                AppIcon::GitMerge.path(),
                PageCommand::Merge,
            ),
            (
                "Assign Reviewer",
                "a",
                AppIcon::UserPlus.path(),
                PageCommand::AssignReviewer,
            ),
            (
                "Assign Label",
                "b",
                AppIcon::Tag.path(),
                PageCommand::AssignLabel,
            ),
        ];
        for (label, shortcut, icon, command) in pr_items {
            if let Some(kind) = page(command) {
                cmds.push(Command {
                    id: format!("pr:{label}").into(),
                    label: label.into(),
                    shortcut: shortcut.into(),
                    category: PR_ACTIONS,
                    icon,
                    kind,
                });
            }
        }

        if let Some(pr) = &ctx.detail {
            if pr.has_local_clone {
                cmds.push(Command::new(
                    "workspace:checkout",
                    format!("Checkout Branch: {}", pr.head_ref),
                    "",
                    WORKSPACE,
                    AppIcon::GitBranch,
                    CommandKind::Checkout,
                ));
                cmds.push(Command::new(
                    "workspace:terminal",
                    "Open Terminal in Repo",
                    "",
                    WORKSPACE,
                    AppIcon::Terminal,
                    CommandKind::OpenTerminal,
                ));
            }
            if pr.is_draft && !ctx.viewer_login.is_empty() && pr.author == ctx.viewer_login {
                cmds.push(Command::new(
                    "pr:mark-ready",
                    "Mark Ready for Review",
                    "",
                    PR_ACTIONS,
                    AppIcon::CircleDot,
                    CommandKind::MarkReady,
                ));
            }
            if pr.is_open {
                cmds.push(Command::new(
                    "pr:close",
                    "Close Pull Request",
                    "",
                    PR_ACTIONS,
                    AppIcon::X,
                    CommandKind::ClosePr,
                ));
            }
        }

        let ai_items: [(&str, &str, AppIcon, PageCommand); 3] = [
            (
                "Generate AI Title",
                "H",
                AppIcon::Type,
                PageCommand::GenerateTitle,
            ),
            (
                "Generate AI Description",
                "D",
                AppIcon::FileText,
                PageCommand::GenerateDescription,
            ),
            (
                "Generate AI Review",
                "E",
                AppIcon::Sparkles,
                PageCommand::GenerateReview,
            ),
        ];
        for (label, shortcut, icon, command) in ai_items {
            if let Some(kind) = page(command) {
                cmds.push(Command::new(
                    format!("ai:{label}"),
                    label,
                    shortcut,
                    AI,
                    icon,
                    kind,
                ));
            }
        }
    }

    // ---- Theme ----
    // The web app had light, dark and system; Ayu is the native app's extra theme.
    let themes: [(&str, Appearance, SharedString); 4] = [
        (
            "Switch to Light Theme",
            Appearance::Light,
            IconName::Sun.path(),
        ),
        (
            "Switch to Dark Theme",
            Appearance::Nord,
            IconName::Moon.path(),
        ),
        (
            "Switch to System Theme",
            Appearance::System,
            AppIcon::Monitor.path(),
        ),
        (
            "Switch to Ayu Theme",
            Appearance::Ayu,
            IconName::Palette.path(),
        ),
    ];
    for (label, appearance, icon) in themes {
        if appearance != ctx.appearance {
            cmds.push(Command {
                id: format!("theme:{}", appearance.setting_value()).into(),
                label: label.into(),
                shortcut: SharedString::default(),
                category: THEME,
                icon,
                kind: CommandKind::Theme(appearance),
            });
        }
    }

    cmds
}

/// The palette query as the web app normalised it: lower-cased and trimmed.
fn normalize(query: &str) -> String {
    query.to_lowercase().trim().to_owned()
}

/// `filteredCommands`: commands whose label or category contains the query.
pub fn filter_commands<'a>(commands: &'a [Command], query: &str) -> Vec<&'a Command> {
    let q = normalize(query);
    commands
        .iter()
        .filter(|cmd| {
            q.is_empty()
                || cmd.label.to_lowercase().contains(&q)
                || cmd.category.to_lowercase().contains(&q)
        })
        .collect()
}

/// `groupByCategory`: groups in order of first appearance.
pub fn group_by_category<'a>(commands: &[&'a Command]) -> Vec<(&'static str, Vec<&'a Command>)> {
    let mut groups: Vec<(&'static str, Vec<&'a Command>)> = Vec::new();
    for cmd in commands {
        match groups
            .iter_mut()
            .find(|(category, _)| *category == cmd.category)
        {
            Some((_, items)) => items.push(cmd),
            None => groups.push((cmd.category, vec![cmd])),
        }
    }
    groups
}

/// `collectAllPRs`: every loaded PR once, in store order.
pub fn collect_prs<'a>(prs: impl Iterator<Item = &'a PullRequest>) -> Vec<&'a PullRequest> {
    let mut seen = std::collections::HashSet::new();
    prs.filter(|pr| seen.insert(pr.node_id.as_str())).collect()
}

/// `filteredPRs`: up to [`MAX_PR_RESULTS`] PRs matching the query by number, title, author,
/// branch, repo or label, best first. An empty query matches nothing.
pub fn search_prs<'a>(prs: &[&'a PullRequest], query: &str) -> Vec<&'a PullRequest> {
    let q = normalize(query);
    if q.is_empty() {
        return Vec::new();
    }
    let num_query = q.strip_prefix('#').unwrap_or(&q);
    let numeric = !num_query.is_empty() && num_query.bytes().all(|b| b.is_ascii_digit());

    let mut matches: Vec<&PullRequest> = prs
        .iter()
        .copied()
        .filter(|pr| {
            (numeric && pr.number.to_string().contains(num_query))
                || pr.title.to_lowercase().contains(&q)
                || pr.author.to_lowercase().contains(&q)
                || pr.head_ref.to_lowercase().contains(&q)
                || format!("{}/{}", pr.repo_owner, pr.repo_name)
                    .to_lowercase()
                    .contains(&q)
                || pr.repo_name.to_lowercase().contains(&q)
                || pr.labels.iter().any(|l| l.name.to_lowercase().contains(&q))
        })
        .collect();

    // Exact number, number prefix, title prefix, title match, then most recently updated.
    // `Reverse`, so `true` and newer sort first.
    matches.sort_by_cached_key(|pr| {
        let number = pr.number.to_string();
        let title = pr.title.to_lowercase();
        std::cmp::Reverse((
            numeric && number == num_query,
            numeric && number.starts_with(num_query),
            title.starts_with(&q),
            title.contains(&q),
            pr.updated_at.0,
        ))
    });
    matches.truncate(MAX_PR_RESULTS);
    matches
}

// ---- Palette view -------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum PaletteEvent {
    Dismiss,
    Run(CommandKind),
}

/// A selectable row (`SelectableItem`).
#[derive(Clone, Debug)]
pub enum PaletteItem {
    Command(Command),
    Pr(Box<PullRequest>),
    AddRepo,
}

pub struct CommandPalette {
    state: Entity<AppState>,
    input: Entity<InputState>,
    focus: FocusHandle,
    commands: Vec<Command>,
    /// Command groups for the current query.
    groups: Vec<(&'static str, Vec<Command>)>,
    prs: Vec<PullRequest>,
    highlighted: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl Focusable for CommandPalette {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CommandPalette {
    pub fn new(
        state: Entity<AppState>,
        commands: Vec<Command>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Type a command or search PRs..."));
        input.update(cx, |input, cx| input.focus(window, cx));
        let subscriptions = vec![cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.highlighted = 0;
                this.recompute(cx);
                cx.notify();
            }
        })];
        let mut palette = Self {
            state,
            input,
            focus: cx.focus_handle(),
            commands,
            groups: Vec::new(),
            prs: Vec::new(),
            highlighted: 0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        palette.recompute(cx);
        palette
    }

    pub fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    pub fn query(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Replaces the query, as typing it would.
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(query.to_owned(), window, cx)
        });
        self.highlighted = 0;
        self.recompute(cx);
        cx.notify();
    }

    pub fn highlighted(&self) -> usize {
        self.highlighted
    }

    /// The selectable rows in display order: commands, PRs, then Add repository.
    pub fn items(&self) -> Vec<PaletteItem> {
        self.groups
            .iter()
            .flat_map(|(_, items)| items.iter().cloned().map(PaletteItem::Command))
            .chain(
                self.prs
                    .iter()
                    .map(|pr| PaletteItem::Pr(Box::new(pr.clone()))),
            )
            .chain(std::iter::once(PaletteItem::AddRepo))
            .collect()
    }

    fn total(&self) -> usize {
        self.groups
            .iter()
            .map(|(_, items)| items.len())
            .sum::<usize>()
            + self.prs.len()
            + 1
    }

    fn recompute(&mut self, cx: &App) {
        let query = self.query(cx);
        let filtered = filter_commands(&self.commands, &query);
        self.groups = group_by_category(&filtered)
            .into_iter()
            .map(|(category, items)| (category, items.into_iter().cloned().collect()))
            .collect();
        let state = self.state.read(cx);
        let all = collect_prs(state.loaded_prs());
        self.prs = search_prs(&all, &query).into_iter().cloned().collect();
        self.highlighted = self.highlighted.min(self.total().saturating_sub(1));
    }

    fn move_highlight(&mut self, forward: bool, cx: &mut Context<Self>) {
        let total = self.total();
        self.highlighted = if forward {
            (self.highlighted + 1) % total
        } else {
            (self.highlighted + total - 1) % total
        };
        self.scroll
            .scroll_to_item(self.child_index(self.highlighted));
        cx.notify();
    }

    /// The list child that renders selectable row `index` (group headings are children too).
    fn child_index(&self, index: usize) -> usize {
        let mut child = 0;
        let mut row = 0;
        for (_, items) in &self.groups {
            child += 1;
            if index < row + items.len() {
                return child + index - row;
            }
            child += items.len();
            row += items.len();
        }
        if !self.prs.is_empty() {
            child += 1;
            if index < row + self.prs.len() {
                return child + index - row;
            }
            child += self.prs.len();
        }
        child
    }

    pub fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(kind) = self.kind_at(index) {
            cx.emit(PaletteEvent::Run(kind));
        }
    }

    /// What selectable row `index` runs.
    fn kind_at(&self, index: usize) -> Option<CommandKind> {
        let mut commands = self.groups.iter().flat_map(|(_, items)| items);
        let count = self.total() - self.prs.len() - 1;
        if index < count {
            return commands.nth(index).map(|cmd| cmd.kind.clone());
        }
        match self.prs.get(index - count) {
            Some(pr) => Some(CommandKind::OpenPr(pr.node_id.clone())),
            None => (index == self.total() - 1).then_some(CommandKind::AddRepo),
        }
    }

    fn render_row(
        &self,
        index: usize,
        p: Palette,
        content: impl FnOnce(bool) -> gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let highlighted = index == self.highlighted;
        div()
            .id(("palette-item", index))
            .debug_selector(move || format!("palette-item-{index}"))
            .mx_1()
            .flex()
            .items_center()
            .gap_3()
            .rounded_md()
            .px_3()
            .py_2()
            .border_1()
            .cursor_pointer()
            .map(|el| {
                if highlighted {
                    el.bg(p.accent.opacity(0.05))
                        .border_color(p.accent.opacity(0.4))
                } else {
                    el.border_color(gpui::transparent_black())
                        .hover(move |s| s.bg(p.raised.opacity(0.5)))
                }
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.highlighted != index {
                    this.highlighted = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select(index, cx)))
            .child(content(highlighted))
    }
}

fn kbd(text: impl Into<SharedString>, p: Palette) -> gpui::Div {
    div()
        .flex_shrink_0()
        .rounded_sm()
        .border_1()
        .border_color(p.border)
        .bg(p.raised)
        .px(px(6.))
        .py(px(1.))
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(10.))
        .text_color(p.muted)
        .child(text.into())
}

fn heading(text: &'static str, p: Palette) -> gpui::Div {
    div()
        .px_4()
        .pt_2()
        .pb_1()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.muted)
        .child(text.to_uppercase())
}

impl Render for CommandPalette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let viewport = window.viewport_size().height;
        let mut children: Vec<gpui::AnyElement> = Vec::new();
        let mut index = 0;

        for (category, items) in &self.groups {
            children.push(heading(category, p).into_any_element());
            for cmd in items {
                let (icon, label, shortcut) =
                    (cmd.icon.clone(), cmd.label.clone(), cmd.shortcut.clone());
                let row = self.render_row(
                    index,
                    p,
                    |highlighted| {
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_3()
                            .child(
                                Icon::default()
                                    .path(icon)
                                    .size_4()
                                    .flex_shrink_0()
                                    .text_color(if highlighted { p.accent } else { p.muted }),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .when(!shortcut.is_empty(), |el| el.child(kbd(shortcut, p)))
                            .into_any_element()
                    },
                    cx,
                );
                children.push(row.into_any_element());
                index += 1;
            }
        }

        if !self.prs.is_empty() {
            children.push(heading("Pull Requests", p).into_any_element());
            for pr in &self.prs {
                let state_badge =
                    badges::state_badge(&pr.state, pr.is_draft, pr.is_in_merge_queue, cx);
                let row = self.render_row(
                    index,
                    p,
                    |highlighted| {
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_3()
                            .child(
                                Icon::default()
                                    .path(AppIcon::GitPullRequest.path())
                                    .size_4()
                                    .flex_shrink_0()
                                    .text_color(if highlighted { p.accent } else { p.muted }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(pr.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .text_size(px(12.))
                                            .text_color(p.muted)
                                            .child(format!("{}/{}", pr.repo_owner, pr.repo_name))
                                            .child(
                                                div()
                                                    .font_family(CODE_FONT_FAMILY)
                                                    .child(format!("#{}", pr.number)),
                                            )
                                            .when(!pr.author_avatar.is_empty(), |el| {
                                                el.child(
                                                    img(SharedString::from(
                                                        pr.author_avatar.clone(),
                                                    ))
                                                    .size(px(12.))
                                                    .rounded_full(),
                                                )
                                            })
                                            .child(pr.author.clone()),
                                    ),
                            )
                            .child(state_badge)
                            .into_any_element()
                    },
                    cx,
                );
                children.push(row.into_any_element());
                index += 1;
            }
        }

        let add_repo = self.render_row(
            index,
            p,
            |highlighted| {
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap_3()
                    .text_color(if highlighted { p.text } else { p.muted })
                    .child(
                        Icon::new(IconName::Plus)
                            .size_4()
                            .flex_shrink_0()
                            .when(highlighted, |icon| icon.text_color(p.accent)),
                    )
                    .child(div().flex_1().child("Add repository..."))
                    .into_any_element()
            },
            cx,
        );
        children.push(
            div()
                .border_t_1()
                .border_color(p.border)
                .py_1()
                .child(add_repo)
                .into_any_element(),
        );

        let footer_hint = |keys: Vec<&'static str>, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .children(keys.into_iter().map(|k| kbd(k, p)))
                .child(label)
        };

        div()
            .id("command-palette")
            .debug_selector(|| "command-palette".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &ClosePalette, _, cx| cx.emit(PaletteEvent::Dismiss)))
            .on_action(cx.listener(|this, _: &NextCommand, _, cx| this.move_highlight(true, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousCommand, _, cx| this.move_highlight(false, cx)),
            )
            .on_action(cx.listener(|this, _: &RunCommand, _, cx| {
                let index = this.highlighted;
                this.select(index, cx);
            }))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .bg(gpui::black().opacity(0.5))
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismiss)),
            )
            .child(
                div()
                    .id("command-palette-panel")
                    .mt(viewport * 0.18)
                    .w(px(WIDTH))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded_xl()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.panel)
                    .shadow_2xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .border_b_1()
                            .border_color(p.border)
                            .px_4()
                            .py(px(6.))
                            .child(
                                Icon::new(IconName::Search)
                                    .size_4()
                                    .flex_shrink_0()
                                    .text_color(p.muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.input).appearance(false)),
                            )
                            .child(kbd(format!("{}K", mod_key()), p)),
                    )
                    .child(
                        div()
                            .id("palette-list")
                            .max_h(viewport * 0.4)
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .py_1()
                            .text_size(px(13.))
                            .text_color(p.text)
                            .children(children),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_3()
                            .border_t_1()
                            .border_color(p.border)
                            .px_4()
                            .py_2()
                            .text_size(px(11.))
                            .text_color(p.muted)
                            .child(footer_hint(vec!["\u{2191}", "\u{2193}"], "navigate"))
                            .child(footer_hint(vec!["\u{21B5}"], "select"))
                            .child(footer_hint(vec!["esc"], "close")),
                    ),
            )
    }
}

// ---- Running commands ---------------------------------------------------------------------------

/// The commands for the current screen. `page_action` reports which page actions the
/// focused screen handles; `detail` is the open PR detail page.
pub fn commands_for(
    state: &AppState,
    detail: Option<&Entity<PrDetail>>,
    ready_drafts: usize,
    mergeable: usize,
    page_action: &dyn Fn(PageCommand) -> Option<Box<dyn Action>>,
    cx: &App,
) -> Vec<Command> {
    let route = state.route().clone();
    let viewer_login = state.viewer_login().to_owned();
    let detail = match &route {
        // Hidden until the page has its PR; the page knows the tracked clone.
        Route::Detail { .. } => detail.and_then(|d| {
            let d = d.read(cx);
            d.pull_request().map(|pr| DetailContext {
                has_local_clone: d.local_path().is_some(),
                head_ref: pr.head_ref.clone(),
                is_draft: pr.is_draft,
                is_open: pr.state == "OPEN",
                author: pr.author.clone(),
            })
        }),
        _ => None,
    };
    build_commands(&CommandContext {
        route,
        signed_in: state.viewer.is_some(),
        viewer_login,
        appearance: state.appearance,
        hidden_count: state.prs.settings.hidden.len(),
        detail,
        ready_drafts,
        mergeable,
        page_action,
    })
}

/// For each page command, the first candidate action the focused element handles.
pub fn available_page_actions(
    window: &mut Window,
    cx: &mut App,
) -> std::collections::HashMap<PageCommand, Box<dyn Action>> {
    PageCommand::ALL
        .into_iter()
        .filter_map(|command| {
            command
                .candidates()
                .into_iter()
                .find(|action| window.is_action_available(action.as_ref(), cx))
                .map(|action| (command, action))
        })
        .collect()
}

/// Runs everything but [`CommandKind::Dispatch`] and [`CommandKind::ShowShortcuts`], which
/// the root view handles since they need the focused screen and its overlays.
pub fn run(
    kind: CommandKind,
    state: &Entity<AppState>,
    detail: Option<&Entity<PrDetail>>,
    cx: &mut App,
) {
    match kind {
        CommandKind::Navigate(route) => state.update(cx, |s, cx| s.navigate(route, cx)),
        CommandKind::OpenPr(node_id) => {
            state.update(cx, |s, cx| s.navigate(Route::Detail { node_id }, cx))
        }
        CommandKind::GoBack => {
            state.update(cx, |s, cx| {
                s.go_back(cx);
            });
        }
        CommandKind::ForceRefresh => state.update(cx, |s, cx| s.force_refresh_all(cx)),
        CommandKind::SignOut => state.update(cx, |s, cx| {
            s.logout(cx);
            s.navigate(Route::Settings, cx);
        }),
        CommandKind::UnhideAll => state.update(cx, |s, cx| s.clear_all_hidden_prs(cx)),
        CommandKind::Theme(appearance) => {
            state.update(cx, |s, cx| s.set_appearance(appearance, cx))
        }
        CommandKind::Checkout => {
            if let Some(detail) = detail {
                detail.update(cx, |d, cx| d.checkout_from_palette(cx));
            }
        }
        CommandKind::OpenTerminal => {
            if let Some(detail) = detail {
                detail.update(cx, |d, cx| d.open_terminal_from_palette(cx));
            }
        }
        CommandKind::MarkReady => {
            if let Some(detail) = detail {
                detail.update(cx, |d, cx| d.mark_ready_from_palette(cx));
            }
        }
        CommandKind::ClosePr => {
            if let Some(detail) = detail {
                detail.update(cx, |d, cx| d.close_pr_from_palette(cx));
            }
        }
        CommandKind::AddRepo => add_repo(state.clone(), cx),
        CommandKind::Dispatch(_) | CommandKind::ShowShortcuts => {}
    }
}

/// `repoStore.addRepo`: pick a folder and track it. Cancelling does nothing.
fn add_repo(state: Entity<AppState>, cx: &mut App) {
    let Some(core) = state.read(cx).core.clone() else {
        return;
    };
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Select a Git repository".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = paths.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let result = cx
            .background_spawn(async move {
                core.repos()
                    .add_repo_from_path(&path.to_string_lossy())
                    .map_err(|e| e.to_string())
            })
            .await;
        // `repoStore.addRepo` kept a failure in the store's `error`, which nothing showed.
        if let Err(error) = result {
            eprintln!("review-deck: add repository: {error}");
        }
    })
    .detach();
}

impl AppState {
    /// `fetchAll(orgs, true, reviewsJustMe)`: reload every list from page 1.
    pub fn force_refresh_all(&mut self, cx: &mut Context<Self>) {
        self.clear_list_error(cx);
        let just_me = self.prs.settings.reviews_just_me;
        self.refresh_list(ListKey::MyPrs, cx);
        self.refresh_list(ListKey::reviews(just_me), cx);
        if !just_me {
            self.refresh_list(ListKey::ReviewedByMe, cx);
        }
        self.refresh_list(ListKey::MyRecentMerged, cx);
    }

    /// `clearAllHiddenPRs`.
    pub fn clear_all_hidden_prs(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = &self.core
            && let Err(error) = core.settings().clear_all_hidden_prs()
        {
            self.prs.error = Some(error.to_string());
        }
        self.prs.settings.hidden.clear();
        let badges = self.prs.badges(self.viewer_login());
        self.set_badges(badges, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
