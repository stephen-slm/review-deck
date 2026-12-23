//! The PR lists the list screens share (`frontend/src/stores/prStore.ts`), the settings
//! snapshot they filter with (the parts of `settingsStore`/`flagStore` they read), and
//! the sidebar badge counts (`Sidebar.tsx`).
//!
//! Lists load only when a screen asks for them, as in the web app (its poller events were
//! ignored), so badges reflect what has been loaded.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::Context;
use review_deck_core::Error;
use review_deck_core::github::models::{PrPage, PullRequest};
use review_deck_core::services::filters::{self, ViewerTeam};
use review_deck_core::services::flags::{self, FlagRule};
use review_deck_core::services::pagination::{PageDirection, PaginationState};
use review_deck_core::services::{Core, PrSizeThresholds};

use crate::state::{AppState, BadgeCounts};

/// How far back the Recently Merged tab looks (`GetMyRecentMergedAllReposPage(14, ...)`).
pub const MERGED_DAYS_BACK: i64 = 14;

/// A PR list (`CacheKey`). The team list had no all-repos screen and is not ported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListKey {
    MyPrs,
    MyRecentMerged,
    ReviewRequests,
    DirectReviewRequests,
    ReviewedByMe,
}

impl ListKey {
    /// `useFindPR`'s search order.
    pub const ALL: [Self; 5] = [
        Self::MyPrs,
        Self::MyRecentMerged,
        Self::ReviewRequests,
        Self::DirectReviewRequests,
        Self::ReviewedByMe,
    ];

    /// The web store's key, for logs and generation keys.
    pub fn tag(self) -> &'static str {
        match self {
            Self::MyPrs => "myPRs",
            Self::MyRecentMerged => "myRecentMerged",
            Self::ReviewRequests => "reviewRequests",
            Self::DirectReviewRequests => "directReviewRequests",
            Self::ReviewedByMe => "reviewedByMe",
        }
    }

    /// The review list for the "Just me" mode (`reviewKey`).
    pub fn reviews(just_me: bool) -> Self {
        if just_me {
            Self::DirectReviewRequests
        } else {
            Self::ReviewRequests
        }
    }

    fn task_key(self) -> String {
        format!("prs:{}", self.tag())
    }

    /// One page from the all-repos queries the pages called.
    pub fn fetch(self, core: &Core, page_size: i64, cursor: &str) -> Result<PrPage, String> {
        let prs = core.pull_requests();
        match self {
            Self::MyPrs => prs.get_my_prs_all_repos_page(page_size, cursor),
            Self::MyRecentMerged => {
                prs.get_my_recent_merged_all_repos_page(MERGED_DAYS_BACK, page_size, cursor)
            }
            Self::ReviewRequests => {
                prs.get_review_requests_all_repos_page(page_size, cursor, false)
            }
            Self::DirectReviewRequests => {
                prs.get_review_requests_all_repos_page(page_size, cursor, true)
            }
            Self::ReviewedByMe => prs.get_reviewed_by_me_all_repos_page(page_size, cursor),
        }
        .map_err(|e| e.to_string())
    }
}

/// One list's pages plus its loading flag and last full fetch.
#[derive(Clone, Debug, Default)]
pub struct ListState {
    pub page: PaginationState,
    pub loading: bool,
    /// The last first-page fetch (`lastFetchedAt`), which drives the cache TTL.
    pub last_fetched: Option<DateTime<Utc>>,
}

/// The settings the list screens filter, group and badge with, read when a screen opens.
#[derive(Clone, Debug, Default)]
pub struct ListSettings {
    pub filter_bots: bool,
    pub hide_stacked: bool,
    pub hide_drafts: bool,
    pub reviews_just_me: bool,
    pub filtered_review_users: Vec<String>,
    pub priority_names: HashSet<String>,
    pub teams: Vec<ViewerTeam>,
    pub flag_rules: Vec<FlagRule>,
    pub thresholds: PrSizeThresholds,
    pub cache_ttl: Duration,
    pub hidden: HashSet<String>,
}

#[derive(Clone, Debug)]
pub struct PrStore {
    lists: HashMap<ListKey, ListState>,
    pub error: Option<String>,
    /// The table search box, shared across screens (`searchFilter`).
    pub search: String,
    pub settings: ListSettings,
    /// `pr_page_size` as the lists last saw it; a change resets every list
    /// (`setGlobalPageSize`).
    global_page_size: Option<i64>,
    /// Node IDs with a merge in flight, so signing out can drop them.
    merging: HashSet<String>,
}

impl Default for PrStore {
    fn default() -> Self {
        Self {
            lists: ListKey::ALL
                .iter()
                .map(|k| (*k, ListState::default()))
                .collect(),
            error: None,
            search: String::new(),
            settings: ListSettings {
                cache_ttl: Duration::from_secs(5 * 60),
                ..Default::default()
            },
            global_page_size: None,
            merging: HashSet::new(),
        }
    }
}

impl PrStore {
    pub fn list(&self, key: ListKey) -> &ListState {
        &self.lists[&key]
    }

    fn list_mut(&mut self, key: ListKey) -> &mut ListState {
        self.lists.entry(key).or_default()
    }

    pub fn items(&self, key: ListKey) -> &[PullRequest] {
        &self.list(key).page.items
    }

    /// Every loaded PR in `useFindPR` order. A PR in several lists appears once per list.
    pub fn loaded(&self) -> impl Iterator<Item = &PullRequest> {
        ListKey::ALL.iter().flat_map(|k| self.items(*k).iter())
    }

    pub fn find(&self, node_id: &str) -> Option<&PullRequest> {
        self.loaded().find(|pr| pr.node_id == node_id)
    }

    /// Whether `key` was fetched within the cache TTL (`fetchIfStale`'s freshness test).
    pub fn is_fresh(&self, key: ListKey, now: DateTime<Utc>) -> bool {
        self.list(key).last_fetched.is_some_and(|at| {
            (now - at)
                .to_std()
                .is_ok_and(|age| age < self.settings.cache_ttl)
        })
    }

    /// The Flagged page list: review requests, direct requests and reviewed-by-me,
    /// deduplicated, flagged only.
    pub fn flagged(&self) -> Vec<PullRequest> {
        flags::flagged_prs(
            &[
                self.items(ListKey::ReviewRequests),
                self.items(ListKey::DirectReviewRequests),
                self.items(ListKey::ReviewedByMe),
            ],
            &self.settings.flag_rules,
        )
    }

    /// Sidebar badge counts, as `Sidebar.tsx` computed them.
    pub fn badges(&self, viewer_login: &str) -> BadgeCounts {
        let my = self.list(ListKey::MyPrs);
        let my_prs = if my.page.total_count > 0 {
            my.page.total_count as usize
        } else {
            my.page.items.len()
        };

        let just_me = self.settings.reviews_just_me;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut reviews = 0;
        for pr in self.items(ListKey::reviews(just_me)) {
            if just_me && !filters::is_direct_review_request(pr, viewer_login) {
                continue;
            }
            if seen.insert(&pr.node_id) {
                reviews += 1;
            }
        }
        if !just_me {
            for pr in self.items(ListKey::ReviewedByMe) {
                if seen.contains(pr.node_id.as_str())
                    || (!viewer_login.is_empty() && pr.author == viewer_login)
                {
                    continue;
                }
                seen.insert(&pr.node_id);
                reviews += 1;
            }
        }

        BadgeCounts {
            my_prs,
            reviews,
            flagged: self.flagged().len(),
        }
    }
}

/// Reads the list settings and `pr_page_size` from the database (App.tsx's startup loads,
/// done when a list screen opens so edits made in Settings apply).
pub fn read_list_settings(core: &Core) -> (ListSettings, i64) {
    let settings = core.settings();
    let orgs = settings.get_tracked_orgs().unwrap_or_default();
    let mut teams_by_org = HashMap::new();
    let mut priorities = Vec::new();
    for org in &orgs {
        teams_by_org.insert(
            org.clone(),
            settings.get_tracked_teams(org).unwrap_or_default(),
        );
        priorities.extend(settings.get_review_priorities(org).unwrap_or_default());
    }
    let list = ListSettings {
        filter_bots: settings.filter_bots(),
        hide_stacked: settings.hide_stacked_prs(),
        hide_drafts: settings.hide_draft_prs(),
        reviews_just_me: settings.reviews_just_me(),
        filtered_review_users: settings.filtered_review_users(),
        priority_names: filters::priority_names(&priorities),
        teams: filters::viewer_teams(&orgs, &teams_by_org),
        flag_rules: core.flags().load_rules(""),
        thresholds: settings.pr_size_thresholds(),
        cache_ttl: Duration::from_secs(settings.cache_ttl_minutes().max(1) as u64 * 60),
        hidden: settings.hidden_prs().into_iter().collect(),
    };
    (list, settings.pr_page_size())
}

impl AppState {
    /// Every loaded PR, for the command palette and detail lookups (`useFindPR`).
    pub fn loaded_prs(&self) -> impl Iterator<Item = &PullRequest> {
        self.prs.loaded()
    }

    /// A loaded PR by node ID (`useFindPR`).
    pub fn find_pr(&self, node_id: &str) -> Option<&PullRequest> {
        self.prs.find(node_id)
    }

    pub fn viewer_login(&self) -> &str {
        self.viewer.as_ref().map_or("", |v| v.login.as_str())
    }

    /// Re-reads the list settings; a changed `pr_page_size` resets every list.
    pub fn load_list_settings(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.apply_list_settings(read_list_settings(&core), cx);
    }

    /// Applies settings read by [`read_list_settings`] (possibly off the main thread).
    pub fn apply_list_settings(
        &mut self,
        (settings, page_size): (ListSettings, i64),
        cx: &mut Context<Self>,
    ) {
        self.prs.settings = settings;
        if self.prs.global_page_size != Some(page_size) {
            self.prs.global_page_size = Some(page_size);
            for key in ListKey::ALL {
                self.invalidate(key.task_key());
                *self.prs.list_mut(key) = ListState {
                    page: PaginationState::new(page_size),
                    ..Default::default()
                };
            }
        }
        self.sync_badges(cx);
    }

    /// Settings > Tracking changed what the lists read. `settings`, when given, replaces
    /// the list settings (flag rules, priorities, teams) so Flagged, Reviews and the badges
    /// follow at once. The `stale` lists were fetched under the old settings (disabled
    /// teams and excluded repositories apply when a list is fetched): any fetch in flight
    /// is dropped and the next visit fetches again.
    pub fn tracking_changed(
        &mut self,
        settings: Option<(ListSettings, i64)>,
        stale: &[ListKey],
        cx: &mut Context<Self>,
    ) {
        for key in stale {
            self.invalidate(key.task_key());
            let list = self.prs.list_mut(*key);
            list.loading = false;
            list.last_fetched = None;
        }
        match settings {
            Some(settings) => self.apply_list_settings(settings, cx),
            None if !stale.is_empty() => cx.notify(),
            None => {}
        }
    }

    fn sync_badges(&mut self, cx: &mut Context<Self>) {
        let badges = self.prs.badges(self.viewer_login());
        self.set_badges(badges, cx);
    }

    /// Drop every list and cancel in-flight list fetches and merges (on sign-out), so a
    /// late answer from the old account is never shown.
    pub fn reset_prs(&mut self) {
        for key in ListKey::ALL {
            self.invalidate(key.task_key());
        }
        for node_id in std::mem::take(&mut self.prs.merging) {
            self.invalidate(merge_task_key(&node_id));
        }
        self.prs = PrStore::default();
    }

    /// Fetch page 1 unless `key` is fresh or already loading (`fetchIfStale`).
    pub fn fetch_list_if_stale(&mut self, key: ListKey, cx: &mut Context<Self>) {
        let list = self.prs.list(key);
        let (last_fetched, loading) = (list.last_fetched, list.loading);
        let fresh = self.prs.is_fresh(key, Utc::now());
        self.dlog(
            "prs:fetchIfStale",
            format!(
                "{} lastFetched={last_fetched:?} fresh={fresh} loading={loading}",
                key.tag()
            ),
        );
        if fresh || loading {
            return;
        }
        self.refresh_list(key, cx);
    }

    /// Replace `key` with a fresh page 1, dropping its page cache (a forced refresh).
    pub fn refresh_list(&mut self, key: ListKey, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let page_size = self.prs.list(key).page.page_size;
        self.prs.list_mut(key).loading = true;
        cx.notify();
        self.spawn_background(
            key.task_key(),
            move || key.fetch(&core, page_size, ""),
            move |state, result, cx| {
                let list = state.prs.list_mut(key);
                list.loading = false;
                match result {
                    Ok(page) => {
                        list.page.reset_with_first_page(page);
                        list.last_fetched = Some(Utc::now());
                    }
                    Err(message) => state.list_failed(key, message),
                }
                state.sync_badges(cx);
            },
            cx,
        );
    }

    fn list_failed(&mut self, key: ListKey, message: String) {
        self.dlog(format!("prs:{}", key.tag()), format!("ERROR: {message}"));
        self.prs.error = Some(message);
    }

    /// Move `key` to another page. Like the pages' `handlePageChange` this always fetches
    /// (never served from the page cache), and it clears the error so auto-fill resumes.
    pub fn go_to_list_page(
        &mut self,
        key: ListKey,
        direction: PageDirection,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.prs.error = None;
        let list = self.prs.list_mut(key);
        if list.loading {
            cx.notify();
            return;
        }
        let Some(nav) = list.page.resolve_navigation(direction) else {
            cx.notify();
            return;
        };
        list.loading = true;
        let page_size = list.page.page_size;
        cx.notify();
        let cursor = nav.cursor.clone();
        self.spawn_background(
            key.task_key(),
            move || key.fetch(&core, page_size, &cursor),
            move |state, result, cx| {
                let list = state.prs.list_mut(key);
                list.loading = false;
                match result {
                    Ok(page) => list.page.apply_page(page, &nav),
                    Err(message) => state.list_failed(key, message),
                }
                state.sync_badges(cx);
            },
            cx,
        );
    }

    /// Change one list's page size and reload it from page 1 (`setPageSize`).
    pub fn set_list_page_size(&mut self, key: ListKey, size: i64, cx: &mut Context<Self>) {
        self.prs.error = None;
        self.invalidate(key.task_key());
        let list = self.prs.list_mut(key);
        list.page = PaginationState::new(size);
        list.loading = false;
        self.refresh_list(key, cx);
    }

    /// Fetch the next server page and append it to the current one, to backfill rows the
    /// table filters dropped (`appendNextPage`).
    pub fn append_list_page(&mut self, key: ListKey, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let list = self.prs.list_mut(key);
        if list.loading {
            return;
        }
        let Some(cursor) = list.page.append_cursor() else {
            return;
        };
        list.loading = true;
        let page_size = list.page.page_size;
        cx.notify();
        self.spawn_background(
            key.task_key(),
            move || key.fetch(&core, page_size, &cursor),
            move |state, result, cx| {
                let list = state.prs.list_mut(key);
                list.loading = false;
                match result {
                    Ok(page) => list.page.append_page(page),
                    Err(message) => state.list_failed(key, message),
                }
                state.sync_badges(cx);
            },
            cx,
        );
    }

    pub fn clear_list_error(&mut self, cx: &mut Context<Self>) {
        if self.prs.error.take().is_some() {
            cx.notify();
        }
    }

    pub fn set_list_search(&mut self, search: String, cx: &mut Context<Self>) {
        if self.prs.search != search {
            self.prs.search = search;
            cx.notify();
        }
    }

    /// Dismiss a PR from the Reviews list (`hidePR`), persisted in `hidden_prs`.
    pub fn hide_pr(&mut self, node_id: &str, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        match core.settings().hide_pr(node_id) {
            Ok(hidden) => self.prs.settings.hidden = hidden.into_iter().collect(),
            Err(error) => self.list_failed(ListKey::ReviewRequests, error.to_string()),
        }
        self.sync_badges(cx);
        cx.notify();
    }

    /// `setReviewsJustMe`: stored, then the Reviews list switches mode.
    pub fn set_reviews_just_me(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if let Some(core) = &self.core
            && let Err(error) = core.settings().set_reviews_just_me(enabled)
        {
            self.prs.error = Some(error.to_string());
        }
        self.prs.settings.reviews_just_me = enabled;
        self.sync_badges(cx);
        cx.notify();
    }

    /// Squash-merge from a table row, then refresh the list (`onMerge`).
    pub fn merge_from_list(
        &mut self,
        node_id: String,
        refresh: Vec<ListKey>,
        done: impl FnOnce(&mut AppState, &mut Context<AppState>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let core: Arc<Core> = core;
        self.prs.merging.insert(node_id.clone());
        let id = node_id.clone();
        self.spawn_background(
            merge_task_key(&node_id),
            move || merge_list_pr(&core, &node_id),
            move |state, result, cx| {
                state.prs.merging.remove(&id);
                done(state, cx);
                match result {
                    Ok(_) => {
                        for key in refresh {
                            state.refresh_list(key, cx);
                        }
                    }
                    Err(error) => state.prs.error = Some(error.to_string()),
                }
            },
            cx,
        );
    }
}

fn merge_task_key(node_id: &str) -> String {
    format!("prs:merge:{node_id}")
}

pub(crate) fn outcome_unknown(error: &Error) -> bool {
    error
        .github()
        .is_some_and(|error| error.mutation_outcome_unknown())
}

pub(crate) fn unconfirmed_message(
    action: &str,
    error: &Error,
    refreshed: bool,
    check: &str,
) -> String {
    let refresh_note = if refreshed {
        ""
    } else {
        " Could not refresh pull request status."
    };
    format!("GitHub did not confirm {action}.{refresh_note} {check} ({error})")
}

pub(crate) const CHECK_MERGE: &str = "Check the pull request on GitHub before trying again.";

pub(crate) fn observed_merge(pr: &PullRequest) -> Option<&'static str> {
    if pr.state == "MERGED" {
        Some("merged")
    } else if pr.is_in_merge_queue {
        Some("enqueued")
    } else {
        None
    }
}

pub(crate) enum ListMergeError {
    Rejected(Error),
    Unconfirmed { error: Error, refreshed: bool },
}

impl fmt::Display for ListMergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(error) => fmt::Display::fmt(error, f),
            Self::Unconfirmed { error, refreshed } => f.write_str(&unconfirmed_message(
                "the merge",
                error,
                *refreshed,
                CHECK_MERGE,
            )),
        }
    }
}

pub(crate) fn merge_list_pr(core: &Core, node_id: &str) -> Result<(), ListMergeError> {
    let prs = core.pull_requests();
    match prs.merge_pr(node_id, "SQUASH") {
        Ok(_) => Ok(()),
        Err(error) if outcome_unknown(&error) => {
            let refreshed = prs.get_single_pr_by_node_id(node_id);
            match refreshed {
                Ok(pr) if pr.node_id == node_id && observed_merge(&pr).is_some() => Ok(()),
                Ok(pr) => Err(ListMergeError::Unconfirmed {
                    error,
                    refreshed: pr.node_id == node_id,
                }),
                Err(_) => Err(ListMergeError::Unconfirmed {
                    error,
                    refreshed: false,
                }),
            }
        }
        Err(error) => Err(ListMergeError::Rejected(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use review_deck_core::github::models::{PageInfo, ReviewRequest};

    fn pr(id: &str, author: &str) -> PullRequest {
        PullRequest {
            node_id: id.into(),
            author: author.into(),
            base_ref: "main".into(),
            ..Default::default()
        }
    }

    fn set(store: &mut PrStore, key: ListKey, prs: Vec<PullRequest>, total: i64) {
        store.list_mut(key).page.reset_with_first_page(PrPage {
            pull_requests: prs,
            page_info: PageInfo {
                total_count: total,
                ..Default::default()
            },
        });
    }

    #[test]
    fn badges_follow_the_sidebar() {
        let mut store = PrStore::default();
        set(&mut store, ListKey::MyPrs, vec![pr("m1", "me")], 0);
        let mut direct = pr("d", "bob");
        direct.review_requests = vec![ReviewRequest {
            reviewer: "ME".into(),
            reviewer_type: "user".into(),
        }];
        set(
            &mut store,
            ListKey::ReviewRequests,
            vec![pr("a", "bob"), direct.clone()],
            2,
        );
        set(
            &mut store,
            ListKey::DirectReviewRequests,
            vec![direct, pr("team", "bob")],
            2,
        );
        set(
            &mut store,
            ListKey::ReviewedByMe,
            vec![pr("a", "bob"), pr("c", "carol"), pr("own", "me")],
            3,
        );
        let badges = store.badges("me");
        assert_eq!((badges.my_prs, badges.reviews, badges.flagged), (1, 3, 0));

        store.settings.reviews_just_me = true;
        assert_eq!(store.badges("me").reviews, 1);

        set(&mut store, ListKey::MyPrs, vec![pr("m1", "me")], 7);
        assert_eq!(store.badges("me").my_prs, 7);

        store.settings.flag_rules = vec![FlagRule {
            id: "1".into(),
            enabled: true,
            kind: flags::FlagRuleType::Size,
            keyword: None,
            size_op: Some(flags::SizeOp::Lt),
            size_value: Some(1),
        }];
        // a, d, team, c, own: deduplicated across the three review lists.
        assert_eq!(store.badges("me").flagged, 5);
        assert_eq!(store.find("c").unwrap().author, "carol");
        assert_eq!(store.loaded().count(), 8);
    }

    #[test]
    fn freshness_uses_the_ttl() {
        let mut store = PrStore::default();
        let now = Utc::now();
        assert!(!store.is_fresh(ListKey::MyPrs, now));
        store.list_mut(ListKey::MyPrs).last_fetched = Some(now - chrono::Duration::minutes(4));
        assert!(store.is_fresh(ListKey::MyPrs, now));
        store.settings.cache_ttl = Duration::from_secs(60);
        assert!(!store.is_fresh(ListKey::MyPrs, now));
    }
}
