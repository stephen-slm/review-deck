//! Settings > Tracking: tracked organizations, their teams, review priorities and excluded
//! repositories, tracked local repositories, and the global flag rules. A port of the
//! "Teams & Priority" and "Flag Rules" tabs of `frontend/src/pages/SettingsPage.tsx` with
//! `settingsStore`/`flagStore`/`repoStore`, plus the org and repository lists those stores
//! managed without a page.
//!
//! Every core call runs off the main thread. Writes are serialised and each is followed by
//! a reload of the whole tab, numbered so an older snapshot never replaces a newer one.
//! After a write the list settings are re-read, so Flagged, Reviews and the sidebar badges
//! follow without a restart.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use gpui::{
    App, ClickEvent, Context, Entity, FontWeight, IntoElement, SharedString, Subscription, Window,
    div, prelude::*, px, rgb,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::{Icon, IconName, IconNamed};
use review_deck_core::services::Core;
use review_deck_core::services::flags::{FlagRule, FlagRuleType, NewFlagRule, SizeOp};
use review_deck_core::storage::{ReviewPriority, TrackedRepo, TrackedTeam};

use crate::assets::AppIcon;
use crate::debug_log::LogLevel;
use crate::prs::{ListKey, ListSettings, read_list_settings};
use crate::state::AppState;
use crate::theme::{CODE_FONT_FAMILY, Palette};
use crate::ui::toast::ToastKind;
use crate::views::{TEXT_SM, TEXT_XS, card, card_bg, code, help, section_header};

/// One tracked organization and what is configured for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrgTracking {
    pub org: String,
    pub teams: Vec<TrackedTeam>,
    /// Highest priority first.
    pub priorities: Vec<ReviewPriority>,
    pub excluded: Vec<String>,
}

/// Everything the tab shows, read in one go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tracking {
    pub orgs: Vec<OrgTracking>,
    pub repos: Vec<TrackedRepo>,
    pub rules: Vec<FlagRule>,
}

impl Tracking {
    fn load(core: &Core) -> Result<Self, String> {
        let settings = core.settings();
        let orgs = settings
            .get_tracked_orgs()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|org| {
                Ok(OrgTracking {
                    teams: settings.get_tracked_teams(&org)?,
                    priorities: settings.get_review_priorities(&org)?,
                    excluded: settings.get_excluded_repos(&org)?,
                    org,
                })
            })
            .collect::<review_deck_core::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            orgs,
            repos: core
                .repos()
                .get_tracked_repos()
                .map_err(|e| e.to_string())?,
            rules: core.flags().load_rules(""),
        })
    }

    pub fn org(&self, org: &str) -> Option<&OrgTracking> {
        self.orgs.iter().find(|o| o.org == org)
    }

    fn org_mut(&mut self, org: &str) -> Option<&mut OrgTracking> {
        self.orgs.iter_mut().find(|o| o.org == org)
    }
}

/// A review priority entry's type (`"user" | "team"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PriorityKind {
    #[default]
    User,
    Team,
}

impl PriorityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Team => "team",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::User => "User",
            Self::Team => "Team",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::User => "username",
            Self::Team => "team-slug",
        }
    }

    fn toggled(self) -> Self {
        match self {
            Self::User => Self::Team,
            Self::Team => Self::User,
        }
    }
}

/// The size rule operator button's text (cycles `>` / `<` / `=`).
fn size_op_label(op: SizeOp) -> &'static str {
    match op {
        SizeOp::Gt => "> greater than",
        SizeOp::Lt => "< less than",
        SizeOp::Eq => "= equal to",
    }
}

fn next_size_op(op: SizeOp) -> SizeOp {
    match op {
        SizeOp::Gt => SizeOp::Lt,
        SizeOp::Lt => SizeOp::Eq,
        SizeOp::Eq => SizeOp::Gt,
    }
}

/// `parseInt(value, 10)`, accepted when it is zero or more.
fn size_value(text: &str) -> Option<i64> {
    super::super::parse_int(text).filter(|v| *v >= 0)
}

/// An excluded repository as stored: the bare name, also accepting `org/name` (the org
/// matched ignoring case, as GitHub logins are). `None` for anything that is not a single
/// repository name: empty, another org's repo, or containing a slash or whitespace.
fn excluded_name(org: &str, text: &str) -> Option<String> {
    let text = text.trim();
    let name = match text.split_once('/') {
        Some((owner, rest)) if owner.eq_ignore_ascii_case(org) => rest,
        _ => text,
    };
    (!name.is_empty() && !name.contains('/') && !name.contains(char::is_whitespace))
        .then(|| name.to_string())
}

/// The add inputs for one organization.
struct OrgInputs {
    priority: Entity<InputState>,
    priority_kind: PriorityKind,
    excluded: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

/// What a write changes besides the tab itself. Every write re-reads the list settings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// Flag rules, priorities and tracked repositories: nothing more.
    Lists,
    /// Teams: review requests drop disabled teams when fetched, so refetch them.
    Teams,
    /// Orgs and excluded repositories: every search excludes the tracked orgs' excluded
    /// repositories, so refetch every list.
    Searches,
}

impl Effect {
    /// The lists whose loaded pages this write makes stale.
    fn stale(self) -> &'static [ListKey] {
        match self {
            Self::Lists => &[],
            Self::Teams => &[ListKey::ReviewRequests, ListKey::DirectReviewRequests],
            Self::Searches => &ListKey::ALL,
        }
    }
}

/// The result of a write and the reload after it.
struct Written {
    result: Result<(), String>,
    data: Result<Tracking, String>,
    lists: (ListSettings, i64),
    seq: u64,
}

pub struct TrackingSettings {
    state: Entity<AppState>,
    data: Tracking,
    loaded: bool,
    /// Serialises writes; the count numbers the reloads that follow them.
    writes: Arc<Mutex<u64>>,
    applied: u64,
    /// Orgs whose teams are being fetched from GitHub.
    syncing: HashSet<String>,
    org_input: Entity<InputState>,
    org_inputs: HashMap<String, OrgInputs>,
    rule_kind: FlagRuleType,
    size_op: SizeOp,
    keyword_input: Entity<InputState>,
    size_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl TrackingSettings {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text_input =
            |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
            };
        let org_input = text_input("organization login, e.g. acme", window, cx);
        let keyword_input = text_input("e.g. breaking, migration, security", window, cx);
        let size_input = text_input("lines", window, cx);
        let on_enter = |submit: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            move |this: &mut Self,
                  _: &Entity<InputState>,
                  event: &InputEvent,
                  window: &mut Window,
                  cx: &mut Context<Self>| match event {
                InputEvent::PressEnter { .. } => submit(this, window, cx),
                // The Add buttons enable as text is typed.
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&org_input, window, on_enter(Self::add_org)),
            cx.subscribe_in(&keyword_input, window, on_enter(Self::add_rule)),
            cx.subscribe_in(&size_input, window, on_enter(Self::add_rule)),
        ];
        let mut this = Self {
            state,
            data: Tracking::default(),
            loaded: false,
            writes: Arc::default(),
            applied: 0,
            syncing: HashSet::new(),
            org_input,
            org_inputs: HashMap::new(),
            rule_kind: FlagRuleType::Keyword,
            size_op: SizeOp::Gt,
            keyword_input,
            size_input,
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    pub fn data(&self) -> &Tracking {
        &self.data
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn is_syncing(&self, org: &str) -> bool {
        self.syncing.contains(org)
    }

    pub fn org_input(&self) -> &Entity<InputState> {
        &self.org_input
    }

    pub fn keyword_input(&self) -> &Entity<InputState> {
        &self.keyword_input
    }

    pub fn size_input(&self) -> &Entity<InputState> {
        &self.size_input
    }

    pub fn priority_input(&self, org: &str) -> Option<&Entity<InputState>> {
        self.org_inputs.get(org).map(|i| &i.priority)
    }

    pub fn excluded_input(&self, org: &str) -> Option<&Entity<InputState>> {
        self.org_inputs.get(org).map(|i| &i.excluded)
    }

    pub fn rule_kind(&self) -> FlagRuleType {
        self.rule_kind
    }

    pub fn size_op(&self) -> SizeOp {
        self.size_op
    }

    fn core(&self, cx: &App) -> Option<Arc<Core>> {
        self.state.read(cx).core.clone()
    }

    /// Logs a failure to the debug panel and shows it in a toast.
    fn report(&self, what: &str, error: impl std::fmt::Display, cx: &mut Context<Self>) {
        let detail = format!("{what}: {error}");
        eprintln!("review-deck: settings: {detail}");
        self.state.update(cx, |state, cx| {
            state.log("settings:set", detail.clone(), LogLevel::Error, cx);
            state.toast(detail, ToastKind::Error, cx);
        });
    }

    /// Reads the tab without writing anything.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.write(
            "Load tracking settings",
            Effect::Lists,
            |_| Ok(()),
            |_, _, _| {},
            cx,
        );
    }

    /// Runs `work` off the main thread (one write at a time), reloads the tab and the list
    /// settings, then calls `done` with whether `work` succeeded.
    fn write(
        &mut self,
        what: &'static str,
        effect: Effect,
        work: impl FnOnce(&Core) -> review_deck_core::Result<()> + Send + 'static,
        done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core(cx) else {
            return;
        };
        let writes = self.writes.clone();
        let task = cx.background_spawn(async move {
            let mut count = writes.lock().unwrap_or_else(|e| e.into_inner());
            let result = work(&core).map_err(|e| e.to_string());
            *count += 1;
            Written {
                result,
                data: Tracking::load(&core),
                lists: read_list_settings(&core),
                seq: *count,
            }
        });
        cx.spawn(async move |this, cx| {
            let written = task.await;
            this.update(cx, |this, cx| {
                let ok = written.result.is_ok();
                if let Err(error) = &written.result {
                    this.report(what, error, cx);
                }
                this.apply(written, effect, cx);
                done(this, ok, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Applies the snapshots unless a newer one already landed; the lists the write made
    /// stale are marked so whatever the order.
    fn apply(&mut self, written: Written, effect: Effect, cx: &mut Context<Self>) {
        let newest = written.seq > self.applied;
        if newest {
            self.applied = written.seq;
            match written.data {
                Ok(data) => {
                    self.data = data;
                    self.loaded = true;
                }
                Err(error) => self.report("Load tracking settings", error, cx),
            }
        }
        let lists = newest.then_some(written.lists);
        self.state.update(cx, |state, cx| {
            state.tracking_changed(lists, effect.stale(), cx)
        });
    }

    fn clear(input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    // ---- Organizations and teams ----

    /// `addOrg`, then `syncTeams` for it. GitHub logins ignore case, so an org already
    /// tracked under another case is refused rather than tracked twice.
    pub fn add_org(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let org = self.org_input.read(cx).value().trim().to_string();
        if org.is_empty() {
            return;
        }
        Self::clear(&self.org_input, window, cx);
        let name = org.clone();
        self.write(
            "Add organization",
            Effect::Searches,
            move |core| {
                let settings = core.settings();
                if let Some(existing) = settings
                    .get_tracked_orgs()?
                    .into_iter()
                    .find(|o| o.eq_ignore_ascii_case(&name))
                {
                    return Err(review_deck_core::Error::Other(format!(
                        "{existing} is already tracked"
                    )));
                }
                settings.add_tracked_org(&name)
            },
            move |this, ok, cx| {
                if ok {
                    this.sync_teams(org, cx);
                }
            },
            cx,
        );
    }

    pub fn remove_org(&mut self, org: String, cx: &mut Context<Self>) {
        self.write(
            "Remove organization",
            Effect::Searches,
            move |core| core.settings().remove_tracked_org(&org),
            |_, _, _| {},
            cx,
        );
    }

    /// `syncTeams`: the viewer's teams in `org` from GitHub (new teams start enabled).
    pub fn sync_teams(&mut self, org: String, cx: &mut Context<Self>) {
        if !self.syncing.insert(org.clone()) {
            return;
        }
        cx.notify();
        let name = org.clone();
        // The fetch is not serialised with other writes: it may take a while, and it only
        // upserts this org's teams.
        let Some(core) = self.core(cx) else {
            self.syncing.remove(&org);
            return;
        };
        let task = cx.background_spawn(async move {
            core.pull_requests()
                .sync_teams_for_org(&name)
                .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.syncing.remove(&org);
                match result {
                    Ok(()) => this.write(
                        "Sync teams",
                        Effect::Teams,
                        |_| Ok(()),
                        move |this, _, cx| {
                            let count = this.data.org(&org).map_or(0, |o| o.teams.len());
                            this.state.update(cx, |state, cx| {
                                state.toast(
                                    format!(
                                        "Synced {count} team{} for {org}",
                                        if count == 1 { "" } else { "s" }
                                    ),
                                    ToastKind::Success,
                                    cx,
                                );
                            });
                        },
                        cx,
                    ),
                    Err(error) => this.report(&format!("Sync teams for {org}"), error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `setTeamEnabled`, updated in place first as the store did.
    pub fn set_team_enabled(
        &mut self,
        org: String,
        slug: String,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(team) = self
            .data
            .org_mut(&org)
            .and_then(|o| o.teams.iter_mut().find(|t| t.team_slug == slug))
        {
            team.enabled = enabled;
        }
        cx.notify();
        self.write(
            "Update team",
            Effect::Teams,
            move |core| core.settings().set_team_enabled(&org, &slug, enabled),
            |_, _, _| {},
            cx,
        );
    }

    // ---- Review priorities ----

    pub fn toggle_priority_kind(&mut self, org: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(inputs) = self.org_inputs.get_mut(org) {
            inputs.priority_kind = inputs.priority_kind.toggled();
            let placeholder = inputs.priority_kind.placeholder();
            inputs.priority.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.set_placeholder(placeholder, window, cx);
            });
            cx.notify();
        }
    }

    pub fn priority_kind(&self, org: &str) -> PriorityKind {
        self.org_inputs
            .get(org)
            .map(|i| i.priority_kind)
            .unwrap_or_default()
    }

    /// `addPriority` with the org's input.
    pub fn add_priority(&mut self, org: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inputs) = self.org_inputs.get(&org) else {
            return;
        };
        let name = inputs.priority.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let kind = inputs.priority_kind;
        Self::clear(&inputs.priority.clone(), window, cx);
        self.write(
            "Add priority reviewer",
            Effect::Lists,
            move |core| {
                core.settings()
                    .add_review_priority(&org, &name, kind.as_str())
            },
            |_, _, _| {},
            cx,
        );
    }

    pub fn remove_priority(
        &mut self,
        org: String,
        name: String,
        kind: String,
        cx: &mut Context<Self>,
    ) {
        self.write(
            "Remove priority reviewer",
            Effect::Lists,
            move |core| core.settings().remove_review_priority(&org, &name, &kind),
            |_, _, _| {},
            cx,
        );
    }

    /// `movePriority`: swap with the neighbour above (`up`) or below.
    pub fn move_priority(
        &mut self,
        org: String,
        name: String,
        kind: String,
        up: bool,
        cx: &mut Context<Self>,
    ) {
        self.write(
            "Reorder priority reviewers",
            Effect::Lists,
            move |core| core.settings().move_review_priority(&org, &name, &kind, up),
            |_, _, _| {},
            cx,
        );
    }

    // ---- Excluded and tracked repositories ----

    pub fn add_excluded_repo(&mut self, org: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inputs) = self.org_inputs.get(&org) else {
            return;
        };
        let Some(repo) = excluded_name(&org, &inputs.excluded.read(cx).value()) else {
            return;
        };
        Self::clear(&inputs.excluded.clone(), window, cx);
        self.write(
            "Exclude repository",
            Effect::Searches,
            move |core| core.settings().add_excluded_repo(&org, &repo),
            |_, _, _| {},
            cx,
        );
    }

    pub fn remove_excluded_repo(&mut self, org: String, repo: String, cx: &mut Context<Self>) {
        self.write(
            "Remove excluded repository",
            Effect::Searches,
            move |core| core.settings().remove_excluded_repo(&org, &repo),
            |_, _, _| {},
            cx,
        );
    }

    /// `repoStore.removeRepo`.
    pub fn remove_tracked_repo(&mut self, id: i64, cx: &mut Context<Self>) {
        self.write(
            "Remove repository",
            Effect::Lists,
            move |core| core.repos().remove_repo(id),
            |_, _, _| {},
            cx,
        );
    }

    // ---- Flag rules ----

    /// The rule type button: switches between keyword and size, clearing both inputs.
    pub fn toggle_rule_kind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rule_kind = match self.rule_kind {
            FlagRuleType::Keyword => FlagRuleType::Size,
            FlagRuleType::Size => FlagRuleType::Keyword,
        };
        Self::clear(&self.keyword_input.clone(), window, cx);
        Self::clear(&self.size_input.clone(), window, cx);
        cx.notify();
    }

    pub fn cycle_size_op(&mut self, cx: &mut Context<Self>) {
        self.size_op = next_size_op(self.size_op);
        cx.notify();
    }

    /// The rule the inputs describe, if it may be added (the Add button's `disabled`).
    fn pending_rule(&self, cx: &App) -> Option<NewFlagRule> {
        match self.rule_kind {
            FlagRuleType::Keyword => {
                let keyword = self.keyword_input.read(cx).value().trim().to_string();
                (!keyword.is_empty()).then(|| NewFlagRule::keyword(&keyword))
            }
            FlagRuleType::Size => size_value(&self.size_input.read(cx).value())
                .map(|value| NewFlagRule::size(self.size_op, value)),
        }
    }

    /// `addRule` with the form's rule; the form keeps its type and operator.
    pub fn add_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rule) = self.pending_rule(cx) else {
            return;
        };
        let input = match self.rule_kind {
            FlagRuleType::Keyword => self.keyword_input.clone(),
            FlagRuleType::Size => self.size_input.clone(),
        };
        Self::clear(&input, window, cx);
        self.write(
            "Add flag rule",
            Effect::Lists,
            move |core| core.flags().add_rule("", rule).map(drop),
            |_, _, _| {},
            cx,
        );
    }

    pub fn toggle_rule(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(rule) = self.data.rules.iter_mut().find(|r| r.id == id) {
            rule.enabled = !rule.enabled;
        }
        cx.notify();
        self.write(
            "Update flag rule",
            Effect::Lists,
            move |core| core.flags().toggle_rule("", &id).map(drop),
            |_, _, _| {},
            cx,
        );
    }

    pub fn remove_rule(&mut self, id: String, cx: &mut Context<Self>) {
        self.write(
            "Remove flag rule",
            Effect::Lists,
            move |core| core.flags().remove_rule("", &id).map(drop),
            |_, _, _| {},
            cx,
        );
    }

    /// Creates the add inputs for newly listed orgs and drops those of removed ones.
    fn sync_org_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let orgs: HashSet<&str> = self.data.orgs.iter().map(|o| o.org.as_str()).collect();
        self.org_inputs.retain(|org, _| orgs.contains(org.as_str()));
        let missing: Vec<String> = orgs
            .into_iter()
            .filter(|org| !self.org_inputs.contains_key(*org))
            .map(str::to_string)
            .collect();
        for org in missing {
            let kind = PriorityKind::default();
            let priority = cx.new(|cx| InputState::new(window, cx).placeholder(kind.placeholder()));
            let excluded = cx.new(|cx| InputState::new(window, cx).placeholder("repository name"));
            let subscribe = |submit: fn(&mut Self, String, &mut Window, &mut Context<Self>),
                             input: &Entity<InputState>,
                             org: String,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
                cx.subscribe_in(
                    input,
                    window,
                    move |this, _, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } => submit(this, org.clone(), window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    },
                )
            };
            let subscriptions = [
                subscribe(Self::add_priority, &priority, org.clone(), window, cx),
                subscribe(Self::add_excluded_repo, &excluded, org.clone(), window, cx),
            ];
            self.org_inputs.insert(
                org,
                OrgInputs {
                    priority,
                    priority_kind: kind,
                    excluded,
                    _subscriptions: subscriptions,
                },
            );
        }
    }

    // ---- Rendering ----

    fn section(&self) -> gpui::Div {
        div().flex().flex_col().gap_4()
    }

    fn render_orgs(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let blank = self.org_input.read(cx).value().trim().is_empty();
        let list = if self.data.orgs.is_empty() {
            empty(
                "No organizations tracked. Add one above to manage its teams.",
                p,
            )
            .into_any_element()
        } else {
            list(self.data.orgs.iter().map(|org| {
                let name = org.org.clone();
                let syncing = self.is_syncing(&org.org);
                let teams = org.teams.len();
                let status = if syncing {
                    "Syncing teams\u{2026}".to_string()
                } else {
                    format!("{teams} team{}", if teams == 1 { "" } else { "s" })
                };
                list_item(p)
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(org.org.clone()),
                            )
                            .child(help(status, TEXT_XS, p)),
                    )
                    .child(icon_button(
                        format!("tracking-org-remove-{}", org.org),
                        Icon::default().path(AppIcon::Trash2.path()),
                        p,
                        false,
                        true,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.remove_org(name.clone(), cx)
                        }),
                    ))
            }))
            .into_any_element()
        };
        self.section()
            .child(section_header(
                Icon::new(IconName::GitHub),
                "Organizations",
                p,
            ))
            .child(help(
                "Organizations whose teams, priority reviewers and excluded repositories you \
                 manage below. Adding one fetches your teams in it from GitHub.",
                TEXT_SM,
                p,
            ))
            .child(add_row(
                text_input(&self.org_input, "tracking-org-input".into()),
                add_button(
                    "tracking-org-add".into(),
                    blank,
                    p,
                    cx.listener(|this, _: &ClickEvent, window, cx| this.add_org(window, cx)),
                ),
            ))
            .child(list)
    }

    fn render_teams(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let body: Vec<gpui::AnyElement> = self
            .data
            .orgs
            .iter()
            .map(|org| {
                let syncing = self.is_syncing(&org.org);
                let name = org.org.clone();
                let teams = if org.teams.is_empty() {
                    empty("No teams found. Click Sync to fetch from GitHub.", p).into_any_element()
                } else {
                    list(org.teams.iter().map(|team| {
                        let (org_name, slug) = (org.org.clone(), team.team_slug.clone());
                        let id = format!("tracking-team-{}-{}", org.org, team.team_slug);
                        list_item(p)
                            .child(
                                div()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(TEXT_SM))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(team.team_name.clone()),
                                    )
                                    .child(help(
                                        format!("@{}/{}", org.org, team.team_slug),
                                        TEXT_XS,
                                        p,
                                    )),
                            )
                            .child(
                                div()
                                    .debug_selector({
                                        let id = id.clone();
                                        move || id.clone()
                                    })
                                    .child(
                                        Switch::new(SharedString::from(id))
                                            .checked(team.enabled)
                                            .on_click(cx.listener(
                                                move |this, checked: &bool, _, cx| {
                                                    this.set_team_enabled(
                                                        org_name.clone(),
                                                        slug.clone(),
                                                        *checked,
                                                        cx,
                                                    )
                                                },
                                            )),
                                    ),
                            )
                    }))
                    .into_any_element()
                };
                let selector = format!("tracking-sync-{}", org.org);
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(org_heading(&org.org))
                            .child(
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .rounded_md()
                                    .px_2()
                                    .py_1()
                                    .text_size(px(TEXT_XS))
                                    .text_color(p.muted)
                                    .map(|el| {
                                        if syncing {
                                            el.opacity(0.5)
                                        } else {
                                            el.cursor_pointer()
                                                .hover(move |s| s.bg(p.selected).text_color(p.text))
                                        }
                                    })
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.sync_teams(name.clone(), cx)
                                    }))
                                    .child(
                                        Icon::default()
                                            .path(AppIcon::RefreshCw.path())
                                            .size(px(12.)),
                                    )
                                    .child(if syncing { "Syncing" } else { "Sync" }),
                            ),
                    )
                    .child(teams)
                    .into_any_element()
            })
            .collect();
        self.section()
            .child(section_header(
                Icon::default().path(AppIcon::Users.path()),
                "Teams",
                p,
            ))
            .child(help(
                "Enable the teams whose review requests you want to track. Disabled teams are \
                 excluded from the poller and team review request views.",
                TEXT_SM,
                p,
            ))
            .children(body)
    }

    fn render_priorities(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let body: Vec<gpui::AnyElement> = self
            .data
            .orgs
            .iter()
            .filter_map(|org| {
                let inputs = self.org_inputs.get(&org.org)?;
                let blank = inputs.priority.read(cx).value().trim().is_empty();
                let kind = inputs.priority_kind;
                let last = org.priorities.len().saturating_sub(1);
                let rows = if org.priorities.is_empty() {
                    empty("No priority reviewers configured.", p).into_any_element()
                } else {
                    list(org.priorities.iter().enumerate().map(|(index, entry)| {
                        let key = format!("{}-{}-{}", org.org, entry.kind, entry.name);
                        let target = (org.org.clone(), entry.name.clone(), entry.kind.clone());
                        let (up, down, remove) = (target.clone(), target.clone(), target);
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_md()
                            .border_1()
                            .border_color(p.border)
                            .bg(card_bg(p))
                            .px_3()
                            .py_2()
                            .child(
                                Icon::new(IconName::Star)
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .text_color(rgb(0xeab308)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(entry.name.clone()),
                            )
                            .child(pill(entry.kind.clone(), p))
                            .child(icon_button(
                                format!("tracking-priority-up-{key}"),
                                Icon::new(IconName::ChevronUp),
                                p,
                                index == 0,
                                false,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (org, name, kind) = up.clone();
                                    this.move_priority(org, name, kind, true, cx)
                                }),
                            ))
                            .child(icon_button(
                                format!("tracking-priority-down-{key}"),
                                Icon::new(IconName::ChevronDown),
                                p,
                                index == last,
                                false,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (org, name, kind) = down.clone();
                                    this.move_priority(org, name, kind, false, cx)
                                }),
                            ))
                            .child(icon_button(
                                format!("tracking-priority-remove-{key}"),
                                Icon::default().path(AppIcon::Trash2.path()),
                                p,
                                false,
                                true,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (org, name, kind) = remove.clone();
                                    this.remove_priority(org, name, kind, cx)
                                }),
                            ))
                    }))
                    .into_any_element()
                };
                let (kind_org, add_org) = (org.org.clone(), org.org.clone());
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(org_heading(&org.org))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(text_input(
                                    &inputs.priority,
                                    format!("tracking-priority-input-{}", org.org),
                                ))
                                .child(outline_button(
                                    format!("tracking-priority-kind-{}", org.org),
                                    Icon::default().path(AppIcon::Users.path()),
                                    kind.label(),
                                    p,
                                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.toggle_priority_kind(&kind_org, window, cx)
                                    }),
                                ))
                                .child(add_button(
                                    format!("tracking-priority-add-{}", org.org),
                                    blank,
                                    p,
                                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                                        this.add_priority(add_org.clone(), window, cx)
                                    }),
                                )),
                        )
                        .child(rows)
                        .into_any_element(),
                )
            })
            .collect();
        self.section()
            .child(section_header(
                Icon::new(IconName::Star),
                "Priority Reviewers",
                p,
            ))
            .child(help(
                "PRs from prioritised users or teams are surfaced first in the Review Requests \
                 view and marked with a visual indicator.",
                TEXT_SM,
                p,
            ))
            .children(body)
    }

    fn render_excluded(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let body: Vec<gpui::AnyElement> = self
            .data
            .orgs
            .iter()
            .filter_map(|org| {
                let inputs = self.org_inputs.get(&org.org)?;
                let blank = excluded_name(&org.org, &inputs.excluded.read(cx).value()).is_none();
                let rows = if org.excluded.is_empty() {
                    empty("No repositories excluded.", p).into_any_element()
                } else {
                    list(org.excluded.iter().map(|repo| {
                        let target = (org.org.clone(), repo.clone());
                        list_item(p)
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .child(format!("{}/{repo}", org.org)),
                            )
                            .child(icon_button(
                                format!("tracking-excluded-remove-{}-{repo}", org.org),
                                Icon::default().path(AppIcon::Trash2.path()),
                                p,
                                false,
                                true,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let (org, repo) = target.clone();
                                    this.remove_excluded_repo(org, repo, cx)
                                }),
                            ))
                    }))
                    .into_any_element()
                };
                let add_org = org.org.clone();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(org_heading(&org.org))
                        .child(add_row(
                            text_input(
                                &inputs.excluded,
                                format!("tracking-excluded-input-{}", org.org),
                            ),
                            add_button(
                                format!("tracking-excluded-add-{}", org.org),
                                blank,
                                p,
                                cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.add_excluded_repo(add_org.clone(), window, cx)
                                }),
                            ),
                        ))
                        .child(rows)
                        .into_any_element(),
                )
            })
            .collect();
        self.section()
            .child(section_header(
                Icon::new(IconName::EyeOff),
                "Excluded Repositories",
                p,
            ))
            .child(help(
                "Pull requests from these repositories are left out of the organization's \
                 searches.",
                TEXT_SM,
                p,
            ))
            .children(body)
    }

    fn render_repos(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.data.repos.is_empty() {
            empty("No repositories tracked.", p).into_any_element()
        } else {
            list(self.data.repos.iter().map(|repo| {
                let id = repo.id;
                list_item(p)
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(TEXT_SM))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("{}/{}", repo.repo_owner, repo.repo_name)),
                            )
                            .child(help(repo.local_path.clone(), TEXT_XS, p).truncate()),
                    )
                    .child(icon_button(
                        format!("tracking-repo-remove-{id}"),
                        Icon::default().path(AppIcon::Trash2.path()),
                        p,
                        false,
                        true,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.remove_tracked_repo(id, cx)
                        }),
                    ))
            }))
            .into_any_element()
        };
        self.section()
            .child(section_header(
                Icon::default().path(AppIcon::FolderGit2.path()),
                "Tracked Repositories",
                p,
            ))
            .child(help(
                "Local clones linked to their GitHub repositories. Removing one stops tracking \
                 it; the folder is left untouched.",
                TEXT_SM,
                p,
            ))
            .child(body)
    }

    fn render_rules(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let keyword = self.rule_kind == FlagRuleType::Keyword;
        let disabled = self.pending_rule(cx).is_none();
        let mut form = div().flex().items_center().gap_2().child(outline_button(
            "flag-rule-kind".to_string(),
            Icon::new(IconName::TriangleAlert),
            if keyword { "Keyword" } else { "Size" },
            p,
            cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_rule_kind(window, cx)),
        ));
        form = if keyword {
            form.child(text_input(&self.keyword_input, "flag-keyword-input".into()))
        } else {
            form.child(outline_button(
                "flag-size-op".to_string(),
                None::<Icon>,
                size_op_label(self.size_op),
                p,
                cx.listener(|this, _: &ClickEvent, _, cx| this.cycle_size_op(cx)),
            ))
            .child(
                div()
                    .w(px(96.))
                    .debug_selector(|| "flag-size-input".into())
                    .child(Input::new(&self.size_input)),
            )
        };
        form = form.child(add_button(
            "flag-rule-add".into(),
            disabled,
            p,
            cx.listener(|this, _: &ClickEvent, window, cx| this.add_rule(window, cx)),
        ));

        let rules = if self.data.rules.is_empty() {
            empty(
                "No flag rules configured. Add one above to start flagging PRs.",
                p,
            )
            .into_any_element()
        } else {
            list(self.data.rules.iter().enumerate().map(|(index, rule)| {
                let (toggle_id, remove_id) = (rule.id.clone(), rule.id.clone());
                let enabled = rule.enabled;
                let text_color = if enabled { p.text } else { p.muted };
                let description = match rule.kind {
                    FlagRuleType::Keyword => div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child("keyword:")
                        .child(code(rule.keyword.clone().unwrap_or_default(), TEXT_XS, p)),
                    FlagRuleType::Size => div().child(format!(
                        "size {} {} lines",
                        rule.size_op.unwrap_or(SizeOp::Eq).symbol(),
                        rule.size_value.map_or_else(String::new, |v| v.to_string())
                    )),
                };
                let switch_id = format!("flag-rule-toggle-{index}");
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(card_bg(p))
                    .px_3()
                    .py_2()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(px(14.))
                            .flex_shrink_0()
                            .text_color(if enabled {
                                rgb(0xef4444).into()
                            } else {
                                p.muted.opacity(0.4)
                            }),
                    )
                    .child(
                        description
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_SM))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_color)
                            .when(!enabled, |el| el.line_through()),
                    )
                    .child(pill(
                        match rule.kind {
                            FlagRuleType::Keyword => "keyword",
                            FlagRuleType::Size => "size",
                        },
                        p,
                    ))
                    .child(
                        div()
                            .debug_selector({
                                let id = switch_id.clone();
                                move || id.clone()
                            })
                            .child(
                                Switch::new(SharedString::from(switch_id))
                                    .checked(enabled)
                                    .on_click(cx.listener(move |this, _: &bool, _, cx| {
                                        this.toggle_rule(toggle_id.clone(), cx)
                                    })),
                            ),
                    )
                    .child(icon_button(
                        format!("flag-rule-remove-{index}"),
                        Icon::default().path(AppIcon::Trash2.path()),
                        p,
                        false,
                        true,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.remove_rule(remove_id.clone(), cx)
                        }),
                    ))
            }))
            .into_any_element()
        };

        self.section()
            .child(section_header(
                Icon::new(IconName::TriangleAlert),
                "Flagged PR Rules",
                p,
            ))
            .child(help(
                "PRs matching enabled rules are highlighted with a red border and aggregated in \
                 the Flagged tab. Keywords are matched case-insensitively against title, body, \
                 branch, and labels. Size is additions + deletions.",
                TEXT_SM,
                p,
            ))
            .child(card(p).child(form))
            .child(rules)
    }
}

#[cfg(test)]
impl TrackingSettings {
    /// The number of the newest reload applied.
    pub(crate) fn applied(&self) -> u64 {
        self.applied
    }

    /// Lands a reload numbered `seq` after a team change, as a write's would.
    pub(crate) fn land_team_reload(
        &mut self,
        seq: u64,
        data: Tracking,
        lists: (ListSettings, i64),
        cx: &mut Context<Self>,
    ) {
        let written = Written {
            result: Ok(()),
            data: Ok(data),
            lists,
            seq,
        };
        self.apply(written, Effect::Teams, cx);
    }
}

impl Render for TrackingSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_org_inputs(window, cx);
        let p = Palette::current(cx);
        let signed_in = self.state.read(cx).viewer.is_some();
        let mut sections = div()
            .debug_selector(|| "settings-tracking".into())
            .flex()
            .flex_col()
            .gap_6()
            .child(self.render_orgs(p, cx));
        sections = if signed_in && !self.data.orgs.is_empty() {
            sections
                .child(self.render_teams(p, cx))
                .child(self.render_priorities(p, cx))
                .child(self.render_excluded(p, cx))
        } else {
            sections.child(
                empty(
                    "Connect your GitHub account and add an organization to manage teams.",
                    p,
                )
                .py_6()
                .text_size(px(TEXT_SM)),
            )
        };
        sections
            .child(self.render_repos(p, cx))
            .child(self.render_rules(p, cx))
    }
}

/// An org's name above its list.
fn org_heading(org: &str) -> gpui::Div {
    div()
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .child(org.to_string())
}

fn text_input(input: &Entity<InputState>, selector: String) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .debug_selector(move || selector.clone())
        .child(Input::new(input))
}

fn add_row(input: gpui::Div, button: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(input)
        .child(button)
}

/// `bg-secondary` Add button; disabled while there is nothing valid to add.
fn add_button(
    id: String,
    disabled: bool,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .rounded_md()
        .bg(p.raised)
        .px_3()
        .py(px(6.))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .map(|el| {
            if disabled {
                el.opacity(0.5)
            } else {
                el.cursor_pointer().hover(move |s| s.bg(p.selected))
            }
        })
        .when(!disabled, |el| el.on_click(on_click))
        .child(Icon::new(IconName::Plus).size(px(14.)))
        .child("Add")
}

/// The bordered toggle buttons: priority type, rule type and size operator.
fn outline_button(
    id: String,
    icon: impl Into<Option<Icon>>,
    label: &'static str,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(card_bg(p))
        .px(px(10.))
        .py(px(5.))
        .text_size(px(TEXT_SM))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(p.selected))
        .on_click(on_click)
        .children(icon.into().map(|icon| icon.size(px(14.))))
        .child(label)
}

/// A small icon-only button; `destructive` turns red on hover.
fn icon_button(
    id: String,
    icon: Icon,
    p: Palette,
    disabled: bool,
    destructive: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = id.clone();
    let hover = if destructive { p.deleted } else { p.text };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .rounded_sm()
        .p(px(2.))
        .text_color(p.muted)
        .map(|el| {
            if disabled {
                el.opacity(0.3)
            } else {
                el.cursor_pointer().hover(move |s| s.text_color(hover))
            }
        })
        .when(!disabled, |el| el.on_click(on_click))
        .child(icon.size(px(14.)))
}

fn list<E: IntoElement>(items: impl Iterator<Item = E>) -> gpui::Div {
    div().flex().flex_col().gap_1().children(items)
}

/// `rounded-md border border-border bg-card px-4 py-2`.
fn list_item(p: Palette) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .rounded_md()
        .border_1()
        .border_color(p.border)
        .bg(card_bg(p))
        .px_4()
        .py_2()
}

/// The dashed empty-state box.
fn empty(text: &'static str, p: Palette) -> gpui::Div {
    div()
        .rounded_md()
        .border_1()
        .border_dashed()
        .border_color(p.border)
        .px_4()
        .py_4()
        .flex()
        .justify_center()
        .text_size(px(TEXT_XS))
        .text_color(p.muted)
        .child(text)
}

/// The muted `type` tag on priority and rule rows.
fn pill(text: impl Into<SharedString>, p: Palette) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .rounded_sm()
        .bg(p.raised)
        .px(px(6.))
        .py(px(2.))
        .font_family(CODE_FONT_FAMILY)
        .text_size(px(10.))
        .text_color(p.muted)
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excluded_names_drop_the_org_prefix_and_reject_paths() {
        let name = |text| excluded_name("acme", text);
        assert_eq!(name(" legacy ").as_deref(), Some("legacy"));
        assert_eq!(name("acme/legacy").as_deref(), Some("legacy"));
        assert_eq!(name("ACME/legacy").as_deref(), Some("legacy"));
        assert_eq!(name("other/legacy"), None);
        assert_eq!(name("acme/a/b"), None);
        assert_eq!(name("acme/"), None);
        assert_eq!(name("my repo"), None);
        assert_eq!(name("  "), None);
    }

    #[test]
    fn size_values_follow_parse_int_and_reject_negatives() {
        assert_eq!(size_value("500"), Some(500));
        assert_eq!(size_value("12abc"), Some(12));
        assert_eq!(size_value("0"), Some(0));
        assert_eq!(size_value("-1"), None);
        assert_eq!(size_value(""), None);
        assert_eq!(
            next_size_op(next_size_op(next_size_op(SizeOp::Gt))),
            SizeOp::Gt
        );
    }
}
