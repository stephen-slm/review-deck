//! Global settings, as `frontend/src/pages/GlobalSettingsPage.tsx`: General (account,
//! appearance, notifications, pull requests, size thresholds), AI (prompts, review
//! timeout, Codex profile), Advanced (cache, refresh and poll intervals) and Tracking
//! (orgs, teams, priorities, repositories and flag rules; see [`tracking`]).
//!
//! Values load when the screen opens and each change is stored at once, as the web
//! page's `onChange` handlers did. The AI review timeout is stored on blur or Enter.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, IntoElement,
    KeyBinding, ScrollHandle, SharedString, Subscription, Task, Window, actions, div, img,
    linear_color_stop, linear_gradient, prelude::*, px, rgb,
};
use gpui_component::input::{
    Input, InputEvent, InputState, NumberInput, NumberInputEvent, StepAction,
};
use gpui_component::switch::Switch;
use gpui_component::{Icon, IconName, IconNamed, Sizable};
use review_deck_core::services::{Core, PrSizeLabel, PrSizeThresholds};

use crate::assets::AppIcon;
use crate::debug_log::LogLevel;
use crate::state::AppState;
use crate::theme::{self, ActiveTheme, Appearance, CODE_FONT_FAMILY, ColorTheme, Palette};
use crate::ui::pr_size::badge_colors;
use crate::views::token_form::TokenForm;
use crate::views::{TEXT_2XL, TEXT_SM, TEXT_XS, card, code, help, row_label, section_header};

mod tracking;
pub use tracking::{OrgTracking, PriorityKind, Tracking, TrackingSettings};

const KEY_CONTEXT: &str = "Settings";
const SCROLL_STEP: f32 = 150.;

actions!(
    settings,
    [
        NextTab,
        PrevTab,
        GeneralTab,
        AiTab,
        AdvancedTab,
        TrackingTab,
        ScrollDown,
        ScrollUp
    ]
);

/// The page's vim keys: `h`/`l` and `1`-`4` switch tabs, `j`/`k` and `J`/`K` scroll.
pub fn bind_keys(cx: &mut App) {
    let context = Some("Settings && !Input");
    cx.bind_keys([
        KeyBinding::new("l", NextTab, context),
        KeyBinding::new("h", PrevTab, context),
        KeyBinding::new("1", GeneralTab, context),
        KeyBinding::new("2", AiTab, context),
        KeyBinding::new("3", AdvancedTab, context),
        KeyBinding::new("4", TrackingTab, context),
        KeyBinding::new("j", ScrollDown, context),
        KeyBinding::new("k", ScrollUp, context),
        KeyBinding::new("shift-j", ScrollDown, context),
        KeyBinding::new("shift-k", ScrollUp, context),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Ai,
    Advanced,
    Tracking,
}

impl SettingsTab {
    pub const ALL: [Self; 4] = [Self::General, Self::Ai, Self::Advanced, Self::Tracking];

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Ai => "AI",
            Self::Advanced => "Advanced",
            Self::Tracking => "Tracking",
        }
    }

    fn icon(self) -> SharedString {
        match self {
            Self::General => AppIcon::Settings2.path(),
            Self::Ai => AppIcon::Sparkles.path(),
            Self::Advanced => AppIcon::Timer.path(),
            Self::Tracking => AppIcon::Users.path(),
        }
    }

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|t| *t == self)
            .unwrap_or_default()
    }
}

/// The editable PR size buckets; XXL is everything from the XL threshold up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeBucket {
    Xs,
    S,
    M,
    L,
    Xl,
}

impl SizeBucket {
    pub const ALL: [Self; 5] = [Self::Xs, Self::S, Self::M, Self::L, Self::Xl];

    fn label(self) -> PrSizeLabel {
        match self {
            Self::Xs => PrSizeLabel::Xs,
            Self::S => PrSizeLabel::S,
            Self::M => PrSizeLabel::M,
            Self::L => PrSizeLabel::L,
            Self::Xl => PrSizeLabel::Xl,
        }
    }

    pub fn get(self, t: &PrSizeThresholds) -> i64 {
        match self {
            Self::Xs => t.xs,
            Self::S => t.s,
            Self::M => t.m,
            Self::L => t.l,
            Self::Xl => t.xl,
        }
    }

    fn set(self, t: &mut PrSizeThresholds, value: i64) {
        match self {
            Self::Xs => t.xs = value,
            Self::S => t.s = value,
            Self::M => t.m = value,
            Self::L => t.l = value,
            Self::Xl => t.xl = value,
        }
    }
}

/// A numeric setting and its input's bounds (the HTML `min`/`max`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberSetting {
    PageSize,
    Threshold(SizeBucket),
    AiReviewTimeout,
    CacheTtl,
    PrRefreshInterval,
    PollInterval,
}

impl NumberSetting {
    fn bounds(self) -> (i64, i64) {
        match self {
            Self::PageSize => (5, 100),
            Self::Threshold(_) => (1, i64::MAX),
            Self::AiReviewTimeout | Self::CacheTtl | Self::PollInterval => (1, 60),
            Self::PrRefreshInterval => (10, 300),
        }
    }

    /// The timeout is an uncontrolled input stored on blur; the rest store every change.
    fn stores_on_change(self) -> bool {
        self != Self::AiReviewTimeout
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Review,
    Description,
    Title,
}

impl PromptKind {
    pub const ALL: [Self; 3] = [Self::Review, Self::Description, Self::Title];

    fn rows(self) -> usize {
        match self {
            Self::Review => 10,
            Self::Description => 8,
            Self::Title => 6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Review => "Review prompt",
            Self::Description => "Description prompt",
            Self::Title => "Title prompt",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Review => {
                "Leave empty to use the default prompt. The prompt instructs the AI how to review PR diffs."
            }
            Self::Description => {
                "Leave empty to use the default prompt. The prompt instructs the AI how to write PR descriptions."
            }
            Self::Title => {
                "Leave empty to use the default prompt. The prompt instructs the AI how to generate PR titles."
            }
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Review => {
                "Leave empty to use the built-in default prompt. Changes apply to the next review."
            }
            Self::Description => {
                "Leave empty to use the built-in default prompt. Changes apply to the next description generation."
            }
            Self::Title => {
                "Leave empty to use the built-in default prompt. Changes apply to the next title generation."
            }
        }
    }

    fn stored(self, core: &Core) -> String {
        let settings = core.settings();
        match self {
            Self::Review => settings.ai_review_prompt(),
            Self::Description => settings.ai_description_prompt(),
            Self::Title => settings.ai_title_prompt(),
        }
    }

    fn store(self, core: &Core, prompt: &str) -> review_deck_core::Result<()> {
        let settings = core.settings();
        match self {
            Self::Review => settings.set_ai_review_prompt(prompt),
            Self::Description => settings.set_ai_description_prompt(prompt),
            Self::Title => settings.set_ai_title_prompt(prompt),
        }
    }
}

struct NumberField {
    setting: NumberSetting,
    input: Entity<InputState>,
    /// The stored value.
    value: i64,
}

/// How long typing must pause before a prompt is written.
pub const PROMPT_DEBOUNCE: Duration = Duration::from_millis(300);

struct PromptField {
    kind: PromptKind,
    input: Entity<InputState>,
    /// Text typed since the last write.
    unsaved: Option<String>,
    /// The debounce timer; dropping it cancels the write.
    debounce: Option<Task<()>>,
    /// Numbers writes so a slow older write never lands after a newer one.
    writes: Arc<Mutex<WriteOrder>>,
}

#[derive(Default)]
struct WriteOrder {
    issued: u64,
    written: u64,
}

/// A theme card: the appearance, its title and description, and its swatch.
struct ThemeOption {
    appearance: Appearance,
    label: &'static str,
    description: &'static str,
}

const THEME_OPTIONS: [ThemeOption; 4] = [
    ThemeOption {
        appearance: Appearance::System,
        label: "System",
        description: "Follows OS preference",
    },
    ThemeOption {
        appearance: Appearance::Light,
        label: "Light",
        description: "Default light theme",
    },
    ThemeOption {
        appearance: Appearance::Nord,
        label: "Dark",
        description: "Default dark theme",
    },
    ThemeOption {
        appearance: Appearance::Ayu,
        label: "Ayu",
        description: "Ayu dark theme",
    },
];

pub struct SettingsView {
    state: Entity<AppState>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    tab: SettingsTab,
    token_form: Entity<TokenForm>,
    tracking: Entity<TrackingSettings>,
    reviews_just_me: bool,
    thresholds: PrSizeThresholds,
    numbers: Vec<NumberField>,
    prompts: Vec<PromptField>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = state.read(cx).core.clone();
        let settings = core.as_deref().map(Core::settings);
        let thresholds = settings
            .as_ref()
            .map(|s| s.pr_size_thresholds())
            .unwrap_or_default();
        let reviews_just_me = settings.as_ref().is_some_and(|s| s.reviews_just_me());
        let stored = |setting: NumberSetting| -> i64 {
            match (&settings, setting) {
                (_, NumberSetting::Threshold(bucket)) => bucket.get(&thresholds),
                (Some(s), NumberSetting::PageSize) => s.pr_page_size(),
                (Some(s), NumberSetting::AiReviewTimeout) => s.ai_review_timeout_minutes(),
                (Some(s), NumberSetting::CacheTtl) => s.cache_ttl_minutes(),
                (Some(s), NumberSetting::PrRefreshInterval) => s.pr_refresh_interval_seconds(),
                (Some(s), NumberSetting::PollInterval) => s.poll_interval_minutes(),
                (None, NumberSetting::PageSize) => 25,
                (None, NumberSetting::AiReviewTimeout) => 5,
                (None, NumberSetting::CacheTtl) => 5,
                (None, NumberSetting::PrRefreshInterval) => 30,
                (None, NumberSetting::PollInterval) => 5,
            }
        };

        let mut subscriptions = Vec::new();
        let mut numbers = Vec::new();
        let all_numbers = [NumberSetting::PageSize]
            .into_iter()
            .chain(SizeBucket::ALL.map(NumberSetting::Threshold))
            .chain([
                NumberSetting::AiReviewTimeout,
                NumberSetting::CacheTtl,
                NumberSetting::PrRefreshInterval,
                NumberSetting::PollInterval,
            ]);
        for setting in all_numbers {
            let value = stored(setting);
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, _, event: &InputEvent, window, cx| {
                    this.on_number_event(setting, event, window, cx)
                },
            ));
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, _, event: &NumberInputEvent, window, cx| {
                    let NumberInputEvent::Step(step) = event;
                    this.on_number_step(setting, *step, window, cx)
                },
            ));
            numbers.push(NumberField {
                setting,
                input,
                value,
            });
        }

        let mut prompts = Vec::new();
        for kind in PromptKind::ALL {
            let value = core.as_deref().map(|c| kind.stored(c)).unwrap_or_default();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(kind.rows())
                    .placeholder(kind.placeholder())
                    .default_value(value)
            });
            subscriptions.push(
                cx.subscribe(&input, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let prompt = input.read(cx).value().to_string();
                        this.schedule_prompt(kind, prompt, cx);
                    }
                }),
            );
            prompts.push(PromptField {
                kind,
                input,
                unsaved: None,
                debounce: None,
                writes: Arc::default(),
            });
        }
        // Closing the screen inside the debounce window still saves what was typed.
        subscriptions.push(cx.on_release(|this: &mut Self, cx| {
            let Some(core) = this.state.read(cx).core.clone() else {
                return;
            };
            for field in &mut this.prompts {
                if let Some(prompt) = field.unsaved.take()
                    && let Err(error) = field.kind.store(&core, &prompt)
                {
                    crate::debug_log::report(
                        "settings:set",
                        format!("{:?} prompt: {error}", field.kind),
                        LogLevel::Error,
                    );
                }
            }
        }));

        let token_form = cx.new(|cx| TokenForm::new(state.clone(), false, window, cx));
        let tracking = cx.new(|cx| TrackingSettings::new(state.clone(), window, cx));
        subscriptions.push(cx.observe(&state, |_, _, cx| cx.notify()));

        Self {
            state,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            tab: SettingsTab::General,
            token_form,
            tracking,
            reviews_just_me,
            thresholds,
            numbers,
            prompts,
            _subscriptions: subscriptions,
        }
    }

    pub fn tab(&self) -> SettingsTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            cx.notify();
        }
    }

    pub fn token_form(&self) -> &Entity<TokenForm> {
        &self.token_form
    }

    pub fn tracking(&self) -> &Entity<TrackingSettings> {
        &self.tracking
    }

    pub fn number_input(&self, setting: NumberSetting) -> Option<&Entity<InputState>> {
        self.field(setting).map(|f| &f.input)
    }

    pub fn number_value(&self, setting: NumberSetting) -> Option<i64> {
        self.field(setting).map(|f| f.value)
    }

    pub fn prompt_input(&self, kind: PromptKind) -> Option<&Entity<InputState>> {
        self.prompts
            .iter()
            .find(|p| p.kind == kind)
            .map(|p| &p.input)
    }

    pub fn thresholds(&self) -> PrSizeThresholds {
        self.thresholds
    }

    fn field(&self, setting: NumberSetting) -> Option<&NumberField> {
        self.numbers.iter().find(|f| f.setting == setting)
    }

    fn field_mut(&mut self, setting: NumberSetting) -> Option<&mut NumberField> {
        self.numbers.iter_mut().find(|f| f.setting == setting)
    }

    fn core(&self, cx: &App) -> Option<Arc<Core>> {
        self.state.read(cx).core.clone()
    }

    /// Logs a failed write to the debug panel, where the web app's unhandled promise
    /// rejections went.
    fn report(&self, what: &str, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        let detail = format!("{what}: {error}");
        eprintln!("review-deck: settings: {detail}");
        self.state.update(cx, |state, cx| {
            state.log("settings:set", detail, LogLevel::Error, cx)
        });
    }

    /// Stores `value` for `setting`, returning what was stored (after clamping), or
    /// `None` when the value is rejected or the write fails.
    pub fn store_number(
        &mut self,
        setting: NumberSetting,
        value: i64,
        cx: &mut Context<Self>,
    ) -> Option<i64> {
        let core = self.core(cx)?;
        let settings = core.settings();
        let result = match setting {
            NumberSetting::PageSize => settings.set_pr_page_size(value as f64),
            NumberSetting::Threshold(bucket) => {
                if value < 1 {
                    return None;
                }
                let mut thresholds = self.thresholds;
                bucket.set(&mut thresholds, value);
                settings.set_pr_size_thresholds(&thresholds).map(|()| {
                    self.thresholds = thresholds;
                    value
                })
            }
            NumberSetting::AiReviewTimeout => {
                if !(1..=60).contains(&value) {
                    return None;
                }
                settings
                    .set_ai_review_timeout_minutes(value as f64)
                    .map(|()| value)
            }
            NumberSetting::CacheTtl => settings.set_cache_ttl_minutes(value as f64),
            NumberSetting::PrRefreshInterval => {
                settings.set_pr_refresh_interval_seconds(value as f64)
            }
            NumberSetting::PollInterval => {
                let clamped = value.clamp(1, 60);
                core.set_poll_interval(clamped).map(|()| clamped)
            }
        };
        match result {
            Ok(stored) => {
                if let Some(field) = self.field_mut(setting) {
                    field.value = stored;
                }
                cx.notify();
                Some(stored)
            }
            Err(error) => {
                self.report(&format!("{setting:?}"), error, cx);
                None
            }
        }
    }

    fn set_number_text(
        &mut self,
        setting: NumberSetting,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(field) = self.field(setting)
            && field.input.read(cx).value() != text
        {
            field
                .input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
    }

    fn on_number_event(
        &mut self,
        setting: NumberSetting,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.field(setting) else {
            return;
        };
        let text = field.input.read(cx).value().to_string();
        match event {
            InputEvent::Change if setting.stores_on_change() => {
                // `parseInt`, then the store clamps; the controlled input shows the result.
                if let Some(typed) = super::parse_int(&text)
                    && let Some(stored) = self.store_number(setting, typed, cx)
                    && stored != typed
                {
                    self.set_number_text(setting, stored.to_string(), window, cx);
                }
            }
            InputEvent::Blur if setting.stores_on_change() => {
                // The React input is controlled by the stored value, so text that did not
                // store (empty, not a number) never stays; show the stored value again.
                let value = field.value;
                if text.trim() != value.to_string() {
                    self.set_number_text(setting, value.to_string(), window, cx);
                }
            }
            InputEvent::PressEnter { .. } if !setting.stores_on_change() => {
                // `e.currentTarget.blur()`, which stores below.
                self.focus.focus(window);
            }
            InputEvent::Blur if !setting.stores_on_change() => {
                // `valueAsNumber` must be a whole number from 1 to 60, else the input reverts.
                let minutes = text
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|m| m.is_finite() && m.fract() == 0. && (1. ..=60.).contains(m));
                let stored = minutes.and_then(|m| self.store_number(setting, m as i64, cx));
                if stored.is_none() {
                    let value = self.field(setting).map(|f| f.value).unwrap_or_default();
                    self.set_number_text(setting, value.to_string(), window, cx);
                }
            }
            _ => {}
        }
    }

    /// The input's stepper buttons and arrow keys, bounded by `min`/`max`.
    fn on_number_step(
        &mut self,
        setting: NumberSetting,
        step: StepAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.field(setting) else {
            return;
        };
        let (min, max) = setting.bounds();
        let current = super::parse_int(&field.input.read(cx).value()).unwrap_or(field.value);
        let next = match step {
            StepAction::Increment => current.saturating_add(1),
            StepAction::Decrement => current.saturating_sub(1),
        }
        .clamp(min, max);
        // Setting the text fires a change, which stores it (except for the timeout).
        self.set_number_text(setting, next.to_string(), window, cx);
    }

    fn prompt_field_mut(&mut self, kind: PromptKind) -> Option<&mut PromptField> {
        self.prompts.iter_mut().find(|p| p.kind == kind)
    }

    /// Writes `prompt` once typing pauses for [`PROMPT_DEBOUNCE`].
    fn schedule_prompt(&mut self, kind: PromptKind, prompt: String, cx: &mut Context<Self>) {
        let debounce = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PROMPT_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| this.write_prompt(kind, cx));
        });
        if let Some(field) = self.prompt_field_mut(kind) {
            field.unsaved = Some(prompt);
            field.debounce = Some(debounce);
        }
    }

    /// Writes the unsaved text for `kind` off the main thread.
    fn write_prompt(&mut self, kind: PromptKind, cx: &mut Context<Self>) {
        let Some(core) = self.core(cx) else {
            return;
        };
        let Some(field) = self.prompt_field_mut(kind) else {
            return;
        };
        field.debounce = None;
        let Some(prompt) = field.unsaved.take() else {
            return;
        };
        let writes = field.writes.clone();
        let seq = {
            let mut order = writes.lock().unwrap_or_else(|e| e.into_inner());
            order.issued += 1;
            order.issued
        };
        let write = cx.background_spawn(async move {
            let mut order = writes.lock().unwrap_or_else(|e| e.into_inner());
            if order.written > seq {
                return Ok(());
            }
            order.written = seq;
            kind.store(&core, &prompt).map_err(|e| e.to_string())
        });
        // Detached so the write finishes even if the screen closes first.
        cx.spawn(async move |this, cx| {
            if let Err(error) = write.await {
                let _ = this.update(cx, |this, cx| {
                    this.report(&format!("{kind:?} prompt"), error, cx)
                });
            }
        })
        .detach();
    }

    /// "Reset to default": the built-in prompt from `WorkspaceService`, or empty.
    pub fn reset_prompt(&mut self, kind: PromptKind, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self
            .state
            .read(cx)
            .workspace
            .as_ref()
            .map(|workspace| match kind {
                PromptKind::Review => workspace.get_default_review_prompt(),
                PromptKind::Description => workspace.get_default_description_prompt(),
                PromptKind::Title => workspace.get_default_title_prompt(),
            })
            .unwrap_or_default();
        if let Some(input) = self.prompt_input(kind).cloned() {
            input.update(cx, |input, cx| input.set_value(prompt.clone(), window, cx));
        }
        // A reset is a click, not typing: write it now.
        if let Some(field) = self.prompt_field_mut(kind) {
            field.unsaved = Some(prompt);
        }
        self.write_prompt(kind, cx);
    }

    pub fn reset_thresholds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core(cx) else {
            return;
        };
        let defaults = PrSizeThresholds::default();
        if let Err(error) = core.settings().set_pr_size_thresholds(&defaults) {
            self.report("pr_size_thresholds", error, cx);
            return;
        }
        self.thresholds = defaults;
        for bucket in SizeBucket::ALL {
            let setting = NumberSetting::Threshold(bucket);
            let value = bucket.get(&defaults);
            if let Some(field) = self.field_mut(setting) {
                field.value = value;
            }
            self.set_number_text(setting, value.to_string(), window, cx);
        }
        cx.notify();
    }

    pub fn set_reviews_just_me(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(core) = self.core(cx) else {
            return;
        };
        match core.settings().set_reviews_just_me(enabled) {
            Ok(()) => {
                self.reviews_just_me = enabled;
                cx.notify();
            }
            Err(error) => self.report("reviews_just_me", error, cx),
        }
    }

    fn send_test_notification(&mut self, cx: &mut Context<Self>) {
        let delivery = crate::notify::send("Review Deck", "This is a test notification.");
        self.state.update(cx, |state, cx| {
            state.log(
                "notify:test",
                format!("delivered via {delivery:?}"),
                LogLevel::Debug,
                cx,
            )
        });
    }

    fn scroll_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        let mut offset = self.scroll.offset();
        let max = self.scroll.max_offset().height;
        offset.y = (offset.y - px(delta)).clamp(-max, px(0.));
        self.scroll.set_offset(offset);
        cx.notify();
    }

    fn cycle_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = SettingsTab::ALL.len();
        let index = self.tab.index();
        let next = if forward {
            (index + 1) % count
        } else {
            (index + count - 1) % count
        };
        self.set_tab(SettingsTab::ALL[next], cx);
    }

    // ---- Rendering ----

    fn render_tabs(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_end()
            .gap(px(2.))
            .border_b_1()
            .border_color(p.border)
            .children(
                SettingsTab::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, tab)| {
                        let active = tab == self.tab;
                        div()
                            .id(SharedString::from(format!("settings-tab-{}", tab.label())))
                            .debug_selector(move || format!("settings-tab-{index}"))
                            .relative()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .px(px(10.))
                            .py_2()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .map(|el| {
                                if active {
                                    el.text_color(p.text)
                                } else {
                                    el.text_color(p.muted).hover(move |s| s.text_color(p.text))
                                }
                            })
                            .on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.set_tab(tab, cx)
                                }),
                            )
                            .child(Icon::default().path(tab.icon()).size(px(14.)))
                            .child(tab.label())
                            .child(
                                div()
                                    .ml(px(2.))
                                    .rounded_sm()
                                    .bg(p.raised)
                                    .px(px(4.))
                                    .py(px(1.))
                                    .font_family(CODE_FONT_FAMILY)
                                    .text_size(px(10.))
                                    .text_color(p.muted.opacity(0.6))
                                    .child((index + 1).to_string()),
                            )
                            .when(active, |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .h(px(2.))
                                        .bg(p.text),
                                )
                            })
                    }),
            )
    }

    fn section(&self) -> gpui::Div {
        div().flex().flex_col().gap_4()
    }

    fn render_number_input(&self, setting: NumberSetting, width: f32) -> impl IntoElement {
        let input = self.field(setting).map(|f| f.input.clone());
        div()
            .w(px(width))
            .flex_shrink_0()
            .debug_selector(move || format!("number-{setting:?}"))
            .children(input.map(|input| NumberInput::new(&input).small()))
    }

    fn number_row(
        &self,
        setting: NumberSetting,
        title: &'static str,
        description: &'static str,
        unit: &'static str,
        p: Palette,
        first: bool,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .when(!first, |el| el.border_t_1().border_color(p.border).pt_4())
            .child(row_label(title, description, p))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(self.render_number_input(setting, 104.))
                    .child(help(unit, TEXT_SM, p)),
            )
    }

    fn render_account(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let viewer = self.state.read(cx).viewer.clone();
        let body = match viewer {
            Some(viewer) => {
                let initial = viewer
                    .login
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                let avatar = match viewer.avatar_url.clone() {
                    Some(url) => img(SharedString::from(url))
                        .size(px(40.))
                        .rounded_full()
                        .into_any_element(),
                    None => div()
                        .size(px(40.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(p.selected)
                        .text_size(px(TEXT_SM))
                        .font_weight(FontWeight::MEDIUM)
                        .child(initial)
                        .into_any_element(),
                };
                card(p)
                    .debug_selector(|| "settings-account".into())
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div().flex().items_center().gap_3().child(avatar).child(
                            div()
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(viewer.name.clone().unwrap_or(viewer.login.clone())),
                                )
                                .child(help(format!("@{}", viewer.login), TEXT_SM, p)),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.added)
                                    .child(Icon::new(IconName::CircleCheck).size(px(16.)))
                                    .child("Connected"),
                            )
                            .child(
                                div()
                                    .id("settings-disconnect")
                                    .debug_selector(|| "settings-disconnect".into())
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .rounded_md()
                                    .border_1()
                                    .border_color(p.border)
                                    .px_3()
                                    .py(px(6.))
                                    .text_size(px(TEXT_SM))
                                    .text_color(p.muted)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.deleted).text_color(p.background))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.state.update(cx, |state, cx| state.logout(cx));
                                    }))
                                    .child(
                                        Icon::default().path(AppIcon::LogOut.path()).size(px(14.)),
                                    )
                                    .child("Disconnect"),
                            ),
                    )
                    .into_any_element()
            }
            None => self.token_form.clone().into_any_element(),
        };
        self.section()
            .child(section_header(
                Icon::default().path(AppIcon::KeyRound.path()),
                "GitHub Authentication",
                p,
            ))
            .child(body)
    }

    fn render_appearance(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.state.read(cx).appearance;
        let swatch = |appearance: Appearance| -> gpui::Div {
            let base = div()
                .w(px(40.))
                .h(px(32.))
                .flex_shrink_0()
                .rounded_md()
                .border_1()
                .border_color(p.border);
            let light: Hsla = rgb(theme::light::BACKGROUND).into();
            let nord: Hsla = rgb(theme::nord::BACKGROUND).into();
            match appearance {
                Appearance::System => base.bg(linear_gradient(
                    135.,
                    linear_color_stop(light, 0.5),
                    linear_color_stop(nord, 0.5),
                )),
                Appearance::Light => base.bg(light),
                Appearance::Nord => base.bg(nord),
                Appearance::Ayu => base.bg(rgb(theme::ayu::BACKGROUND)),
            }
        };
        self.section()
            .child(section_header(
                Icon::new(IconName::Palette),
                "Appearance",
                p,
            ))
            .child(help("Choose a color theme for the app.", TEXT_SM, p))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .children(THEME_OPTIONS.iter().map(|option| {
                        let appearance = option.appearance;
                        let selected = appearance == current;
                        div()
                            .id(SharedString::from(format!("theme-{}", option.label)))
                            .debug_selector(move || format!("theme-{}", appearance.setting_value()))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_3()
                            .rounded_lg()
                            .border_1()
                            .p_3()
                            .bg(super::card_bg(p))
                            .cursor_pointer()
                            .map(|el| {
                                if selected {
                                    el.border_color(p.accent).border_2()
                                } else {
                                    el.border_color(p.border)
                                        .hover(move |s| s.border_color(p.selected))
                                }
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.state
                                    .update(cx, |state, cx| state.set_appearance(appearance, cx));
                            }))
                            .child(swatch(appearance))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_size(px(TEXT_SM))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(option.label),
                                    )
                                    .child(help(option.description, TEXT_XS, p)),
                            )
                    })),
            )
    }

    fn render_notifications(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        self.section()
            .child(section_header(
                Icon::new(IconName::Bell),
                "Notifications",
                p,
            ))
            .child(help(
                "When the app is not in focus, notifications are delivered as native macOS \
                 notifications. Use the button below to verify they are working.",
                TEXT_SM,
                p,
            ))
            .child(
                card(p)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(row_label(
                        "Test notification",
                        "Sends a sample native macOS notification.",
                        p,
                    ))
                    .child(
                        div()
                            .id("settings-test-notification")
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(6.))
                            .rounded_md()
                            .bg(p.raised)
                            .px_3()
                            .py_2()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.selected))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.send_test_notification(cx)
                            }))
                            .child(Icon::new(IconName::Bell).size(px(14.)))
                            .child("Send test"),
                    ),
            )
    }

    fn render_pull_requests(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let checked = self.reviews_just_me;
        self.section()
            .child(section_header(
                Icon::new(IconName::Globe),
                "Pull Requests",
                p,
            ))
            .child(
                card(p)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(row_label(
                                "Reviews: Just me",
                                "Only show pull requests explicitly requesting your review across \
                                 all repositories. Excludes team-only requests and PRs you have \
                                 already reviewed unless your review is requested again.",
                                p,
                            ))
                            .child(div().debug_selector(|| "reviews-just-me".into()).child(
                                Switch::new("reviews-just-me").checked(checked).on_click(
                                    cx.listener(|this, checked: &bool, _, cx| {
                                        this.set_reviews_just_me(*checked, cx)
                                    }),
                                ),
                            )),
                    )
                    .child(self.number_row(
                        NumberSetting::PageSize,
                        "Page size",
                        "Number of pull requests to fetch per page from GitHub. Lower values \
                         reduce the chance of API timeouts on large organisations.",
                        "PRs",
                        p,
                        false,
                    )),
            )
    }

    fn render_thresholds(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = cx
            .try_global::<ActiveTheme>()
            .is_some_and(|t| t.0 != ColorTheme::Light);
        let badge = |label: PrSizeLabel| {
            let (bg, fg) = badge_colors(label, dark);
            div()
                .flex_shrink_0()
                .rounded_sm()
                .px(px(6.))
                .py(px(2.))
                .bg(bg)
                .text_color(fg)
                .text_size(px(TEXT_XS))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.as_str())
        };
        let thresholds = self.thresholds;
        let rows = SizeBucket::ALL
            .into_iter()
            .enumerate()
            .map(|(index, bucket)| {
                let label = bucket.label();
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .when(index > 0, |el| {
                        el.border_t_1().border_color(p.border).pt_3()
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(badge(label))
                            .child(row_label(
                                label.display_name(),
                                format!("< {} lines", bucket.get(&thresholds)),
                                p,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(help("<", TEXT_XS, p))
                            .child(self.render_number_input(NumberSetting::Threshold(bucket), 112.))
                            .child(help("lines", TEXT_XS, p)),
                    )
            });
        self.section()
            .child(section_header(
                Icon::default().path(AppIcon::Ruler.path()),
                "PR Size Thresholds",
                p,
            ))
            .child(help(
                "Define line-count boundaries (additions + deletions) for each PR size label. \
                 A PR is labelled with the largest size whose threshold it falls below.",
                TEXT_SM,
                p,
            ))
            .child(
                card(p)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(rows)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .border_t_1()
                            .border_color(p.border)
                            .pt_3()
                            .child(badge(PrSizeLabel::Xxl))
                            .child(row_label(
                                PrSizeLabel::Xxl.display_name(),
                                format!("\u{2265} {} lines", thresholds.xl),
                                p,
                            )),
                    )
                    .child(
                        div()
                            .border_t_1()
                            .border_color(p.border)
                            .pt_3()
                            .child(small_button(
                                "reset-thresholds",
                                "Reset to defaults",
                                p,
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.reset_thresholds(window, cx)
                                }),
                            )),
                    ),
            )
    }

    fn render_prompt(
        &self,
        kind: PromptKind,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let input = self.prompt_input(kind).cloned();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .child(kind.label()),
                    )
                    .child(small_button(
                        SharedString::from(format!("reset-prompt-{kind:?}")),
                        "Reset to default",
                        p,
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.reset_prompt(kind, window, cx)
                        }),
                    )),
            )
            .children(input.map(|input| {
                div()
                    .debug_selector(move || format!("prompt-{kind:?}"))
                    .font_family(CODE_FONT_FAMILY)
                    .text_size(px(TEXT_SM))
                    .child(Input::new(&input))
            }))
            .child(help(kind.help(), TEXT_XS, p))
    }

    fn render_ai(&self, p: Palette, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let timeout = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(row_label(
                "Review timeout",
                "Maximum review time, from 1 to 60 minutes. Default: 5 minutes. Changes apply \
                 to the next review.",
                p,
            ))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(self.render_number_input(NumberSetting::AiReviewTimeout, 104.))
                    .child(help("minutes", TEXT_XS, p)),
            );
        vec![
            self.section()
                .child(section_header(
                    Icon::default().path(AppIcon::Sparkles.path()),
                    "AI Review",
                    p,
                ))
                .child(help(
                    "Configure the AI-powered code review. The prompt is sent as a system \
                     instruction when reviewing PR diffs.",
                    TEXT_SM,
                    p,
                ))
                .child(
                    card(p)
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(timeout)
                        .child(self.render_prompt(PromptKind::Review, p, cx)),
                )
                .into_any_element(),
            self.section()
                .child(section_header(
                    Icon::default().path(AppIcon::FileText.path()),
                    "PR Description Generation",
                    p,
                ))
                .child(help(
                    "Configure the AI-powered PR description generator. This prompt instructs \
                     the AI how to write PR descriptions from the diff.",
                    TEXT_SM,
                    p,
                ))
                .child(card(p).child(self.render_prompt(PromptKind::Description, p, cx)))
                .into_any_element(),
            self.section()
                .child(section_header(
                    Icon::default().path(AppIcon::Type.path()),
                    "PR Title Generation",
                    p,
                ))
                .child(help(
                    "Configure the AI-powered PR title generator. If the branch name contains a \
                     ticket prefix (e.g. JIRA-123), it will be automatically prepended to the \
                     generated title.",
                    TEXT_SM,
                    p,
                ))
                .child(card(p).child(self.render_prompt(PromptKind::Title, p, cx)))
                .into_any_element(),
            self.section()
                .child(section_header(
                    Icon::default().path(AppIcon::Sparkles.path()),
                    "Codex CLI",
                    p,
                ))
                .child(
                    card(p)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(row_label(
                            "Default execution profile",
                            "AI tasks run with GPT-5.6 Sol at high reasoning effort in an \
                             ephemeral, read-only session.",
                            p,
                        ))
                        .child(code("SOL \u{b7} HIGH", TEXT_XS, p).px_2().py_1()),
                )
                .into_any_element(),
        ]
    }

    fn render_advanced(&self, p: Palette) -> impl IntoElement {
        self.section()
            .child(section_header(
                Icon::default().path(AppIcon::Timer.path()),
                "Cache & Refresh",
                p,
            ))
            .child(
                card(p)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(self.number_row(
                        NumberSetting::CacheTtl,
                        "Cache expiry",
                        "Data is served from cache unless you click Refresh. Pages will re-fetch \
                         from GitHub after this period.",
                        "min",
                        p,
                        true,
                    ))
                    .child(self.number_row(
                        NumberSetting::PrRefreshInterval,
                        "PR detail refresh interval",
                        "How often the PR detail page auto-refreshes data from GitHub.",
                        "sec",
                        p,
                        false,
                    ))
                    .child(self.number_row(
                        NumberSetting::PollInterval,
                        "Poll interval",
                        "How often the background poller fetches new data from GitHub.",
                        "min",
                        p,
                        false,
                    )),
            )
    }
}

/// The ghost `RefreshCw` button used for the resets.
fn small_button(
    id: impl Into<SharedString>,
    label: &'static str,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div().flex().child(
        div()
            .id(id)
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .rounded_md()
            .px_2()
            .py_1()
            .text_size(px(TEXT_XS))
            .text_color(p.muted)
            .cursor_pointer()
            .hover(move |s| s.bg(p.selected).text_color(p.text))
            .on_click(on_click)
            .child(
                Icon::default()
                    .path(AppIcon::RefreshCw.path())
                    .size(px(12.)),
            )
            .child(label),
    )
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        let sections: Vec<gpui::AnyElement> = match self.tab {
            SettingsTab::General => vec![
                self.render_account(p, cx).into_any_element(),
                self.render_appearance(p, cx).into_any_element(),
                self.render_notifications(p, cx).into_any_element(),
                self.render_pull_requests(p, cx).into_any_element(),
                self.render_thresholds(p, cx).into_any_element(),
            ],
            SettingsTab::Ai => self.render_ai(p, cx),
            SettingsTab::Advanced => vec![self.render_advanced(p).into_any_element()],
            SettingsTab::Tracking => vec![self.tracking.clone().into_any_element()],
        };
        div()
            .id("settings-scroll")
            .debug_selector(|| "settings".into())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle_tab(true, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| this.cycle_tab(false, cx)))
            .on_action(
                cx.listener(|this, _: &GeneralTab, _, cx| this.set_tab(SettingsTab::General, cx)),
            )
            .on_action(cx.listener(|this, _: &AiTab, _, cx| this.set_tab(SettingsTab::Ai, cx)))
            .on_action(
                cx.listener(|this, _: &AdvancedTab, _, cx| this.set_tab(SettingsTab::Advanced, cx)),
            )
            .on_action(
                cx.listener(|this, _: &TrackingTab, _, cx| this.set_tab(SettingsTab::Tracking, cx)),
            )
            .on_action(cx.listener(|this, _: &ScrollDown, _, cx| this.scroll_by(SCROLL_STEP, cx)))
            .on_action(cx.listener(|this, _: &ScrollUp, _, cx| this.scroll_by(-SCROLL_STEP, cx)))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p_4()
            .child(
                // A block box carries the max width: a flex container with `max_w` lays its
                // text out at the unconstrained width.
                div().w_full().max_w(px(768.)).child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .child(
                                    div()
                                        .text_size(px(TEXT_2XL))
                                        .font_weight(FontWeight::BOLD)
                                        .child("Global Settings"),
                                )
                                .child(
                                    help("Configure application-wide preferences.", TEXT_SM, p)
                                        .mt_1(),
                                ),
                        )
                        .child(self.render_tabs(p, cx))
                        .child(div().flex().flex_col().gap_6().children(sections)),
                ),
            )
    }
}
