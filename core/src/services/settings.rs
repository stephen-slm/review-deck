//! Port of Go's `internal/services/settings.go` and `settings_helpers.go`, plus the typed
//! settings the React `settingsStore`, `prStore` and `repoStore` kept, with the same
//! defaults, limits and stored formats so the Wails build reads the same values.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::pr_size::PrSizeThresholds;
use crate::Result;
use crate::github::models::Label;
use crate::storage::{Db, ReviewPriority, TrackedTeam};

/// Users filtered by default from comments and reviews (`DEFAULT_FILTERED_*_USERS`).
pub const DEFAULT_FILTERED_USERS: [&str; 2] =
    ["copilot-pull-request-reviewer[bot]", "github-actions[bot]"];

pub const DEFAULT_CACHE_TTL_MINUTES: i64 = 5;
pub const DEFAULT_POLL_INTERVAL_MINUTES: i64 = 5;
pub const DEFAULT_PR_REFRESH_INTERVAL_SECONDS: i64 = 30;
pub const DEFAULT_AI_REVIEW_TIMEOUT_MINUTES: i64 = 5;
pub const DEFAULT_PR_PAGE_SIZE: i64 = 25;
pub const DEFAULT_REVIEW_MAX_AGE_DAYS: i64 = 7;

/// The theme preference (`ThemeChoice`). Stored as `system`, `light` or `dark`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "system" => Some(Theme::System),
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }
}

/// A review comment template (`{ name, body }` in `review_templates`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewTemplate {
    pub name: String,
    pub body: String,
}

/// Application settings (Go's `SettingsService` plus the React stores' typed settings).
pub struct SettingsService<'a> {
    db: &'a Db,
}

impl<'a> SettingsService<'a> {
    pub(crate) fn new(db: &'a Db) -> Self {
        Self { db }
    }

    // ---- Generic access (Go's GetSetting / SetSetting) ----

    /// A setting's raw value, or `None` when unset.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        self.db.get_setting(key)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db.set_setting(key, value)
    }

    /// A setting's value, treating unset and read errors as empty (how the React stores'
    /// `catch` blocks behaved).
    fn raw(&self, key: &str) -> String {
        self.db.get_setting(key).ok().flatten().unwrap_or_default()
    }

    fn get_bool(&self, key: &str) -> bool {
        self.raw(key) == "true"
    }

    fn set_bool(&self, key: &str, enabled: bool) -> Result<()> {
        self.db
            .set_setting(key, if enabled { "true" } else { "false" })
    }

    // ---- Organisations, teams, priorities, excluded repos, labels (Go SettingsService) ----

    pub fn get_tracked_orgs(&self) -> Result<Vec<String>> {
        self.db.get_tracked_orgs()
    }

    pub fn add_tracked_org(&self, org: &str) -> Result<()> {
        self.db.add_tracked_org(org)
    }

    pub fn remove_tracked_org(&self, org: &str) -> Result<()> {
        self.db.remove_tracked_org(org)
    }

    /// Every tracked team for an org, enabled or not.
    pub fn get_tracked_teams(&self, org: &str) -> Result<Vec<TrackedTeam>> {
        self.db.get_tracked_teams(org)
    }

    pub fn set_team_enabled(&self, org: &str, slug: &str, enabled: bool) -> Result<()> {
        self.db.set_team_enabled(org, slug, enabled)
    }

    /// An org's review priorities, highest first.
    pub fn get_review_priorities(&self, org: &str) -> Result<Vec<ReviewPriority>> {
        self.db.get_review_priorities(org)
    }

    pub fn add_review_priority(&self, org: &str, name: &str, kind: &str) -> Result<()> {
        self.db.add_review_priority(org, name, kind)
    }

    pub fn remove_review_priority(&self, org: &str, name: &str, kind: &str) -> Result<()> {
        self.db.remove_review_priority(org, name, kind)
    }

    pub fn update_review_priority_order(
        &self,
        org: &str,
        name: &str,
        kind: &str,
        priority: i64,
    ) -> Result<()> {
        self.db
            .update_review_priority_order(org, name, kind, priority)
    }

    /// Swap a priority with its neighbour (`settingsStore.movePriority`). Priorities are
    /// ordered highest first, so `up` swaps with the previous entry. Does nothing at the
    /// ends of the list or for an unknown entry.
    pub fn move_review_priority(&self, org: &str, name: &str, kind: &str, up: bool) -> Result<()> {
        let priorities = self.db.get_review_priorities(org)?;
        let Some(idx) = priorities
            .iter()
            .position(|p| p.name == name && p.kind == kind)
        else {
            return Ok(());
        };
        let swap_idx = if up {
            idx.checked_sub(1)
        } else {
            Some(idx + 1)
        };
        let Some(swap) = swap_idx.and_then(|i| priorities.get(i)) else {
            return Ok(());
        };
        let current = &priorities[idx];
        self.db
            .update_review_priority_order(org, &current.name, &current.kind, swap.priority)?;
        self.db
            .update_review_priority_order(org, &swap.name, &swap.kind, current.priority)
    }

    pub fn get_excluded_repos(&self, org: &str) -> Result<Vec<String>> {
        self.db.get_excluded_repos(org)
    }

    pub fn add_excluded_repo(&self, org: &str, repo: &str) -> Result<()> {
        self.db.add_excluded_repo(org, repo)
    }

    pub fn remove_excluded_repo(&self, org: &str, repo: &str) -> Result<()> {
        self.db.remove_excluded_repo(org, repo)
    }

    /// Labels cached in the database for a repo.
    pub fn get_cached_repo_labels(&self, owner: &str, repo: &str) -> Result<Vec<Label>> {
        self.db.get_repo_labels(owner, repo)
    }

    // ---- Go helpers (settings_helpers.go) ----

    /// `filter_bots`: exclude bot-authored PRs from searches (default false).
    pub fn filter_bots(&self) -> bool {
        self.get_bool("filter_bots")
    }

    pub fn set_filter_bots(&self, enabled: bool) -> Result<()> {
        self.set_bool("filter_bots", enabled)
    }

    /// `review_max_age_days`, clamped to 1..=90, defaulting to 7.
    pub fn review_max_age_days(&self) -> i64 {
        match go_atoi(&self.raw("review_max_age_days")) {
            Some(days) if days >= 1 => days.min(90),
            _ => DEFAULT_REVIEW_MAX_AGE_DAYS,
        }
    }

    pub fn set_review_max_age_days(&self, days: i64) -> Result<()> {
        self.db
            .set_setting("review_max_age_days", &days.to_string())
    }

    /// `ai_review_timeout_minutes` (Go's `aiReviewTimeout`): 1..=60, default 5.
    pub fn ai_review_timeout(&self) -> Duration {
        Duration::from_secs(self.ai_review_timeout_minutes() as u64 * 60)
    }

    pub fn ai_review_timeout_minutes(&self) -> i64 {
        match go_atoi(&self.raw("ai_review_timeout_minutes")) {
            Some(minutes) if minutes >= 1 => minutes.min(60),
            _ => DEFAULT_AI_REVIEW_TIMEOUT_MINUTES,
        }
    }

    /// Store the AI review timeout, rounded and clamped to 1..=60 (`setAiReviewTimeout`).
    pub fn set_ai_review_timeout_minutes(&self, minutes: f64) -> Result<()> {
        if !minutes.is_finite() {
            return Ok(());
        }
        let clamped = clamp_round(minutes, 1, 60);
        self.db
            .set_setting("ai_review_timeout_minutes", &clamped.to_string())
    }

    /// Excluded repos for an org as `org/repo` (Go's `excludedReposForOrg`); empty on error.
    pub fn excluded_repos_for_org(&self, org: &str) -> Vec<String> {
        self.db
            .get_excluded_repos(org)
            .map(|repos| repos.into_iter().map(|r| format!("{org}/{r}")).collect())
            .unwrap_or_default()
    }

    /// Every tracked org's excluded repos as `org/repo`, in org order; empty on error.
    pub fn excluded_repos_for_tracked_orgs(&self) -> Vec<String> {
        self.get_tracked_orgs()
            .unwrap_or_default()
            .iter()
            .flat_map(|org| self.excluded_repos_for_org(org))
            .collect()
    }

    // ---- Filters ----

    pub fn hide_stacked_prs(&self) -> bool {
        self.get_bool("hide_stacked_prs")
    }

    pub fn set_hide_stacked_prs(&self, enabled: bool) -> Result<()> {
        self.set_bool("hide_stacked_prs", enabled)
    }

    pub fn hide_draft_prs(&self) -> bool {
        self.get_bool("hide_draft_prs")
    }

    pub fn set_hide_draft_prs(&self, enabled: bool) -> Result<()> {
        self.set_bool("hide_draft_prs", enabled)
    }

    /// `reviews_just_me`: show only direct review requests on the Reviews page.
    pub fn reviews_just_me(&self) -> bool {
        self.get_bool("reviews_just_me")
    }

    pub fn set_reviews_just_me(&self, enabled: bool) -> Result<()> {
        self.set_bool("reviews_just_me", enabled)
    }

    /// The legacy `hide_copilot_reviews` flag, superseded by the filtered-user lists.
    pub fn hide_copilot_reviews(&self) -> bool {
        self.get_bool("hide_copilot_reviews")
    }

    /// Users whose comments are hidden on the PR detail page (`filtered_comment_users`).
    pub fn filtered_comment_users(&self) -> Vec<String> {
        self.filtered_users("filtered_comment_users")
    }

    pub fn set_filtered_comment_users(&self, users: &[String]) -> Result<()> {
        self.set_json("filtered_comment_users", users)
    }

    /// Users whose reviews are hidden on the PR detail page and whose PRs are hidden on
    /// the Reviews page (`filtered_review_users`).
    pub fn filtered_review_users(&self) -> Vec<String> {
        self.filtered_users("filtered_review_users")
    }

    pub fn set_filtered_review_users(&self, users: &[String]) -> Result<()> {
        self.set_json("filtered_review_users", users)
    }

    /// `loadFiltered*Users`: the stored JSON array, else the defaults. When the legacy
    /// `hide_copilot_reviews` flag is on, the defaults are written to the key.
    fn filtered_users(&self, key: &str) -> Vec<String> {
        let raw = self.raw(key);
        if !raw.is_empty()
            && let Ok(users) = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
        {
            return strings(&users);
        }
        let defaults: Vec<String> = DEFAULT_FILTERED_USERS
            .iter()
            .map(|s| s.to_string())
            .collect();
        if self.hide_copilot_reviews() {
            let _ = self.set_json(key, &defaults);
        }
        defaults
    }

    // ---- Hidden PRs (prStore) ----

    /// Node IDs of PRs the user dismissed (`hidden_prs`, a JSON array), in insertion order.
    /// Non-string entries are skipped.
    pub fn hidden_prs(&self) -> Vec<String> {
        strings(&self.hidden_raw())
    }

    /// The stored array as raw values, so entries that are not strings survive writes.
    fn hidden_raw(&self) -> Vec<serde_json::Value> {
        serde_json::from_str(&self.raw("hidden_prs")).unwrap_or_default()
    }

    pub fn hide_pr(&self, node_id: &str) -> Result<Vec<String>> {
        let mut hidden = self.hidden_raw();
        if !hidden.iter().any(|v| v.as_str() == Some(node_id)) {
            hidden.push(node_id.into());
        }
        self.set_json("hidden_prs", &hidden)?;
        Ok(strings(&hidden))
    }

    pub fn unhide_pr(&self, node_id: &str) -> Result<Vec<String>> {
        let mut hidden = self.hidden_raw();
        hidden.retain(|v| v.as_str() != Some(node_id));
        self.set_json("hidden_prs", &hidden)?;
        Ok(strings(&hidden))
    }

    pub fn clear_all_hidden_prs(&self) -> Result<()> {
        self.db.set_setting("hidden_prs", "[]")
    }

    // ---- Appearance and intervals ----

    /// `theme`, defaulting to `system` for unset or unknown values.
    pub fn theme(&self) -> Theme {
        Theme::parse(&self.raw("theme")).unwrap_or_default()
    }

    pub fn set_theme(&self, theme: Theme) -> Result<()> {
        self.db.set_setting("theme", theme.as_str())
    }

    /// `cache_ttl_minutes`: how long fetched lists stay fresh (default 5, at least 1).
    pub fn cache_ttl_minutes(&self) -> i64 {
        match js_parse_int(&self.raw("cache_ttl_minutes")) {
            Some(minutes) if minutes >= 1 => minutes,
            _ => DEFAULT_CACHE_TTL_MINUTES,
        }
    }

    /// Store the cache TTL rounded and clamped to 1..=60; returns the stored value.
    pub fn set_cache_ttl_minutes(&self, minutes: f64) -> Result<i64> {
        let clamped = clamp_round(minutes, 1, 60);
        self.db
            .set_setting("cache_ttl_minutes", &clamped.to_string())?;
        Ok(clamped)
    }

    /// `poll_interval_minutes` (default 5, at least 1).
    pub fn poll_interval_minutes(&self) -> i64 {
        match js_parse_int(&self.raw("poll_interval_minutes")) {
            Some(minutes) if minutes >= 1 => minutes,
            _ => DEFAULT_POLL_INTERVAL_MINUTES,
        }
    }

    /// Store the poll interval clamped to 1..=60; returns the stored value. Use
    /// [`super::Core::set_poll_interval`] to update the running poller too.
    pub fn set_poll_interval_minutes(&self, minutes: i64) -> Result<i64> {
        let clamped = minutes.clamp(1, 60);
        self.db
            .set_setting("poll_interval_minutes", &clamped.to_string())?;
        Ok(clamped)
    }

    /// `poller_enabled`: the poller runs unless this is exactly `false`.
    pub fn poller_enabled(&self) -> bool {
        self.raw("poller_enabled") != "false"
    }

    pub fn set_poller_enabled(&self, enabled: bool) -> Result<()> {
        self.set_bool("poller_enabled", enabled)
    }

    /// `pr_refresh_interval_seconds`: PR detail auto-refresh (default 30, at least 10).
    pub fn pr_refresh_interval_seconds(&self) -> i64 {
        match js_parse_int(&self.raw("pr_refresh_interval_seconds")) {
            Some(seconds) if seconds >= 10 => seconds,
            _ => DEFAULT_PR_REFRESH_INTERVAL_SECONDS,
        }
    }

    /// Store the refresh interval rounded and clamped to 10..=300; returns the stored value.
    pub fn set_pr_refresh_interval_seconds(&self, seconds: f64) -> Result<i64> {
        let clamped = clamp_round(seconds, 10, 300);
        self.db
            .set_setting("pr_refresh_interval_seconds", &clamped.to_string())?;
        Ok(clamped)
    }

    /// `pr_page_size`: PRs per page (default 25; stored values outside 5..=100 are ignored).
    pub fn pr_page_size(&self) -> i64 {
        match js_parse_int(&self.raw("pr_page_size")) {
            Some(size) if (5..=100).contains(&size) => size,
            _ => DEFAULT_PR_PAGE_SIZE,
        }
    }

    /// Store the page size rounded and clamped to 5..=100; returns the stored value.
    pub fn set_pr_page_size(&self, size: f64) -> Result<i64> {
        let clamped = clamp_round(size, 5, 100);
        self.db.set_setting("pr_page_size", &clamped.to_string())?;
        Ok(clamped)
    }

    /// `pr_size_thresholds`, or the defaults when unset or malformed.
    pub fn pr_size_thresholds(&self) -> PrSizeThresholds {
        serde_json::from_str(&self.raw("pr_size_thresholds")).unwrap_or_default()
    }

    pub fn set_pr_size_thresholds(&self, thresholds: &PrSizeThresholds) -> Result<()> {
        self.set_json("pr_size_thresholds", thresholds)
    }

    /// `review_templates`, or none when unset or malformed.
    pub fn review_templates(&self) -> Vec<ReviewTemplate> {
        serde_json::from_str(&self.raw("review_templates")).unwrap_or_default()
    }

    pub fn set_review_templates(&self, templates: &[ReviewTemplate]) -> Result<()> {
        self.set_json("review_templates", templates)
    }

    /// `my_prs_active_tab` (`open` or `merged`); the poller fetches merged PRs only when
    /// it is `merged`. Empty when unset.
    pub fn my_prs_active_tab(&self) -> String {
        self.raw("my_prs_active_tab")
    }

    pub fn set_my_prs_active_tab(&self, tab: &str) -> Result<()> {
        self.db.set_setting("my_prs_active_tab", tab)
    }

    /// `selected_repo_id` (`repoStore`): a positive repo ID, if one was stored.
    pub fn selected_repo_id(&self) -> Option<i64> {
        js_parse_int(&self.raw("selected_repo_id")).filter(|id| *id > 0)
    }

    pub fn set_selected_repo_id(&self, id: i64) -> Result<()> {
        self.db.set_setting("selected_repo_id", &id.to_string())
    }

    /// `source_base_path`: base directory for local checkouts.
    pub fn source_base_path(&self) -> String {
        self.raw("source_base_path")
    }

    pub fn set_source_base_path(&self, path: &str) -> Result<()> {
        self.db.set_setting("source_base_path", path)
    }

    // ---- AI prompts (empty = use the built-in default) ----

    pub fn ai_review_prompt(&self) -> String {
        self.raw("ai_review_prompt")
    }

    pub fn set_ai_review_prompt(&self, prompt: &str) -> Result<()> {
        self.set_prompt("ai_review_prompt", prompt)
    }

    pub fn ai_description_prompt(&self) -> String {
        self.raw("ai_description_prompt")
    }

    pub fn set_ai_description_prompt(&self, prompt: &str) -> Result<()> {
        self.set_prompt("ai_description_prompt", prompt)
    }

    pub fn ai_title_prompt(&self) -> String {
        self.raw("ai_title_prompt")
    }

    pub fn set_ai_title_prompt(&self, prompt: &str) -> Result<()> {
        self.set_prompt("ai_title_prompt", prompt)
    }

    /// A whitespace-only prompt is stored as empty so the default applies.
    fn set_prompt(&self, key: &str, prompt: &str) -> Result<()> {
        let value = if prompt.trim().is_empty() { "" } else { prompt };
        self.db.set_setting(key, value)
    }

    // ---- Auth ----

    pub fn github_token(&self) -> String {
        self.raw("github_token")
    }

    pub fn viewer_login(&self) -> String {
        self.raw("viewer_login")
    }

    pub fn viewer_name(&self) -> String {
        self.raw("viewer_name")
    }

    pub fn viewer_avatar(&self) -> String {
        self.raw("viewer_avatar")
    }

    /// Store `value` as JSON, as `JSON.stringify` writes it.
    fn set_json<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        self.db.set_setting(key, &serde_json::to_string(value)?)
    }
}

/// The string elements of a JSON array, skipping the rest.
fn strings(values: &[serde_json::Value]) -> Vec<String> {
    values
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Go's `strconv.Atoi`: optional sign and ASCII digits only.
pub(crate) fn go_atoi(s: &str) -> Option<i64> {
    s.parse().ok()
}

/// JavaScript's `parseInt(s, 10)`: skips leading whitespace and reads the longest
/// signed run of digits, ignoring what follows. `None` is `NaN`.
pub(crate) fn js_parse_int(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'-') => (-1, &s[1..]),
        Some(b'+') => (1, &s[1..]),
        _ => (1, s),
    };
    let digits: &str = &rest[..rest.bytes().take_while(u8::is_ascii_digit).count()];
    digits.parse::<i64>().ok().map(|n| sign * n)
}

/// `Math.max(lo, Math.min(hi, Math.round(v)))`. JavaScript rounds halves up.
fn clamp_round(v: f64, lo: i64, hi: i64) -> i64 {
    let rounded = (v + 0.5).floor();
    if rounded.is_nan() {
        return lo;
    }
    (rounded as i64).clamp(lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Db;

    fn db() -> Db {
        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        db
    }

    #[test]
    fn defaults_match_go_and_ts() {
        let db = db();
        let s = SettingsService::new(&db);
        assert!(!s.filter_bots());
        assert!(!s.hide_draft_prs());
        assert!(!s.hide_stacked_prs());
        assert!(!s.reviews_just_me());
        assert_eq!(s.review_max_age_days(), 7);
        assert_eq!(s.ai_review_timeout(), Duration::from_secs(300));
        assert_eq!(s.theme(), Theme::System);
        assert_eq!(s.cache_ttl_minutes(), 5);
        assert_eq!(s.poll_interval_minutes(), 5);
        assert_eq!(s.pr_refresh_interval_seconds(), 30);
        assert_eq!(s.pr_page_size(), 25);
        assert!(s.poller_enabled());
        assert_eq!(s.pr_size_thresholds(), PrSizeThresholds::default());
        assert!(s.review_templates().is_empty());
        assert!(s.hidden_prs().is_empty());
        assert_eq!(s.filtered_review_users(), DEFAULT_FILTERED_USERS);
        assert_eq!(s.filtered_comment_users(), DEFAULT_FILTERED_USERS);
        assert_eq!(s.selected_repo_id(), None);
    }

    #[test]
    fn review_max_age_days_clamps_like_go() {
        let db = db();
        let s = SettingsService::new(&db);
        for (stored, want) in [
            ("", 7),
            ("abc", 7),
            ("0", 7),
            ("-3", 7),
            ("1", 1),
            ("30", 30),
            ("90", 90),
            ("365", 90),
            (" 5", 7),
        ] {
            db.set_setting("review_max_age_days", stored).unwrap();
            assert_eq!(s.review_max_age_days(), want, "{stored:?}");
        }
    }

    #[test]
    fn ai_review_timeout_clamps_like_go() {
        let db = db();
        let s = SettingsService::new(&db);
        for (stored, want) in [("", 5), ("0", 5), ("12", 12), ("120", 60)] {
            db.set_setting("ai_review_timeout_minutes", stored).unwrap();
            assert_eq!(s.ai_review_timeout_minutes(), want, "{stored:?}");
        }
        s.set_ai_review_timeout_minutes(90.4).unwrap();
        assert_eq!(s.raw("ai_review_timeout_minutes"), "60");
        s.set_ai_review_timeout_minutes(f64::NAN).unwrap();
        assert_eq!(s.raw("ai_review_timeout_minutes"), "60", "NaN is ignored");
    }

    #[test]
    fn interval_setters_clamp_and_round_like_ts() {
        let db = db();
        let s = SettingsService::new(&db);
        assert_eq!(s.set_cache_ttl_minutes(0.0).unwrap(), 1);
        assert_eq!(s.set_cache_ttl_minutes(2.5).unwrap(), 3);
        assert_eq!(s.set_cache_ttl_minutes(600.0).unwrap(), 60);
        assert_eq!(s.cache_ttl_minutes(), 60);
        assert_eq!(s.set_pr_refresh_interval_seconds(5.0).unwrap(), 10);
        assert_eq!(s.set_pr_refresh_interval_seconds(1000.0).unwrap(), 300);
        assert_eq!(s.set_pr_page_size(3.0).unwrap(), 5);
        assert_eq!(s.set_pr_page_size(250.0).unwrap(), 100);
        assert_eq!(s.set_poll_interval_minutes(0).unwrap(), 1);
        assert_eq!(s.set_poll_interval_minutes(90).unwrap(), 60);

        // Loading uses parseInt and the TS lower bounds.
        db.set_setting("pr_page_size", "200").unwrap();
        assert_eq!(
            s.pr_page_size(),
            25,
            "out-of-range stored page size is ignored"
        );
        db.set_setting("cache_ttl_minutes", "15min").unwrap();
        assert_eq!(s.cache_ttl_minutes(), 15, "parseInt ignores trailing text");
        db.set_setting("pr_refresh_interval_seconds", "9").unwrap();
        assert_eq!(s.pr_refresh_interval_seconds(), 30);
    }

    #[test]
    fn filtered_users_parse_json_and_migrate_legacy_flag() {
        let db = db();
        let s = SettingsService::new(&db);
        s.set_filtered_review_users(&["bot-a".into()]).unwrap();
        assert_eq!(
            db.get_setting("filtered_review_users").unwrap().unwrap(),
            r#"["bot-a"]"#
        );
        assert_eq!(s.filtered_review_users(), ["bot-a"]);

        db.set_setting("filtered_review_users", "[]").unwrap();
        assert!(
            s.filtered_review_users().is_empty(),
            "an empty list is kept"
        );

        db.set_setting("filtered_review_users", "{not json")
            .unwrap();
        assert_eq!(s.filtered_review_users(), DEFAULT_FILTERED_USERS);
        assert_eq!(
            db.get_setting("filtered_review_users").unwrap().unwrap(),
            "{not json",
            "defaults are not persisted without the legacy flag"
        );

        db.set_setting("hide_copilot_reviews", "true").unwrap();
        assert_eq!(s.filtered_comment_users(), DEFAULT_FILTERED_USERS);
        assert_eq!(
            db.get_setting("filtered_comment_users").unwrap().unwrap(),
            r#"["copilot-pull-request-reviewer[bot]","github-actions[bot]"]"#
        );
    }

    #[test]
    fn hidden_prs_are_a_json_set() {
        let db = db();
        let s = SettingsService::new(&db);
        s.hide_pr("PR_1").unwrap();
        s.hide_pr("PR_2").unwrap();
        s.hide_pr("PR_1").unwrap();
        assert_eq!(
            db.get_setting("hidden_prs").unwrap().unwrap(),
            r#"["PR_1","PR_2"]"#
        );
        assert_eq!(s.unhide_pr("PR_1").unwrap(), ["PR_2"]);
        s.clear_all_hidden_prs().unwrap();
        assert_eq!(db.get_setting("hidden_prs").unwrap().unwrap(), "[]");
        db.set_setting("hidden_prs", "garbage").unwrap();
        assert!(s.hidden_prs().is_empty());
        db.set_setting("hidden_prs", r#"["PR_1",42,"PR_2"]"#)
            .unwrap();
        assert_eq!(s.hidden_prs(), ["PR_1", "PR_2"]);
        assert_eq!(s.unhide_pr("PR_1").unwrap(), ["PR_2"]);
        assert_eq!(
            db.get_setting("hidden_prs").unwrap().unwrap(),
            r#"[42,"PR_2"]"#,
            "malformed entries are kept"
        );
    }

    #[test]
    fn json_settings_use_ts_shapes() {
        let db = db();
        let s = SettingsService::new(&db);
        s.set_review_templates(&[ReviewTemplate {
            name: "LGTM".into(),
            body: "Looks good".into(),
        }])
        .unwrap();
        assert_eq!(
            db.get_setting("review_templates").unwrap().unwrap(),
            r#"[{"name":"LGTM","body":"Looks good"}]"#
        );
        s.set_pr_size_thresholds(&PrSizeThresholds::default())
            .unwrap();
        assert_eq!(
            db.get_setting("pr_size_thresholds").unwrap().unwrap(),
            r#"{"xs":10,"s":50,"m":200,"l":500,"xl":1000}"#
        );
        db.set_setting("pr_size_thresholds", r#"{"xs":1,"s":2}"#)
            .unwrap();
        assert_eq!(
            s.pr_size_thresholds(),
            PrSizeThresholds::default(),
            "incomplete"
        );
    }

    #[test]
    fn theme_and_prompts() {
        let db = db();
        let s = SettingsService::new(&db);
        db.set_setting("theme", "solarized").unwrap();
        assert_eq!(s.theme(), Theme::System);
        s.set_theme(Theme::Dark).unwrap();
        assert_eq!(s.theme(), Theme::Dark);
        s.set_ai_review_prompt("   ").unwrap();
        assert_eq!(db.get_setting("ai_review_prompt").unwrap().unwrap(), "");
        s.set_ai_title_prompt(" keep ").unwrap();
        assert_eq!(s.ai_title_prompt(), " keep ");
    }

    #[test]
    fn move_review_priority_swaps_neighbours() {
        let db = db();
        let s = SettingsService::new(&db);
        s.add_review_priority("acme", "a", "user").unwrap();
        s.add_review_priority("acme", "b", "user").unwrap();
        s.add_review_priority("acme", "c", "team").unwrap();
        let names = |s: &SettingsService| -> Vec<String> {
            s.get_review_priorities("acme")
                .unwrap()
                .into_iter()
                .map(|p| p.name)
                .collect()
        };
        assert_eq!(names(&s), ["c", "b", "a"]);
        s.move_review_priority("acme", "b", "user", true).unwrap();
        assert_eq!(names(&s), ["b", "c", "a"]);
        s.move_review_priority("acme", "b", "user", true).unwrap();
        assert_eq!(names(&s), ["b", "c", "a"], "the top entry cannot move up");
        s.move_review_priority("acme", "a", "user", false).unwrap();
        assert_eq!(
            names(&s),
            ["b", "c", "a"],
            "the bottom entry cannot move down"
        );
        s.move_review_priority("acme", "c", "team", false).unwrap();
        assert_eq!(names(&s), ["b", "a", "c"]);
    }

    #[test]
    fn js_parse_int_matches_js() {
        assert_eq!(js_parse_int("42"), Some(42));
        assert_eq!(js_parse_int("  -7x"), Some(-7));
        assert_eq!(js_parse_int("+3"), Some(3));
        assert_eq!(js_parse_int(""), None);
        assert_eq!(js_parse_int("x1"), None);
        assert_eq!(js_parse_int("3.9"), Some(3));
    }
}
