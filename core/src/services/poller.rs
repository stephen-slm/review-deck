//! Port of Go's `internal/services/poller.go`: a background thread that fetches the
//! viewer's PRs at an interval, caches them, records metrics, and reports changes.
//!
//! Go emitted Wails events (`poller:update` with a `PollResult`, `poller:notifications`
//! with `[]Notification`); here they are [`PollEvent`]s on an `mpsc` channel.
//!
//! Blocking HTTP calls cannot be cancelled, so [`Poller::stop`] takes effect at the next
//! check between calls; a stopped poll never emits or updates the previous snapshot.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::settings::{SettingsService, go_atoi};
use super::{Shared, instant_days_ago, local_date_days_ago, member_cache_fresh};
use crate::Error;
use crate::github::models::PullRequest;
use crate::github::{Client, GithubError};
use crate::storage::MetricsSnapshot;
use crate::time::GoTime;

/// Pause between GraphQL requests, to stay under GitHub's secondary rate limits.
pub const REQUEST_DELAY: Duration = Duration::from_millis(1500);

/// How often the org members cache is refreshed.
pub const MEMBER_SYNC_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Wait before the first poll, so the UI's initial fetches finish first.
const INITIAL_DELAY: Duration = Duration::from_secs(10);

/// What changed between two polls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationType {
    NewReviewRequest,
    PrMerged,
    PrApproved,
    ChangesRequested,
    CiFailed,
    CiPassed,
    /// Declared by Go but never produced.
    NewPr,
}

/// A single change detected between poll cycles (Go's `Notification`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    #[serde(rename = "type")]
    pub kind: NotificationType,
    /// The PR title.
    pub title: String,
    /// `owner/name`.
    pub repo: String,
    pub number: i64,
    /// The PR node ID, for opening its detail page.
    pub node_id: String,
    pub url: String,
    /// Set for review requests only.
    pub author: String,
    /// Human-readable summary, e.g. `api#12 has been approved`.
    pub message: String,
}

/// The data from one poll cycle (Go's `PollResult`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PollResult {
    #[serde(rename = "myPRs")]
    pub my_prs: Vec<PullRequest>,
    pub review_requests: Vec<PullRequest>,
    /// Never filled by Go's poller; kept for the payload shape and metrics.
    pub team_review_requests: Vec<PullRequest>,
    pub reviewed_by_me: Vec<PullRequest>,
    /// Filled only when `my_prs_active_tab` is `merged`.
    pub recent_merged: Vec<PullRequest>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    pub timestamp: GoTime,
}

/// A message from the poller thread.
#[derive(Debug, Clone, PartialEq)]
pub enum PollEvent {
    /// Changes since the previous poll (`poller:notifications`); sent before the update
    /// and only when non-empty.
    Notifications(Vec<Notification>),
    /// A completed poll, or a viewer-query failure with `error` set (`poller:update`).
    Update(PollResult),
}

struct State {
    interval: Duration,
    running: bool,
    /// Bumped on every start and stop; a loop exits when its generation is stale.
    generation: u64,
    sender: Option<Sender<PollEvent>>,
    /// Logout stopped a running poller; the next login restarts it.
    resume_on_login: bool,
    /// The viewer login and the client generation it was fetched with.
    viewer_login: Option<(u64, String)>,
    previous: Option<PollResult>,
    last_member_sync_check: Option<Instant>,
    initial_delay: Duration,
    request_delay: Duration,
}

struct Inner {
    shared: Arc<Shared>,
    state: Mutex<State>,
    wake: Condvar,
}

/// The background poller. Cheap to clone; clones control the same poller.
#[derive(Clone)]
pub struct Poller {
    inner: Arc<Inner>,
}

impl Poller {
    /// A stopped poller using `poll_interval_minutes` when set, else `default_interval`
    /// (Go's `NewPoller`).
    pub(crate) fn new(shared: Arc<Shared>, default_interval: Duration) -> Self {
        let mut interval = default_interval;
        if let Ok(Some(val)) = shared.db.get_setting("poll_interval_minutes")
            && let Some(mins) = go_atoi(&val).filter(|m| *m > 0)
        {
            interval = minutes(mins);
        }
        Self {
            inner: Arc::new(Inner {
                shared,
                state: Mutex::new(State {
                    interval,
                    running: false,
                    generation: 0,
                    sender: None,
                    resume_on_login: false,
                    viewer_login: None,
                    previous: None,
                    last_member_sync_check: None,
                    initial_delay: INITIAL_DELAY,
                    request_delay: REQUEST_DELAY,
                }),
                wake: Condvar::new(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The current interval.
    pub fn interval(&self) -> Duration {
        self.state().interval
    }

    /// Start polling, sending events to `sender`. Does nothing if already running.
    pub fn start(&self, sender: Sender<PollEvent>) {
        let mut state = self.state();
        if state.running {
            return;
        }
        state.sender = Some(sender);
        state.resume_on_login = false;
        self.spawn_locked(&mut state);
    }

    /// Start a loop under the state lock. Bumping the generation retires any old loop, so
    /// a restart cannot interleave with a concurrent stop. A failed spawn is logged and
    /// leaves the poller stopped.
    fn spawn_locked(&self, state: &mut State) {
        state.generation += 1;
        state.running = true;
        let generation = state.generation;
        let poller = self.clone();
        let spawned = std::thread::Builder::new()
            .name("review-deck-poller".into())
            .spawn(move || poller.run(generation));
        if let Err(e) = spawned {
            eprintln!("poller: spawn thread: {e}");
            state.running = false;
            state.generation += 1;
        }
        self.inner.wake.notify_all();
    }

    /// Stop polling. A poll in progress stops at its next check between requests.
    pub fn stop(&self) {
        let mut state = self.state();
        Self::stop_locked(&mut state);
        state.resume_on_login = false;
        drop(state);
        self.inner.wake.notify_all();
    }

    fn stop_locked(state: &mut State) {
        if state.running {
            state.generation += 1;
        }
        state.running = false;
    }

    pub fn is_running(&self) -> bool {
        self.state().running
    }

    /// Change the interval (at least one minute). A running poller restarts, waiting the
    /// initial delay again, as Go's does. Does not store the setting.
    pub fn set_interval(&self, mins: i64) {
        let mut state = self.state();
        state.interval = minutes(mins.max(1));
        if state.running {
            self.spawn_locked(&mut state);
        }
    }

    /// The client changed (login or logout): forget the viewer. On logout stop and drop
    /// the previous snapshot (Go's `Poller.SetClient`); on the next login resume a poller
    /// that logout stopped (Go's poller stayed stopped until the app restarted).
    pub(crate) fn client_changed(&self, present: bool) {
        let mut state = self.state();
        state.viewer_login = None;
        if present {
            if state.resume_on_login && !state.running && state.sender.is_some() {
                state.resume_on_login = false;
                self.spawn_locked(&mut state);
            }
        } else {
            if state.running {
                state.resume_on_login = true;
            }
            Self::stop_locked(&mut state);
            state.previous = None;
        }
        drop(state);
        self.inner.wake.notify_all();
    }

    #[cfg(test)]
    fn set_delays(&self, initial: Duration, request: Duration) {
        let mut state = self.state();
        state.initial_delay = initial;
        state.request_delay = request;
    }

    fn is_current(&self, generation: u64) -> bool {
        let state = self.state();
        state.running && state.generation == generation
    }

    /// Wait until `deadline`; false if the loop was stopped meanwhile.
    fn wait_until(&self, generation: u64, deadline: Instant) -> bool {
        let mut state = self.state();
        loop {
            if !(state.running && state.generation == generation) {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            state = self
                .inner
                .wake
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Go's `sleep(ctx, d)`.
    fn sleep(&self, generation: u64, d: Duration) -> bool {
        self.wait_until(generation, Instant::now() + d)
    }

    /// Go's `loop`: an initial delay, a poll, then a poll on every tick. Like a Go ticker,
    /// ticks missed during a long poll collapse into one immediate poll.
    fn run(&self, generation: u64) {
        let (initial, interval) = {
            let state = self.state();
            (state.initial_delay, state.interval)
        };
        if !self.sleep(generation, initial) {
            return;
        }
        self.poll(generation);

        let mut next = Instant::now() + interval;
        loop {
            if !self.wait_until(generation, next) {
                return;
            }
            self.poll(generation);
            next += interval;
            let now = Instant::now();
            if next <= now {
                // A tick fired during the poll; Go's ticker buffers one and drops the rest.
                while next <= now {
                    next += interval;
                }
                if !self.is_current(generation) {
                    return;
                }
                self.poll(generation);
            }
        }
    }

    fn send(&self, generation: u64, event: PollEvent) -> bool {
        let state = self.state();
        if !(state.running && state.generation == generation) {
            return false;
        }
        if let Some(sender) = &state.sender {
            let _ = sender.send(event);
        }
        true
    }

    /// One poll cycle (Go's `poll`).
    fn poll(&self, generation: u64) {
        let shared = &self.inner.shared;
        let Some((client_generation, client)) = shared.client_entry() else {
            return;
        };
        if !self.is_current(generation) {
            return;
        }
        let settings = SettingsService::new(&shared.db);
        if !settings.poller_enabled() {
            return;
        }

        let cached = self
            .state()
            .viewer_login
            .clone()
            .filter(|(g, login)| *g == client_generation && !login.is_empty());
        let mut login = cached.map(|(_, login)| login).unwrap_or_default();
        if login.is_empty() {
            match client.get_viewer() {
                Ok(viewer) => {
                    login = viewer.login;
                    // A late answer from a replaced client must not fill the cache. Checked
                    // under the state lock, which `client_changed` takes after the swap.
                    let mut state = self.state();
                    if shared.client_generation() == client_generation {
                        state.viewer_login = Some((client_generation, login.clone()));
                    }
                }
                Err(err) => {
                    if is_rate_limited(&err) {
                        eprintln!("poller: rate limited on viewer query, backing off");
                        return;
                    }
                    eprintln!("poller: get viewer: {err}");
                    self.send(
                        generation,
                        PollEvent::Update(PollResult {
                            error: err.to_string(),
                            timestamp: GoTime::now(),
                            ..Default::default()
                        }),
                    );
                    return;
                }
            }
        }

        let request_delay = self.state().request_delay;
        let Some(result) = self.fetch(generation, &client, &settings, &login, request_delay) else {
            return;
        };

        // Orgs seen across the fetched PRs, for the daily member sync.
        let orgs: BTreeSet<String> = result
            .my_prs
            .iter()
            .chain(&result.review_requests)
            .chain(&result.reviewed_by_me)
            .map(|pr| pr.repo_owner.clone())
            .collect();

        let prev = {
            let mut state = self.state();
            if !(state.running && state.generation == generation) {
                return;
            }
            state.previous.replace(result.clone())
        };

        if let Some(prev) = prev {
            let mut notifications = diff_results(&prev, &result);
            // Drop review-request notifications for PRs assigned only through teams the
            // user disabled in settings.
            if let Ok(disabled) = shared.db.get_disabled_team_slugs()
                && !disabled.is_empty()
            {
                notifications.retain(|n| {
                    if n.kind != NotificationType::NewReviewRequest {
                        return true;
                    }
                    match result
                        .review_requests
                        .iter()
                        .find(|pr| pr.node_id == n.node_id)
                    {
                        Some(pr) => !is_only_disabled_team_request(pr, &disabled, &login),
                        None => true,
                    }
                });
            }
            if !notifications.is_empty() {
                self.send(generation, PollEvent::Notifications(notifications));
            }
        }

        self.send(generation, PollEvent::Update(result.clone()));

        record_metrics(shared, &result);

        match shared.db.prune_stale_pull_requests(instant_days_ago(30)) {
            Err(e) => eprintln!("poller: prune stale PRs: {e}"),
            Ok(n) if n > 0 => eprintln!("poller: pruned {n} stale pull requests"),
            Ok(_) => {}
        }
        if let Err(e) = shared.db.delete_expired_ai_reviews() {
            eprintln!("poller: prune expired AI reviews: {e}");
        }

        if self.should_sync_members_now() {
            self.sync_org_members_if_needed(generation, &client, &orgs, request_delay);
        }
    }

    /// The fetch sequence: my open PRs, review requests, reviewed-by-me and (when the My
    /// PRs page shows the merged tab) merged PRs, with a pause between requests. Errors
    /// skip that list; a rate limit or a stop abandons the cycle (`None`).
    fn fetch(
        &self,
        generation: u64,
        client: &Client,
        settings: &SettingsService<'_>,
        login: &str,
        request_delay: Duration,
    ) -> Option<PollResult> {
        let db = &self.inner.shared.db;
        let mut result = PollResult {
            timestamp: GoTime::now(),
            ..Default::default()
        };
        let filter_bots = settings.filter_bots();
        let review_since = Some(local_date_days_ago(settings.review_max_age_days()));
        let merged_since = local_date_days_ago(14);
        let poll_merged = settings.my_prs_active_tab() == "merged";
        let excluded = settings.excluded_repos_for_tracked_orgs();

        // Returns false to abandon the cycle.
        let take =
            |fetched: crate::Result<Vec<PullRequest>>, into: &mut Vec<PullRequest>| match fetched {
                Ok(prs) => {
                    let _ = db.upsert_pull_requests(&prs);
                    into.extend(prs);
                    true
                }
                Err(err) if is_rate_limited(&err) => {
                    eprintln!("poller: rate limited, stopping this cycle");
                    false
                }
                Err(_) => true,
            };

        if !take(
            client.get_my_open_prs("", login, filter_bots, &excluded),
            &mut result.my_prs,
        ) || !self.sleep(generation, request_delay)
        {
            return None;
        }
        if !take(
            client.get_review_requests_for_user("", login, review_since, filter_bots, &excluded),
            &mut result.review_requests,
        ) || !self.sleep(generation, request_delay)
        {
            return None;
        }
        if !take(
            client.get_reviewed_by_user("", login, review_since, filter_bots, &excluded),
            &mut result.reviewed_by_me,
        ) {
            return None;
        }
        if poll_merged
            && (!self.sleep(generation, request_delay)
                || !take(
                    client.get_my_recent_merged_prs(
                        "",
                        login,
                        merged_since,
                        filter_bots,
                        &excluded,
                    ),
                    &mut result.recent_merged,
                ))
        {
            return None;
        }
        self.is_current(generation).then_some(result)
    }

    /// At most once per [`MEMBER_SYNC_INTERVAL`], including the first poll.
    fn should_sync_members_now(&self) -> bool {
        let mut state = self.state();
        let due = state
            .last_member_sync_check
            .is_none_or(|t| t.elapsed() >= MEMBER_SYNC_INTERVAL);
        if due {
            state.last_member_sync_check = Some(Instant::now());
        }
        due
    }

    /// Refresh each org's member cache when it is older than a day.
    fn sync_org_members_if_needed(
        &self,
        generation: u64,
        client: &Client,
        orgs: &BTreeSet<String>,
        request_delay: Duration,
    ) {
        let db = &self.inner.shared.db;
        for org in orgs {
            let Ok(synced_at) = db.get_org_members_synced_at(org) else {
                continue;
            };
            if member_cache_fresh(synced_at, MEMBER_SYNC_INTERVAL) {
                continue;
            }
            if !self.sleep(generation, request_delay) {
                return;
            }
            let members = match client.list_org_members(org) {
                Ok(m) => m,
                Err(err) if is_rate_limited(&err) => {
                    eprintln!("poller: rate limited syncing org members for {org}");
                    return;
                }
                Err(err) => {
                    eprintln!("poller: sync org members for {org}: {err}");
                    continue;
                }
            };
            match db.upsert_org_members(org, &members) {
                Err(e) => eprintln!("poller: store org members for {org}: {e}"),
                Ok(()) => eprintln!("poller: synced {} members for org {org}", members.len()),
            }
        }
    }

    /// Run one poll on the calling thread, as if the loop ticked (tests).
    #[cfg(test)]
    fn poll_once(&self, sender: Sender<PollEvent>) {
        let generation = {
            let mut state = self.state();
            state.sender = Some(sender);
            state.running = true;
            state.generation += 1;
            state.generation
        };
        self.poll(generation);
        let mut state = self.state();
        if state.generation == generation {
            state.running = false;
        }
    }
}

fn minutes(m: i64) -> Duration {
    Duration::from_secs(m.max(0) as u64 * 60)
}

/// Go's `isRateLimited`: a rate-limit error, or a message mentioning a rate limit, 403 or
/// abuse detection.
fn is_rate_limited(err: &Error) -> bool {
    if matches!(err.github(), Some(GithubError::RateLimited { .. })) {
        return true;
    }
    let msg = err.to_string();
    msg.contains("rate limit") || msg.contains("403") || msg.contains("abuse")
}

fn notification(kind: NotificationType, pr: &PullRequest, message: String) -> Notification {
    Notification {
        kind,
        title: pr.title.clone(),
        repo: format!("{}/{}", pr.repo_owner, pr.repo_name),
        number: pr.number,
        node_id: pr.node_id.clone(),
        url: pr.url.clone(),
        author: String::new(),
        message,
    }
}

/// Changes between two polls (Go's `diffResults`): new review requests; approvals,
/// change requests and CI transitions on PRs present in both; and merges of PRs that were
/// open in the previous poll.
pub fn diff_results(prev: &PollResult, curr: &PollResult) -> Vec<Notification> {
    let mut notes = Vec::new();

    let prev_rr: HashSet<&str> = prev
        .review_requests
        .iter()
        .map(|p| p.node_id.as_str())
        .collect();
    for pr in &curr.review_requests {
        if !prev_rr.contains(pr.node_id.as_str()) {
            let mut n = notification(
                NotificationType::NewReviewRequest,
                pr,
                format!(
                    "{} requested your review on {}#{}",
                    pr.author, pr.repo_name, pr.number
                ),
            );
            n.author = pr.author.clone();
            notes.push(n);
        }
    }

    // Go indexes by node ID into a map, so a duplicated ID keeps its last entry.
    let prev_my: HashMap<&str, &PullRequest> = prev
        .my_prs
        .iter()
        .map(|p| (p.node_id.as_str(), p))
        .collect();
    for pr in &curr.my_prs {
        let Some(old) = prev_my.get(pr.node_id.as_str()) else {
            continue; // a new PR is not noteworthy
        };
        let repo = format!("{}#{}", pr.repo_name, pr.number);

        if old.review_decision != pr.review_decision {
            match pr.review_decision.as_str() {
                "APPROVED" => notes.push(notification(
                    NotificationType::PrApproved,
                    pr,
                    format!("{repo} has been approved"),
                )),
                "CHANGES_REQUESTED" => notes.push(notification(
                    NotificationType::ChangesRequested,
                    pr,
                    format!("Changes requested on {repo}"),
                )),
                _ => {}
            }
        }

        if old.checks_status != pr.checks_status {
            match pr.checks_status.as_str() {
                "FAILURE" | "ERROR" => notes.push(notification(
                    NotificationType::CiFailed,
                    pr,
                    format!("CI failed on {repo}"),
                )),
                "SUCCESS"
                    if matches!(old.checks_status.as_str(), "PENDING" | "FAILURE" | "ERROR") =>
                {
                    notes.push(notification(
                        NotificationType::CiPassed,
                        pr,
                        format!("CI passed on {repo}"),
                    ))
                }
                _ => {}
            }
        }
    }

    let prev_merged: HashSet<&str> = prev
        .recent_merged
        .iter()
        .map(|p| p.node_id.as_str())
        .collect();
    for pr in &curr.recent_merged {
        if !prev_merged.contains(pr.node_id.as_str()) && prev_my.contains_key(pr.node_id.as_str()) {
            notes.push(notification(
                NotificationType::PrMerged,
                pr,
                format!("{}#{} has been merged", pr.repo_name, pr.number),
            ));
        }
    }

    notes
}

/// Whether the viewer's review request on `pr` comes only from a disabled team: a team
/// request from a disabled team and no direct (user) request for the viewer.
pub fn is_only_disabled_team_request(
    pr: &PullRequest,
    disabled_teams: &HashSet<String>,
    viewer_login: &str,
) -> bool {
    let mut has_disabled_team = false;
    let mut has_direct_user_request = false;
    for rr in &pr.review_requests {
        if rr.reviewer_type == "team" && disabled_teams.contains(&rr.reviewer) {
            has_disabled_team = true;
        }
        if rr.reviewer_type == "user" && rr.reviewer.eq_ignore_ascii_case(viewer_login) {
            has_direct_user_request = true;
        }
    }
    has_disabled_team && !has_direct_user_request
}

/// Store a metrics snapshot for the trends dashboard and prune those over 90 days old
/// (Go's `recordMetrics`).
fn record_metrics(shared: &Shared, result: &PollResult) {
    let mut snapshot = MetricsSnapshot {
        recorded_at: result.timestamp,
        open_prs: result.my_prs.len() as i64,
        pending_reviews: result.review_requests.len() as i64,
        team_reviews: result.team_review_requests.len() as i64,
        reviewed_by_me: result.reviewed_by_me.len() as i64,
        merged_14d: result.recent_merged.len() as i64,
        ..Default::default()
    };

    let merge_hours: Vec<f64> = result
        .recent_merged
        .iter()
        .filter_map(|pr| {
            pr.merged_at
                .filter(|m| !crate::time::is_go_zero(&m.0))
                .map(|m| (m, pr))
        })
        .map(|(merged, pr)| {
            (merged.0 - pr.created_at.0).num_nanoseconds().unwrap_or(0) as f64 / 3.6e12
        })
        .collect();
    if !merge_hours.is_empty() {
        snapshot.avg_merge_hours = merge_hours.iter().sum::<f64>() / merge_hours.len() as f64;
    }

    let now = Utc::now();
    for pr in &result.my_prs {
        if matches!(pr.checks_status.as_str(), "FAILURE" | "ERROR") {
            snapshot.ci_failures += 1;
        }
        if pr.mergeable == "CONFLICTING" {
            snapshot.conflicts += 1;
        }
        if pr.review_decision == "CHANGES_REQUESTED" {
            snapshot.changes_requested += 1;
        }
        if (now - pr.updated_at.0).num_milliseconds() as f64 / 3.6e6 > 7.0 * 24.0 {
            snapshot.stale_prs += 1;
        }
        snapshot.total_additions += pr.additions;
        snapshot.total_deletions += pr.deletions;
    }

    if let Err(e) = shared.db.insert_metrics_snapshot(&snapshot) {
        eprintln!("poller: record metrics: {e}");
    }
    if let Err(e) = shared.db.prune_metrics_snapshots(instant_days_ago(90)) {
        eprintln!("poller: prune metrics: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use serde_json::json;

    use super::*;
    use crate::github::fake::FakeTransport;
    use crate::github::models::ReviewRequest;
    use crate::services::test_support::*;

    fn pr(id: &str) -> PullRequest {
        PullRequest {
            node_id: id.into(),
            number: 7,
            title: format!("Title {id}"),
            url: format!("https://github.com/acme/api/pull/{id}"),
            repo_owner: "acme".into(),
            repo_name: "api".into(),
            author: "alice".into(),
            ..Default::default()
        }
    }

    fn with(id: &str, decision: &str, checks: &str) -> PullRequest {
        PullRequest {
            review_decision: decision.into(),
            checks_status: checks.into(),
            ..pr(id)
        }
    }

    fn kinds(notes: &[Notification]) -> Vec<(NotificationType, &str)> {
        notes.iter().map(|n| (n.kind, n.node_id.as_str())).collect()
    }

    #[test]
    fn detects_new_review_requests() {
        let prev = PollResult {
            review_requests: vec![pr("old")],
            ..Default::default()
        };
        let curr = PollResult {
            review_requests: vec![pr("old"), pr("new")],
            ..Default::default()
        };
        let notes = diff_results(&prev, &curr);
        assert_eq!(kinds(&notes), [(NotificationType::NewReviewRequest, "new")]);
        let n = &notes[0];
        assert_eq!(n.message, "alice requested your review on api#7");
        assert_eq!((n.repo.as_str(), n.author.as_str()), ("acme/api", "alice"));
        assert_eq!(n.title, "Title new");
    }

    #[test]
    fn detects_review_decision_changes() {
        let prev = PollResult {
            my_prs: vec![
                with("a", "REVIEW_REQUIRED", ""),
                with("b", "", ""),
                with("c", "APPROVED", ""),
            ],
            ..Default::default()
        };
        let curr = PollResult {
            my_prs: vec![
                with("a", "APPROVED", ""),
                with("b", "CHANGES_REQUESTED", ""),
                with("c", "REVIEW_REQUIRED", ""),
                with("new", "APPROVED", ""),
            ],
            ..Default::default()
        };
        let notes = diff_results(&prev, &curr);
        assert_eq!(
            kinds(&notes),
            [
                (NotificationType::PrApproved, "a"),
                (NotificationType::ChangesRequested, "b"),
            ]
        );
        assert_eq!(notes[0].message, "api#7 has been approved");
        assert_eq!(notes[1].message, "Changes requested on api#7");
        assert_eq!(notes[0].author, "", "Go leaves author empty here");
    }

    #[test]
    fn detects_ci_status_changes() {
        let cases = [
            ("PENDING", "FAILURE", Some(NotificationType::CiFailed)),
            ("SUCCESS", "ERROR", Some(NotificationType::CiFailed)),
            ("PENDING", "SUCCESS", Some(NotificationType::CiPassed)),
            ("FAILURE", "SUCCESS", Some(NotificationType::CiPassed)),
            ("ERROR", "SUCCESS", Some(NotificationType::CiPassed)),
            ("", "SUCCESS", None),
            ("SUCCESS", "PENDING", None),
            ("FAILURE", "FAILURE", None),
        ];
        for (before, after, want) in cases {
            let prev = PollResult {
                my_prs: vec![with("a", "", before)],
                ..Default::default()
            };
            let curr = PollResult {
                my_prs: vec![with("a", "", after)],
                ..Default::default()
            };
            let got: Vec<NotificationType> =
                diff_results(&prev, &curr).iter().map(|n| n.kind).collect();
            assert_eq!(
                got,
                want.into_iter().collect::<Vec<_>>(),
                "{before} -> {after}"
            );
        }
        let prev = PollResult {
            my_prs: vec![with("a", "", "PENDING")],
            ..Default::default()
        };
        let curr = PollResult {
            my_prs: vec![with("a", "", "FAILURE")],
            ..Default::default()
        };
        assert_eq!(diff_results(&prev, &curr)[0].message, "CI failed on api#7");
    }

    #[test]
    fn detects_merges_of_previously_open_prs() {
        let prev = PollResult {
            my_prs: vec![pr("open"), pr("merged-before")],
            recent_merged: vec![pr("merged-before")],
            ..Default::default()
        };
        let curr = PollResult {
            recent_merged: vec![pr("merged-before"), pr("open"), pr("never-open")],
            ..Default::default()
        };
        let notes = diff_results(&prev, &curr);
        assert_eq!(kinds(&notes), [(NotificationType::PrMerged, "open")]);
        assert_eq!(notes[0].message, "api#7 has been merged");
    }

    #[test]
    fn disabled_team_only_requests() {
        let disabled = HashSet::from(["infra".to_string()]);
        let req = |reviewer: &str, kind: &str| ReviewRequest {
            reviewer: reviewer.into(),
            reviewer_type: kind.into(),
        };
        let mut p = pr("x");
        p.review_requests = vec![req("infra", "team")];
        assert!(is_only_disabled_team_request(&p, &disabled, "me"));
        p.review_requests.push(req("ME", "user"));
        assert!(!is_only_disabled_team_request(&p, &disabled, "me"));
        p.review_requests = vec![req("web", "team")];
        assert!(!is_only_disabled_team_request(&p, &disabled, "me"));
    }

    #[test]
    fn payload_json_matches_go() {
        let n = notification(NotificationType::CiPassed, &pr("a"), "m".into());
        let v = serde_json::to_value(&n).unwrap();
        assert_eq!(
            v,
            json!({"type":"ci-passed","title":"Title a","repo":"acme/api","number":7,
                   "nodeId":"a","url":"https://github.com/acme/api/pull/a","author":"","message":"m"})
        );
        let result = serde_json::to_value(PollResult::default()).unwrap();
        let mut keys: Vec<&String> = result.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "myPRs",
                "recentMerged",
                "reviewRequests",
                "reviewedByMe",
                "teamReviewRequests",
                "timestamp"
            ]
        );
    }

    fn poll_core(fake: &FakeTransport) -> crate::services::Core {
        let core = logged_in(fake);
        core.poller().set_delays(Duration::ZERO, Duration::ZERO);
        core
    }

    #[test]
    fn poll_searches_exclude_tracked_orgs_repos() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        let (tx, _rx) = mpsc::channel();
        fake.on_graphql("search(", &search_response(vec![]));
        let settings = core.settings();
        settings.add_tracked_org("acme").unwrap();
        settings.add_excluded_repo("acme", "legacy").unwrap();
        settings.set_my_prs_active_tab("merged").unwrap();
        core.poller().poll_once(tx);
        let queries = search_queries(&fake);
        assert_eq!(queries.len(), 4);
        assert!(
            queries.iter().all(|q| q.ends_with(" -repo:acme/legacy")),
            "{queries:?}"
        );
    }

    #[test]
    fn poll_fetches_in_go_order_and_notifies_changes() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        let (tx, rx) = mpsc::channel();

        fake.on_graphql("search(", &search_response(vec![]));
        core.poller().poll_once(tx.clone());
        let queries = search_queries(&fake);
        assert_eq!(
            queries.len(),
            3,
            "merged PRs are fetched only on the merged tab"
        );
        assert!(queries[0].starts_with("is:pr author:me is:open"));
        assert!(queries[1].starts_with("is:pr review-requested:me is:open"));
        assert!(queries[2].starts_with("is:pr reviewed-by:me is:open"));
        let first: Vec<PollEvent> = rx.try_iter().collect();
        assert!(matches!(first.as_slice(), [PollEvent::Update(r)] if r.error.is_empty()));

        // Second poll: a new review request appears.
        // Responses are matched by document, so queue them in fetch order.
        fake.queue_graphql("search(", &search_response(vec![]));
        fake.queue_graphql(
            "search(",
            &search_response(vec![pr_node("PR_new", "api", json!({"number": 3}))]),
        );
        core.settings().set_my_prs_active_tab("merged").unwrap();
        core.poller().poll_once(tx);
        let events: Vec<PollEvent> = rx.try_iter().collect();
        match events.as_slice() {
            [PollEvent::Notifications(notes), PollEvent::Update(result)] => {
                assert_eq!(
                    kinds(notes),
                    [(NotificationType::NewReviewRequest, "PR_new")]
                );
                assert_eq!(result.review_requests.len(), 1);
            }
            other => panic!("unexpected events {other:?}"),
        }
        let queries = search_queries(&fake);
        assert_eq!(queries.len(), 7);
        assert!(queries[6].starts_with("is:pr author:me is:merged merged:>="));

        // PRs were cached and metrics recorded.
        assert!(core.db().get_pull_request("PR_new").unwrap().is_some());
        let snapshots = core.pull_requests().get_metrics_history(1).unwrap();
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots.last().unwrap().pending_reviews, 1);
    }

    #[test]
    fn poll_respects_disabled_setting_and_rate_limits() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        let (tx, rx) = mpsc::channel();
        fake.on_graphql("search(", &search_response(vec![]));

        core.settings().set_poller_enabled(false).unwrap();
        core.poller().poll_once(tx.clone());
        assert!(search_queries(&fake).is_empty());
        assert!(rx.try_recv().is_err());

        core.settings().set_poller_enabled(true).unwrap();
        fake.queue_graphql(
            "search(",
            r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#,
        );
        core.poller().poll_once(tx);
        assert_eq!(
            search_queries(&fake).len(),
            1,
            "a rate limit abandons the cycle"
        );
        assert!(rx.try_recv().is_err(), "nothing is emitted");
    }

    #[test]
    fn viewer_failure_emits_error_update() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        // Logging in again clears the poller's cached viewer; make the next query fail.
        core.auth().login("tok").unwrap();
        fake.on_graphql_response("{viewer{", 500, "boom");
        let (tx, rx) = mpsc::channel();
        core.poller().poll_once(tx);
        match rx.try_recv().unwrap() {
            PollEvent::Update(r) => assert!(r.error.contains("500"), "{}", r.error),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn interval_updates_live_and_stop_is_prompt() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        let poller = core.poller();
        assert_eq!(poller.interval(), Duration::from_secs(300));
        poller.set_delays(Duration::from_secs(3600), Duration::ZERO);

        let (tx, _rx) = mpsc::channel();
        poller.start(tx);
        assert!(poller.is_running());
        poller.set_interval(0);
        assert_eq!(
            poller.interval(),
            Duration::from_secs(60),
            "clamped to a minute"
        );
        assert!(poller.is_running(), "restarted with the new interval");

        let stored = core.settings().poll_interval_minutes();
        core.set_poll_interval(15).unwrap();
        assert_eq!(poller.interval(), Duration::from_secs(900));
        assert_eq!(
            core.settings().poll_interval_minutes(),
            stored,
            "as Go, only the running poller changes"
        );

        let started = Instant::now();
        poller.stop();
        assert!(!poller.is_running());
        assert!(started.elapsed() < Duration::from_secs(1));

        // Logging out stops the poller and clears the previous snapshot.
        poller.start(mpsc::channel().0);
        core.auth().logout().unwrap();
        assert!(!poller.is_running());
    }

    #[test]
    fn login_restarts_a_poller_stopped_by_logout() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        let poller = core.poller();
        poller.set_delays(Duration::from_secs(3600), Duration::ZERO);
        poller.start(mpsc::channel().0);

        core.auth().logout().unwrap();
        assert!(!poller.is_running());
        core.auth().login("tok").unwrap();
        assert!(poller.is_running(), "logout -> login resumes polling");

        // A poller stopped explicitly stays stopped across logins.
        poller.stop();
        core.auth().login("tok").unwrap();
        assert!(!poller.is_running());

        // Logging in on a poller that was never started does not start it.
        let fresh = poll_core(&FakeTransport::new());
        fresh.auth().logout().unwrap();
        fresh.auth().login("tok").unwrap_or_default();
        assert!(!fresh.poller().is_running());
        poller.stop();
    }

    #[test]
    fn viewer_cache_from_an_old_client_is_ignored() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        fake.on_graphql("search(", &search_response(vec![]));
        let old = core.shared.client_generation();
        core.auth().login("tok").unwrap();
        core.poller().state().viewer_login = Some((old, "ghost".into()));
        core.poller().poll_once(mpsc::channel().0);
        let queries = search_queries(&fake);
        assert!(queries[0].contains("author:me"), "{}", queries[0]);
    }

    #[test]
    fn loop_polls_after_initial_delay_and_stops() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        fake.on_graphql("search(", &search_response(vec![]));
        let (tx, rx) = mpsc::channel();
        core.poller().start(tx);
        let event = rx.recv_timeout(Duration::from_secs(5)).expect("first poll");
        assert!(matches!(event, PollEvent::Update(_)));
        core.poller().stop();
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn new_poller_reads_stored_interval() {
        let fake = FakeTransport::new();
        let core = poll_core(&fake);
        core.db().set_setting("poll_interval_minutes", "2").unwrap();
        let poller = Poller::new(core.shared.clone(), Duration::from_secs(300));
        assert_eq!(poller.interval(), Duration::from_secs(120));
        core.db().set_setting("poll_interval_minutes", "x").unwrap();
        let poller = Poller::new(core.shared.clone(), Duration::from_secs(300));
        assert_eq!(poller.interval(), Duration::from_secs(300));
    }
}
