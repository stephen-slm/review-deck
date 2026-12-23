//! Port of Go's `internal/services/pullrequest.go`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::poller::is_only_disabled_team_request;
use super::settings::SettingsService;
use super::{Shared, instant_days_ago, local_date_days_ago, member_cache_fresh};
use crate::error::{ResultExt, wrap};
use crate::github::models::{
    CheckRun, Label, PrComments, PrCommit, PrFile, PrPage, PullRequest, User,
};
use crate::github::{Client, DraftThread, GithubError, MergeMethod};
use crate::storage::MetricsSnapshot;
use crate::{Error, Result};

/// PR data and actions (Go's `PullRequestService`).
pub struct PullRequestService<'a> {
    shared: &'a Arc<Shared>,
}

/// The review search window: `review_max_age_days` back from today (Go's `reviewSince`).
fn review_since(settings: &SettingsService<'_>) -> Option<chrono::NaiveDate> {
    Some(local_date_days_ago(settings.review_max_age_days()))
}

impl<'a> PullRequestService<'a> {
    pub(super) fn new(shared: &'a Arc<Shared>) -> Self {
        Self { shared }
    }

    fn settings(&self) -> SettingsService<'_> {
        SettingsService::new(&self.shared.db)
    }

    fn filter_bots(&self) -> bool {
        self.settings().filter_bots()
    }

    fn excluded(&self, org: &str) -> Vec<String> {
        self.settings().excluded_repos_for_org(org)
    }

    /// Every tracked org's exclusions, for the all-repos searches.
    fn all_excluded(&self) -> Vec<String> {
        self.settings().excluded_repos_for_tracked_orgs()
    }

    fn client(&self) -> Result<Client> {
        self.shared.require_client()
    }

    /// The viewer login, fetched once per client (Go's `getViewerLogin`).
    fn viewer(&self) -> Result<(Client, String)> {
        let (generation, client) = self.shared.client_entry().ok_or(Error::NotAuthenticated)?;
        if let Some((g, login)) = self.shared.viewer_login_cache().as_ref()
            && *g == generation
            && !login.is_empty()
        {
            return Ok((client, login.clone()));
        }
        let viewer = client.get_viewer().wrap_err("get viewer")?;
        // Only cache for the client that answered. `set_client` swaps the client before it
        // clears this cache, so checking under the cache lock is race-free.
        let mut cache = self.shared.viewer_login_cache();
        if self.shared.client_generation() == generation {
            *cache = Some((generation, viewer.login.clone()));
        }
        Ok((client, viewer.login))
    }

    /// Cache fetched PRs; Go ignores write errors here.
    fn upsert(&self, prs: &[PullRequest]) {
        let _ = self.shared.db.upsert_pull_requests(prs);
    }

    fn cache_page(&self, page: PrPage) -> PrPage {
        self.upsert(&page.pull_requests);
        page
    }

    // ---- Paginated methods ----

    /// One page of the viewer's open PRs.
    pub fn get_my_prs_page(&self, org: &str, page_size: i64, cursor: &str) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_my_open_prs_page(
                org,
                &login,
                page_size,
                cursor,
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch my PRs")?;
        Ok(self.cache_page(page))
    }

    /// One page of the viewer's PRs merged in the last `days_back` days.
    pub fn get_my_recent_merged_page(
        &self,
        org: &str,
        days_back: i64,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_my_recent_merged_prs_page(
                org,
                &login,
                local_date_days_ago(days_back),
                page_size,
                cursor,
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch merged PRs")?;
        Ok(self.cache_page(page))
    }

    /// One page of PRs awaiting the viewer's review, without those requested only through
    /// a disabled team.
    pub fn get_review_requests_page(
        &self,
        org: &str,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let mut page = client
            .get_review_requests_page(
                org,
                &login,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch review requests")?;
        self.filter_disabled_team_prs(&mut page, &login);
        Ok(self.cache_page(page))
    }

    /// One page of review requests for `org/team`.
    pub fn get_team_review_requests_page(
        &self,
        org: &str,
        team: &str,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let client = self.client()?;
        let page = client
            .get_team_review_requests_page(
                org,
                team,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch team review requests")?;
        Ok(self.cache_page(page))
    }

    /// One page of open PRs the viewer reviewed.
    pub fn get_reviewed_by_me_page(
        &self,
        org: &str,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_reviewed_by_user_page(
                org,
                &login,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch reviewed PRs")?;
        Ok(self.cache_page(page))
    }

    // ---- Repo-scoped paginated methods ----

    pub fn get_my_prs_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_my_open_prs_for_repo_page(
                owner,
                repo,
                &login,
                page_size,
                cursor,
                self.filter_bots(),
            )
            .wrap_err(&format!("fetch my PRs for {owner}/{repo}"))?;
        Ok(self.cache_page(page))
    }

    pub fn get_my_recent_merged_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        days_back: i64,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_my_recent_merged_prs_for_repo_page(
                owner,
                repo,
                &login,
                local_date_days_ago(days_back),
                page_size,
                cursor,
                self.filter_bots(),
            )
            .wrap_err(&format!("fetch merged PRs for {owner}/{repo}"))?;
        Ok(self.cache_page(page))
    }

    pub fn get_review_requests_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let mut page = client
            .get_review_requests_for_repo_page(
                owner,
                repo,
                &login,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
            )
            .wrap_err(&format!("fetch review requests for {owner}/{repo}"))?;
        self.filter_disabled_team_prs(&mut page, &login);
        Ok(self.cache_page(page))
    }

    pub fn get_reviewed_by_me_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_reviewed_by_user_for_repo_page(
                owner,
                repo,
                &login,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
            )
            .wrap_err(&format!("fetch reviewed PRs for {owner}/{repo}"))?;
        Ok(self.cache_page(page))
    }

    // ---- All-repos paginated methods (what the UI uses) ----

    /// Enabled tracked repos as `owner/name` (Go's `trackedRepoSlugs`; unused by Go's
    /// all-repos queries, which search every repo).
    pub fn tracked_repo_slugs(&self) -> Result<Vec<String>> {
        let repos = self
            .shared
            .db
            .get_tracked_repos()
            .wrap_err("get tracked repos")?;
        Ok(repos
            .into_iter()
            .map(|r| format!("{}/{}", r.repo_owner, r.repo_name))
            .collect())
    }

    pub fn get_my_prs_all_repos_page(&self, page_size: i64, cursor: &str) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_my_open_prs_multi_repo_page(
                &[],
                &login,
                page_size,
                cursor,
                self.filter_bots(),
                &self.all_excluded(),
            )
            .wrap_err("fetch my PRs (all repos)")?;
        Ok(self.cache_page(page))
    }

    pub fn get_my_recent_merged_all_repos_page(
        &self,
        days_back: i64,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_my_recent_merged_prs_multi_repo_page(
                &[],
                &login,
                local_date_days_ago(days_back),
                page_size,
                cursor,
                self.filter_bots(),
                &self.all_excluded(),
            )
            .wrap_err("fetch merged PRs (all repos)")?;
        Ok(self.cache_page(page))
    }

    /// Review requests across every repo; `direct_only` excludes team-only requests.
    pub fn get_review_requests_all_repos_page(
        &self,
        page_size: i64,
        cursor: &str,
        direct_only: bool,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let mut page = client
            .get_review_requests_multi_repo_page(
                &[],
                &login,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
                direct_only,
                &self.all_excluded(),
            )
            .wrap_err("fetch review requests (all repos)")?;
        self.filter_disabled_team_prs(&mut page, &login);
        Ok(self.cache_page(page))
    }

    pub fn get_reviewed_by_me_all_repos_page(
        &self,
        page_size: i64,
        cursor: &str,
    ) -> Result<PrPage> {
        let (client, login) = self.viewer()?;
        let page = client
            .get_reviewed_by_user_multi_repo_page(
                &[],
                &login,
                review_since(&self.settings()),
                page_size,
                cursor,
                self.filter_bots(),
                &self.all_excluded(),
            )
            .wrap_err("fetch reviewed PRs (all repos)")?;
        Ok(self.cache_page(page))
    }

    // ---- Fetch-all methods ----

    pub fn get_my_prs(&self, org: &str) -> Result<Vec<PullRequest>> {
        let (client, login) = self.viewer()?;
        let prs = client
            .get_my_open_prs(org, &login, self.filter_bots(), &self.excluded(org))
            .wrap_err("fetch my PRs")?;
        self.upsert(&prs);
        Ok(prs)
    }

    pub fn get_my_recent_merged(&self, org: &str, days_back: i64) -> Result<Vec<PullRequest>> {
        let (client, login) = self.viewer()?;
        let prs = client
            .get_my_recent_merged_prs(
                org,
                &login,
                local_date_days_ago(days_back),
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch merged PRs")?;
        self.upsert(&prs);
        Ok(prs)
    }

    pub fn get_review_requests(&self, org: &str) -> Result<Vec<PullRequest>> {
        let (client, login) = self.viewer()?;
        let prs = client
            .get_review_requests_for_user(
                org,
                &login,
                review_since(&self.settings()),
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch review requests")?;
        self.upsert(&prs);
        Ok(prs)
    }

    pub fn get_team_review_requests(&self, org: &str, team: &str) -> Result<Vec<PullRequest>> {
        let client = self.client()?;
        let prs = client
            .get_team_review_requests(
                org,
                team,
                review_since(&self.settings()),
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch team review requests")?;
        self.upsert(&prs);
        Ok(prs)
    }

    pub fn get_reviewed_by_me(&self, org: &str) -> Result<Vec<PullRequest>> {
        let (client, login) = self.viewer()?;
        let prs = client
            .get_reviewed_by_user(
                org,
                &login,
                review_since(&self.settings()),
                self.filter_bots(),
                &self.excluded(org),
            )
            .wrap_err("fetch reviewed PRs")?;
        self.upsert(&prs);
        Ok(prs)
    }

    /// PRs from the local cache, without calling GitHub.
    pub fn get_cached_prs(&self, author_login: &str, state: &str) -> Result<Vec<PullRequest>> {
        self.shared.db.get_pull_requests(author_login, state)
    }

    // ---- Actions ----

    /// Merge a PR. `method` is `MERGE`, `SQUASH` or `REBASE` (anything else merges).
    /// Returns `merged`, or `enqueued` when the repo requires a merge queue.
    pub fn merge_pr(&self, pr_node_id: &str, method: &str) -> Result<String> {
        let client = self.client()?;
        let merge_method = match method {
            "SQUASH" => MergeMethod::Squash,
            "REBASE" => MergeMethod::Rebase,
            _ => MergeMethod::Merge,
        };
        let err = match client.merge_pr(pr_node_id, merge_method) {
            Ok(()) => return Ok("merged".to_string()),
            Err(err) => err,
        };
        // Enqueue is the alternative for a definitive rejection, not a retry on an
        // unknown merge outcome (even if a proxy or execution error mentions the queue).
        if let Some(error @ GithubError::GraphQl(messages)) = err.github()
            && !error.mutation_outcome_unknown()
            && messages
                .iter()
                .any(|message| message.to_ascii_lowercase().contains("merge queue"))
        {
            return match client.enqueue_pr(pr_node_id) {
                Ok(()) => Ok("enqueued".to_string()),
                Err(enq_err) => Err(wrap(
                    &format!("merge failed ({err}) and enqueue also failed"),
                    enq_err,
                )),
            };
        }
        Err(err)
    }

    /// Approve a PR with an optional comment.
    pub fn approve_pr(&self, pr_node_id: &str, body: &str) -> Result<()> {
        self.client()?.approve_pr(pr_node_id, body)
    }

    /// Request changes; a body is required.
    pub fn request_changes_pr(&self, pr_node_id: &str, body: &str) -> Result<()> {
        let client = self.client()?;
        if body.is_empty() {
            return Err(Error::Other(
                "a review body is required when requesting changes".into(),
            ));
        }
        client.request_changes_pr(pr_node_id, body)
    }

    /// Add an inline review comment; returns the thread ID.
    pub fn add_pr_review_comment(
        &self,
        pr_node_id: &str,
        body: &str,
        path: &str,
        line: i64,
    ) -> Result<String> {
        let client = self.client()?;
        if body.is_empty() {
            return Err(Error::Other("comment body is required".into()));
        }
        client
            .add_pr_review_thread(pr_node_id, body, path, line)
            .wrap_err("add review comment")
    }

    /// Submit a review with inline comments. `event` is `APPROVE`, `REQUEST_CHANGES` or
    /// `COMMENT`.
    pub fn submit_batch_review(
        &self,
        pr_node_id: &str,
        body: &str,
        event: &str,
        threads: &[DraftThread],
    ) -> Result<()> {
        let client = self.client()?;
        if event == "REQUEST_CHANGES" && body.is_empty() && threads.is_empty() {
            return Err(Error::Other(
                "a review body or comments are required when requesting changes".into(),
            ));
        }
        client.submit_batch_review(pr_node_id, body, event, threads)
    }

    /// Files changed between `base` and `head` ("diff since last review").
    pub fn get_files_since_commit(
        &self,
        owner: &str,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Vec<PrFile>> {
        self.client()?.compare_commits(owner, repo, base, head)
    }

    /// Changes from a local review checkpoint to a fetched, immutable PR head.
    pub fn get_checkpoint_files(
        &self,
        owner: &str,
        repo: &str,
        checkpoint: &str,
        head: &str,
    ) -> Result<Vec<PrFile>> {
        self.client()?
            .compare_checkpoint(owner, repo, checkpoint, head)
    }

    /// Add a top-level comment; returns its ID.
    pub fn add_pr_comment(&self, pr_node_id: &str, body: &str) -> Result<String> {
        let client = self.client()?;
        if body.is_empty() {
            return Err(Error::Other("comment body is required".into()));
        }
        client
            .add_comment(pr_node_id, body)
            .wrap_err("add PR comment")
    }

    /// Reply to a review thread; returns the comment ID.
    pub fn reply_to_thread(&self, thread_id: &str, body: &str) -> Result<String> {
        let client = self.client()?;
        if body.is_empty() {
            return Err(Error::Other("reply body is required".into()));
        }
        client
            .reply_to_thread(thread_id, body)
            .wrap_err("reply to thread")
    }

    pub fn resolve_thread(&self, thread_id: &str) -> Result<()> {
        self.client()?.resolve_thread(thread_id)
    }

    pub fn unresolve_thread(&self, thread_id: &str) -> Result<()> {
        self.client()?.unresolve_thread(thread_id)
    }

    /// Request reviews from users and teams (GraphQL node IDs).
    pub fn request_reviews(
        &self,
        pr_node_id: &str,
        user_ids: &[String],
        team_ids: &[String],
    ) -> Result<()> {
        self.client()?
            .request_reviews(pr_node_id, user_ids, team_ids)
    }

    /// Fetch a repo's labels from GitHub and cache them in the database.
    pub fn get_repo_labels(&self, owner: &str, repo: &str) -> Result<Vec<Label>> {
        let labels = self.client()?.get_repo_labels(owner, repo)?;
        if let Err(e) = self.shared.db.upsert_repo_labels(owner, repo, &labels) {
            eprintln!("warning: failed to cache labels for {owner}/{repo}: {e}");
        }
        Ok(labels)
    }

    /// Close the pull request without merging (no Go counterpart).
    pub fn close_pr(&self, pr_node_id: &str) -> Result<()> {
        self.client()?.close_pull_request(pr_node_id)
    }

    pub fn mark_ready_for_review(&self, pr_node_id: &str) -> Result<()> {
        self.client()?.mark_ready_for_review(pr_node_id)
    }

    pub fn add_labels(&self, pr_node_id: &str, label_ids: &[String]) -> Result<()> {
        self.client()?.add_labels(pr_node_id, label_ids)
    }

    pub fn remove_labels(&self, pr_node_id: &str, label_ids: &[String]) -> Result<()> {
        self.client()?.remove_labels(pr_node_id, label_ids)
    }

    // ---- Org members and teams ----

    /// Cached members of an org (empty when none are cached).
    pub fn get_org_members(&self, org: &str) -> Result<Vec<User>> {
        self.shared.db.get_org_members(org)
    }

    /// Search org members in the cache; with an empty cache, start a background sync and
    /// search GitHub instead.
    pub fn search_org_members(&self, org: &str, query: &str) -> Result<Vec<User>> {
        let client = self.client()?;
        let count = self.shared.db.get_org_member_count(org).unwrap_or(0);
        if count > 0 {
            return self.shared.db.search_org_members(org, query);
        }
        // Start one background sync at a time.
        if !self
            .shared
            .member_sync_in_flight
            .swap(true, Ordering::AcqRel)
        {
            let shared = Arc::clone(self.shared);
            let org_owned = org.to_string();
            let spawned = std::thread::Builder::new()
                .name("review-deck-member-sync".into())
                .spawn(move || {
                    let _ = PullRequestService::new(&shared).sync_org_members(&org_owned);
                    shared.member_sync_in_flight.store(false, Ordering::Release);
                });
            if let Err(e) = spawned {
                eprintln!("sync org members for {org}: spawn thread: {e}");
                self.shared
                    .member_sync_in_flight
                    .store(false, Ordering::Release);
            }
        }
        client.search_org_members(org, query)
    }

    /// Fetch every member of an org and replace the cache.
    pub fn sync_org_members(&self, org: &str) -> Result<()> {
        let client = self.client()?;
        let members = client
            .list_org_members(org)
            .wrap_err(&format!("list org members for {org}"))?;
        self.shared.db.upsert_org_members(org, &members)
    }

    /// Sync org members only when the cache is older than `max_age`.
    pub fn sync_org_members_if_stale(&self, org: &str, max_age: Duration) -> Result<()> {
        let synced_at = self.shared.db.get_org_members_synced_at(org)?;
        if member_cache_fresh(synced_at, max_age) {
            return Ok(());
        }
        self.sync_org_members(org)
    }

    /// Fetch the viewer's teams in an org into `tracked_teams` (new teams start enabled).
    pub fn sync_teams_for_org(&self, org: &str) -> Result<()> {
        let client = self.client()?;
        let teams = client
            .get_viewer_teams(org)
            .wrap_err(&format!("get teams for {org}"))?;
        self.shared.db.upsert_tracked_teams(org, &teams)
    }

    // ---- On-demand detail queries ----

    pub fn get_single_pr(&self, owner: &str, repo_name: &str, number: i64) -> Result<PullRequest> {
        self.client()?
            .get_single_pr(owner, repo_name, number)
            .wrap_err("fetch single PR")
    }

    /// Fetch a PR by node ID and cache it.
    pub fn get_single_pr_by_node_id(&self, node_id: &str) -> Result<PullRequest> {
        let pr = self
            .client()?
            .get_single_pr_by_node_id(node_id)
            .wrap_err("fetch single PR by node ID")?;
        self.upsert(std::slice::from_ref(&pr));
        Ok(pr)
    }

    pub fn get_pr_check_runs(&self, node_id: &str) -> Result<Vec<CheckRun>> {
        self.client()?
            .get_pr_check_runs(node_id)
            .wrap_err("fetch check runs")
    }

    pub fn get_pr_comments(&self, node_id: &str) -> Result<PrComments> {
        self.client()?
            .get_pr_comments(node_id)
            .wrap_err("fetch pr comments")
    }

    pub fn get_file_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        git_ref: &str,
    ) -> Result<String> {
        self.client()?
            .get_file_content(owner, repo, path, git_ref)
            .wrap_err("fetch file content")
    }

    pub fn get_pr_files(&self, owner: &str, repo: &str, number: i64) -> Result<Vec<PrFile>> {
        self.client()?
            .get_pr_files(owner, repo, number)
            .wrap_err("fetch PR files")
    }

    pub fn get_pr_commits(&self, node_id: &str) -> Result<Vec<PrCommit>> {
        self.client()?
            .get_pr_commits(node_id)
            .wrap_err("fetch pr commits")
    }

    /// Drop PRs whose only request for the viewer comes from a disabled team (Go's
    /// `filterDisabledTeamPRs`), matching the poller's notification rule.
    fn filter_disabled_team_prs(&self, page: &mut PrPage, login: &str) {
        let disabled = match self.shared.db.get_disabled_team_slugs() {
            Ok(d) if !d.is_empty() => d,
            _ => return,
        };
        page.pull_requests
            .retain(|pr| !is_only_disabled_team_request(pr, &disabled, login));
    }

    // ---- Metrics ----

    /// Metrics snapshots from the last `days_back` days.
    pub fn get_metrics_history(&self, days_back: i64) -> Result<Vec<MetricsSnapshot>> {
        self.shared
            .db
            .get_metrics_snapshots(instant_days_ago(days_back))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Error;
    use crate::github::fake::{FakeTransport, json_response};
    use crate::services::local_date_days_ago;
    use crate::services::test_support::*;

    fn bots() -> &'static str {
        " -author:app/dependabot"
    }

    #[test]
    fn all_repos_searches_exclude_every_tracked_orgs_repos() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql("search(", &search_response(vec![]));
        let prs = core.pull_requests();
        let run = || {
            prs.get_my_prs_all_repos_page(10, "").unwrap();
            prs.get_my_recent_merged_all_repos_page(14, 10, "").unwrap();
            prs.get_review_requests_all_repos_page(10, "", false)
                .unwrap();
            prs.get_review_requests_all_repos_page(10, "", true)
                .unwrap();
            prs.get_reviewed_by_me_all_repos_page(10, "").unwrap();
        };
        run();
        let before = search_queries(&fake);
        assert_eq!(before.len(), 5);
        assert!(before.iter().all(|q| !q.contains("-repo:")), "{before:?}");

        let settings = core.settings();
        for org in ["acme", "globex"] {
            settings.add_tracked_org(org).unwrap();
        }
        settings.add_excluded_repo("acme", "legacy").unwrap();
        settings.add_excluded_repo("globex", "sandbox").unwrap();
        // An untracked org's exclusions do not apply.
        settings.add_excluded_repo("initech", "tps").unwrap();
        run();
        let after = &search_queries(&fake)[5..];
        for (old, new) in before.iter().zip(after) {
            assert_eq!(
                new,
                &format!("{old} -repo:acme/legacy -repo:globex/sandbox"),
                "the qualifiers are appended to the unchanged query"
            );
        }
    }

    #[test]
    fn review_age_window_bots_and_excluded_repos_reach_query() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql("search(", &search_response(vec![]));
        let settings = core.settings();
        settings.set_review_max_age_days(3).unwrap();
        settings.set_filter_bots(true).unwrap();
        settings.add_excluded_repo("acme", "legacy").unwrap();

        core.pull_requests()
            .get_review_requests_page("acme", 10, "")
            .unwrap();
        core.pull_requests()
            .get_my_prs_page("acme", 10, "")
            .unwrap();

        let queries = search_queries(&fake);
        let since = local_date_days_ago(3).format("%Y-%m-%d").to_string();
        assert!(
            queries[0].starts_with(&format!(
                "is:pr review-requested:me is:open sort:updated-desc updated:>={since}"
            )),
            "{}",
            queries[0]
        );
        assert!(queries[0].contains(bots()), "{}", queries[0]);
        assert!(queries[0].contains("-repo:acme/legacy"), "{}", queries[0]);
        assert!(
            queries[1].starts_with("is:pr author:me is:open"),
            "{}",
            queries[1]
        );
        assert!(queries[1].contains("-repo:acme/legacy"));

        settings.set_filter_bots(false).unwrap();
        settings.set_review_max_age_days(400).unwrap();
        core.pull_requests()
            .get_reviewed_by_me_all_repos_page(10, "")
            .unwrap();
        let q = search_queries(&fake).pop().unwrap();
        let since = local_date_days_ago(90).format("%Y-%m-%d").to_string();
        assert!(q.ends_with(&format!("updated:>={since}")), "{q}");
        assert!(!q.contains(bots()), "{q}");
    }

    #[test]
    fn viewer_login_is_cached_until_client_changes() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql("search(", &search_response(vec![]));
        let prs = core.pull_requests();
        prs.get_my_prs_all_repos_page(10, "").unwrap();
        prs.get_my_prs_all_repos_page(10, "").unwrap();
        let viewer_calls = |f: &FakeTransport| {
            f.graphql_calls()
                .iter()
                .filter(|c| c.query.starts_with("{viewer{"))
                .count()
        };
        // One from login, one for the first page.
        assert_eq!(viewer_calls(&fake), 2);
        core.auth().login("tok2").unwrap();
        prs.get_my_prs_all_repos_page(10, "").unwrap();
        assert_eq!(viewer_calls(&fake), 4);
    }

    #[test]
    fn disabled_team_only_requests_are_filtered_and_pages_cached() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        core.db()
            .upsert_tracked_teams(
                "acme",
                &[crate::github::models::Team {
                    slug: "infra".into(),
                    name: "Infra".into(),
                }],
            )
            .unwrap();
        core.db().set_team_enabled("acme", "infra", false).unwrap();
        let team = json!({"requestedReviewer": {"slug": "infra", "name": "Infra"}});
        let me = json!({"requestedReviewer": {"login": "me"}});
        fake.on_graphql(
            "search(",
            &search_response(vec![
                pr_node(
                    "PR_team",
                    "api",
                    json!({"reviewRequests": {"nodes": [team]}}),
                ),
                pr_node(
                    "PR_both",
                    "api",
                    json!({"reviewRequests": {"nodes": [team, me]}}),
                ),
                pr_node("PR_none", "api", json!({})),
            ]),
        );
        let page = core
            .pull_requests()
            .get_review_requests_all_repos_page(10, "", false)
            .unwrap();
        let ids: Vec<&str> = page
            .pull_requests
            .iter()
            .map(|p| p.node_id.as_str())
            .collect();
        assert_eq!(ids, ["PR_both", "PR_none"]);
        assert!(core.db().get_pull_request("PR_both").unwrap().is_some());
    }

    #[test]
    fn merge_falls_back_to_merge_queue() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql("mergePullRequest", r#"{"data":{"mergePullRequest":{}}}"#);
        assert_eq!(
            core.pull_requests().merge_pr("PR_1", "SQUASH").unwrap(),
            "merged"
        );

        fake.on_graphql(
            "mergePullRequest",
            r#"{"errors":[{"message":"Changes must be made through the merge queue"}]}"#,
        );
        fake.on_graphql(
            "enqueuePullRequest",
            r#"{"data":{"enqueuePullRequest":{}}}"#,
        );
        assert_eq!(
            core.pull_requests().merge_pr("PR_1", "MERGE").unwrap(),
            "enqueued"
        );

        fake.on_graphql(
            "mergePullRequest",
            r#"{"errors":[{"message":"not mergeable"}]}"#,
        );
        let err = core.pull_requests().merge_pr("PR_1", "MERGE").unwrap_err();
        assert!(err.to_string().contains("not mergeable"), "{err}");

        fake.on_graphql_response(
            "mergePullRequest",
            504,
            r#"{"message":"merge queue temporarily unavailable"}"#,
        );
        let err = core.pull_requests().merge_pr("PR_1", "MERGE").unwrap_err();
        assert!(err.github().unwrap().mutation_outcome_unknown());
        assert_eq!(
            fake.graphql_calls()
                .iter()
                .filter(|call| call.query.contains("enqueuePullRequest"))
                .count(),
            1,
            "only the definitive rejection may enqueue",
        );
    }

    #[test]
    fn validation_errors_match_go() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        let prs = core.pull_requests();
        assert_eq!(
            prs.request_changes_pr("PR", "").unwrap_err().to_string(),
            "a review body is required when requesting changes"
        );
        assert_eq!(
            prs.submit_batch_review("PR", "", "REQUEST_CHANGES", &[])
                .unwrap_err()
                .to_string(),
            "a review body or comments are required when requesting changes"
        );
        assert_eq!(
            prs.add_pr_comment("PR", "").unwrap_err().to_string(),
            "comment body is required"
        );
        assert_eq!(
            prs.reply_to_thread("T", "").unwrap_err().to_string(),
            "reply body is required"
        );

        core.auth().logout().unwrap();
        assert!(matches!(
            core.pull_requests().approve_pr("PR", ""),
            Err(Error::NotAuthenticated)
        ));
    }

    #[test]
    fn stale_viewer_cache_is_not_used() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql("search(", &search_response(vec![]));
        let old = core.shared.client_generation();
        core.auth().login("tok").unwrap();
        *core.shared.viewer_login_cache() = Some((old, "ghost".into()));
        core.pull_requests().get_my_prs_page("", 10, "").unwrap();
        assert!(search_queries(&fake)[0].contains("author:me"));
    }

    #[test]
    fn only_one_background_member_sync_runs() {
        use std::sync::atomic::Ordering;
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql("search(", r#"{"data":{"search":{"nodes":[]}}}"#);
        fake.on_graphql(
            "membersWithRole",
            r#"{"data":{"organization":{"membersWithRole":{"nodes":[],"pageInfo":{"hasNextPage":false}}}}}"#,
        );
        core.shared
            .member_sync_in_flight
            .store(true, Ordering::Release);
        core.pull_requests()
            .search_org_members("acme", "bo")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let syncs = |f: &FakeTransport| {
            f.graphql_calls()
                .iter()
                .filter(|c| c.query.contains("membersWithRole"))
                .count()
        };
        assert_eq!(syncs(&fake), 0, "a sync is already in flight");

        core.shared
            .member_sync_in_flight
            .store(false, Ordering::Release);
        core.pull_requests()
            .search_org_members("acme", "bo")
            .unwrap();
        for _ in 0..100 {
            if !core.shared.member_sync_in_flight.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(syncs(&fake), 1);
    }

    #[test]
    fn sync_org_members_if_stale_skips_fresh_cache() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql(
            "membersWithRole",
            r#"{"data":{"organization":{"membersWithRole":{"nodes":[{"login":"bob","id":"U_1"}],"pageInfo":{"hasNextPage":false}}}}}"#,
        );
        let prs = core.pull_requests();
        let day = std::time::Duration::from_secs(86_400);
        prs.sync_org_members_if_stale("acme", day).unwrap();
        assert_eq!(prs.get_org_members("acme").unwrap().len(), 1);
        let calls = fake.graphql_calls().len();
        prs.sync_org_members_if_stale("acme", day).unwrap();
        assert_eq!(
            fake.graphql_calls().len(),
            calls,
            "fresh cache is not refetched"
        );
        prs.sync_org_members_if_stale("acme", std::time::Duration::ZERO)
            .unwrap();
        assert_eq!(fake.graphql_calls().len(), calls + 1);
    }

    #[test]
    fn files_since_commit_uses_compare_api() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_get(
            "/compare/",
            json_response(r#"{"files":[{"filename":"a.rs"}]}"#),
        );
        let files = core
            .pull_requests()
            .get_files_since_commit("acme", "api", "abc", "def")
            .unwrap();
        assert_eq!(files[0].filename, "a.rs");
        assert!(
            fake.get_calls()[0]
                .0
                .contains("/repos/acme/api/compare/abc...def")
        );
    }
}
