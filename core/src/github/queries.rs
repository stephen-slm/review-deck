//! Pull request queries: a port of Go's `queries.go`.
//!
//! The GraphQL documents are the exact strings shurcooL/githubv4 builds from the Go query
//! structs; `parity_tests` checks them against requests recorded from the Go client.

// Signatures mirror the Go functions argument for argument.
#![allow(clippy::too_many_arguments)]

use std::time::Instant;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::models::{
    CheckRun, IssueComment, Label, PageInfo, PrComments, PrCommit, PrPage, PullRequest, Review,
    ReviewComment, ReviewRequest, ReviewThread, User,
};
use super::viewer::GqlPageInfo;
use super::{
    API_URL, Client, GithubError, decode_json, floor_char_boundary, since, truncate_query,
};
use crate::Result;
use crate::error::{ResultExt, wrap};
use crate::time::GoTime;

/// The `prFields` selection shared by the search and single-PR queries.
macro_rules! pr_fields {
    () => {
        "id,number,title,url,state,body,isDraft,isInMergeQueue,mergeable,reviewDecision,\
additions,deletions,changedFiles,headRefName,headRefOid,baseRefName,createdAt,updatedAt,\
mergedAt,closedAt,author{login,avatarUrl(size: 64)},mergedBy{login},repository{name,owner{login}},\
commits(last: 1){totalCount,nodes{commit{statusCheckRollup{state}}}},\
assignees(first: 10){nodes{login,avatarUrl(size: 32)}},labels(first: 20){nodes{id,name,color}},\
reviewRequests(first: 20){nodes{requestedReviewer{... on User{login},... on Team{name,slug}}}},\
reviews(first: 10){nodes{id,author{login,avatarUrl(size: 32)},state,body,submittedAt,commit{oid}}}"
    };
}

pub(super) const SEARCH_QUERY: &str = concat!(
    "query($cursor:String$first:Int!$query:String!){search(query: $query, type: ISSUE, first: $first, after: $cursor){issueCount,pageInfo{hasNextPage,endCursor},nodes{... on PullRequest{",
    pr_fields!(),
    "}}}}"
);
pub(super) const REPO_PRS_QUERY: &str = "query($cursor:String$first:Int!$name:String!$owner:String!$states:[PullRequestState!]!){repository(owner: $owner, name: $name){pullRequests(states: $states, first: $first, after: $cursor, orderBy: {field: UPDATED_AT, direction: DESC}){totalCount,pageInfo{hasNextPage,endCursor},nodes{id,number,title,url,state,isDraft,additions,deletions,changedFiles,headRefName,baseRefName,createdAt,updatedAt,author{login},repository{name,owner{login}}}}}}";
pub(super) const CHECK_RUNS_QUERY: &str = "query($id:ID!){node(id: $id){... on PullRequest{commits(last: 1){nodes{commit{checkSuites(first: 20){nodes{checkRuns(first: 50){nodes{name,status,conclusion,detailsUrl}}}}}}}}}}";
pub(super) const SINGLE_PR_QUERY: &str = concat!(
    "query($name:String!$number:Int!$owner:String!){repository(owner: $owner, name: $name){pullRequest(number: $number){",
    pr_fields!(),
    "}}}"
);
pub(super) const SINGLE_PR_BY_NODE_ID_QUERY: &str = concat!(
    "query($id:ID!){node(id: $id){... on PullRequest{",
    pr_fields!(),
    "}}}"
);
pub(super) const PR_COMMENTS_QUERY: &str = "query($id:ID!){node(id: $id){... on PullRequest{comments(first: 100){nodes{id,url,author{login,avatarUrl(size: 32)},body,createdAt}},reviewThreads(first: 100){nodes{id,isResolved,path,line,comments(first: 50){nodes{id,url,author{login,avatarUrl(size: 32)},body,path,originalLine,diffHunk,createdAt}}}}}}}";
pub(super) const PR_COMMITS_QUERY: &str = "query($id:ID!){node(id: $id){... on PullRequest{commits(first: 250){nodes{commit{oid,messageHeadline,message,additions,deletions,author{name,user{login,avatarUrl(size: 32)}},committedDate}}}}}}";
pub(super) const REPO_LABELS_QUERY: &str = "query($cursor:String$owner:String!$repo:String!){repository(owner: $owner, name: $repo){labels(first: 100, after: $cursor, orderBy: {field: NAME, direction: ASC}){nodes{id,name,color},pageInfo{hasNextPage,endCursor}}}}";

/// Appended to search queries when bot filtering is enabled.
pub(crate) const BOT_EXCLUSIONS: &str = " -author:app/dependabot -author:dependabot[bot] -author:app/renovate -author:renovate[bot] -author:app/github-actions -author:github-actions[bot] -author:app/snyk-bot -author:snyk-bot";

/// GitHub's `PullRequestState` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PullRequestState {
    Open,
    Closed,
    Merged,
}

impl PullRequestState {
    fn as_str(self) -> &'static str {
        match self {
            PullRequestState::Open => "OPEN",
            PullRequestState::Closed => "CLOSED",
            PullRequestState::Merged => "MERGED",
        }
    }
}

// ---- Response shapes (inline fragments are flattened into their parent object) ----

#[derive(Default, Deserialize)]
#[serde(default)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Login {
    login: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Avatar {
    login: String,
    avatar_url: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Repository {
    name: String,
    owner: Login,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StatusCheckRollup {
    state: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RollupCommit {
    status_check_rollup: Option<StatusCheckRollup>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RollupCommitNode {
    commit: RollupCommit,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PrCommitsSummary {
    total_count: i64,
    nodes: Vec<RollupCommitNode>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct GqlLabel {
    id: String,
    name: String,
    color: String,
}

/// `requestedReviewer { ... on User { login }, ... on Team { name, slug } }`.
#[derive(Default, Deserialize)]
#[serde(default)]
struct RequestedReviewer {
    login: String,
    #[allow(dead_code)]
    name: String,
    slug: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlReviewRequest {
    requested_reviewer: RequestedReviewer,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Oid {
    oid: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlReview {
    id: String,
    author: Avatar,
    state: String,
    body: String,
    submitted_at: GoTime,
    commit: Oid,
}

/// Go's `prFields`.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct PrFields {
    id: String,
    number: i64,
    title: String,
    url: String,
    state: String,
    body: String,
    is_draft: bool,
    is_in_merge_queue: bool,
    mergeable: String,
    review_decision: String,
    additions: i64,
    deletions: i64,
    changed_files: i64,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
    created_at: GoTime,
    updated_at: GoTime,
    merged_at: Option<GoTime>,
    closed_at: Option<GoTime>,
    author: Avatar,
    merged_by: Option<Login>,
    repository: Repository,
    commits: PrCommitsSummary,
    assignees: Nodes<Avatar>,
    labels: Nodes<GqlLabel>,
    review_requests: Nodes<GqlReviewRequest>,
    reviews: Nodes<GqlReview>,
}

/// Go's `convertPRFields`.
pub(crate) fn convert_pr_fields(pr: PrFields) -> PullRequest {
    let checks_status = pr
        .commits
        .nodes
        .into_iter()
        .next()
        .and_then(|n| n.commit.status_check_rollup)
        .map(|r| r.state)
        .unwrap_or_default();

    PullRequest {
        node_id: pr.id,
        number: pr.number,
        url: pr.url,
        repo_owner: pr.repository.owner.login,
        repo_name: pr.repository.name,
        title: pr.title,
        body: pr.body,
        head_ref: pr.head_ref_name,
        head_ref_oid: pr.head_ref_oid,
        base_ref: pr.base_ref_name,
        state: pr.state,
        is_draft: pr.is_draft,
        is_in_merge_queue: pr.is_in_merge_queue,
        mergeable: pr.mergeable,
        review_decision: pr.review_decision,
        author: pr.author.login,
        author_avatar: pr.author.avatar_url,
        additions: pr.additions,
        deletions: pr.deletions,
        changed_files: pr.changed_files,
        commit_count: pr.commits.total_count,
        assignees: pr
            .assignees
            .nodes
            .into_iter()
            .map(|a| User {
                login: a.login,
                avatar_url: a.avatar_url,
                ..Default::default()
            })
            .collect(),
        review_requests: pr
            .review_requests
            .nodes
            .into_iter()
            .filter_map(|rr| {
                let r = rr.requested_reviewer;
                if !r.login.is_empty() {
                    Some(ReviewRequest {
                        reviewer: r.login,
                        reviewer_type: "user".into(),
                    })
                } else if !r.slug.is_empty() {
                    Some(ReviewRequest {
                        reviewer: r.slug,
                        reviewer_type: "team".into(),
                    })
                } else {
                    None
                }
            })
            .collect(),
        reviews: pr
            .reviews
            .nodes
            .into_iter()
            .map(|r| Review {
                id: r.id,
                author: r.author.login,
                author_avatar: r.author.avatar_url,
                state: r.state,
                body: r.body,
                submitted_at: r.submitted_at,
                commit_oid: r.commit.oid,
            })
            .collect(),
        labels: pr
            .labels
            .nodes
            .into_iter()
            .map(|l| Label {
                id: l.id,
                name: l.name,
                color: l.color,
            })
            .collect(),
        checks_status,
        created_at: pr.created_at,
        updated_at: pr.updated_at,
        merged_at: pr.merged_at,
        closed_at: pr.closed_at,
        merged_by: pr.merged_by.map(|m| m.login).unwrap_or_default(),
    }
}

/// Go's `prFieldsLight`: scalar fields only, to avoid GitHub GraphQL timeouts.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct PrFieldsLight {
    id: String,
    number: i64,
    title: String,
    url: String,
    state: String,
    is_draft: bool,
    additions: i64,
    deletions: i64,
    changed_files: i64,
    head_ref_name: String,
    base_ref_name: String,
    created_at: GoTime,
    updated_at: GoTime,
    author: Login,
    repository: Repository,
}

/// Go's `convertPRFieldsLight`.
pub(crate) fn convert_pr_fields_light(pr: PrFieldsLight) -> PullRequest {
    PullRequest {
        node_id: pr.id,
        number: pr.number,
        url: pr.url,
        repo_owner: pr.repository.owner.login,
        repo_name: pr.repository.name,
        title: pr.title,
        head_ref: pr.head_ref_name,
        base_ref: pr.base_ref_name,
        state: pr.state,
        is_draft: pr.is_draft,
        additions: pr.additions,
        deletions: pr.deletions,
        changed_files: pr.changed_files,
        author: pr.author.login,
        created_at: pr.created_at,
        updated_at: pr.updated_at,
        ..Default::default()
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SearchResult {
    issue_count: i64,
    page_info: GqlPageInfo,
    nodes: Vec<PrFields>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SearchData {
    search: SearchResult,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RepoPullRequests {
    #[allow(dead_code)]
    total_count: i64,
    page_info: GqlPageInfo,
    nodes: Vec<PrFieldsLight>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RepoPrsRepository {
    pull_requests: RepoPullRequests,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RepoPrsData {
    repository: RepoPrsRepository,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct NodeData<T> {
    node: T,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlCheckRun {
    name: String,
    status: String,
    conclusion: String,
    details_url: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CheckSuite {
    check_runs: Nodes<GqlCheckRun>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CheckSuitesCommit {
    check_suites: Nodes<CheckSuite>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CheckSuitesCommitNode {
    commit: CheckSuitesCommit,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CheckRunsPr {
    commits: Nodes<CheckSuitesCommitNode>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlIssueComment {
    id: String,
    url: String,
    author: Avatar,
    body: String,
    created_at: GoTime,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlReviewComment {
    id: String,
    url: String,
    author: Avatar,
    body: String,
    path: String,
    original_line: i64,
    diff_hunk: String,
    created_at: GoTime,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlReviewThread {
    id: String,
    is_resolved: bool,
    path: String,
    line: i64,
    comments: Nodes<GqlReviewComment>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CommentsPr {
    comments: Nodes<GqlIssueComment>,
    review_threads: Nodes<GqlReviewThread>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SinglePrRepository {
    #[serde(rename = "pullRequest")]
    pull_request: PrFields,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SinglePrData {
    repository: SinglePrRepository,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CommitAuthor {
    name: String,
    user: Option<Avatar>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct GqlCommit {
    oid: String,
    message_headline: String,
    message: String,
    additions: i64,
    deletions: i64,
    author: CommitAuthor,
    committed_date: GoTime,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct GqlCommitNode {
    commit: GqlCommit,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CommitsPr {
    commits: Nodes<GqlCommitNode>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LabelsConnection {
    nodes: Vec<GqlLabel>,
    page_info: GqlPageInfo,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LabelsRepository {
    labels: LabelsConnection,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LabelsData {
    repository: LabelsRepository,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RestSearchUser {
    login: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RestSearchItem {
    number: i64,
    title: String,
    html_url: String,
    state: String,
    draft: bool,
    node_id: String,
    created_at: String,
    updated_at: String,
    user: RestSearchUser,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RestSearchResult {
    items: Vec<RestSearchItem>,
}

// ---- Query-string helpers ----

/// Append the bot exclusions and `-repo:` qualifiers (Go's `buildQuery`).
pub fn build_query(base: &str, filter_bots: bool, excluded_repos: &[String]) -> String {
    let mut q = base.to_string();
    if filter_bots {
        q.push_str(BOT_EXCLUSIONS);
    }
    for repo in excluded_repos {
        q.push_str(" -repo:");
        q.push_str(repo);
    }
    q
}

/// ` repo:a/b repo:c/d` for the given `owner/name` entries; empty means unscoped.
pub fn build_repo_scope(repos: &[String]) -> String {
    repos.iter().map(|r| format!(" repo:{r}")).collect()
}

/// Owner and repo from `https://github.com/owner/repo/pull/123`.
pub fn parse_repo_from_url(pr_url: &str) -> (String, String) {
    let trimmed = pr_url.strip_prefix("https://github.com/").unwrap_or(pr_url);
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() >= 2 {
        (parts[0].to_string(), parts[1].to_string())
    } else {
        (String::new(), String::new())
    }
}

/// Go's `since.Format("2006-01-02")`.
fn date(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// ` updated:>=YYYY-MM-DD` when `since` is set (Go skips it for the zero time).
fn updated_since(since: Option<NaiveDate>) -> String {
    since
        .map(|d| format!(" updated:>={}", date(d)))
        .unwrap_or_default()
}

/// Go's RFC 3339 parse, ignoring errors (zero time).
fn parse_rfc3339(s: &str) -> GoTime {
    DateTime::parse_from_rfc3339(s)
        .map(|t| GoTime(t.with_timezone(&Utc)))
        .unwrap_or_default()
}

fn node_variables(node_id: &str) -> Option<Value> {
    Some(json!({ "id": node_id }))
}

impl Client {
    /// Run a search query, retrying once after 3s on a transient error. Partial data
    /// returned with the first error is discarded.
    fn search_with_retry(&self, tag: &str, variables: &Value) -> Result<SearchData> {
        match self.graphql::<SearchData>(SEARCH_QUERY, Some(variables.clone())) {
            Err(e) if e.is_transient() => {
                self.logf(
                    tag,
                    &format!(
                        "transient error, retrying in {}: {e}",
                        super::go_duration(self.retry_delay())
                    ),
                );
                std::thread::sleep(self.retry_delay());
                self.graphql(SEARCH_QUERY, Some(variables.clone()))
            }
            other => other,
        }
    }

    /// Fetch every page of a search (used by the background poller).
    fn search_all_prs(&self, query_str: &str) -> Result<Vec<PullRequest>> {
        let start = Instant::now();
        self.logf(
            "gql:searchAll",
            &format!("query={:?} pageSize=10", truncate_query(query_str, 120)),
        );

        let mut variables = json!({ "query": query_str, "first": 10, "cursor": null });
        let mut all = Vec::new();
        let mut pages = 0;
        loop {
            let q = match self.search_with_retry("gql:searchAll", &variables) {
                Ok(q) => q,
                Err(e) => {
                    self.logf(
                        "gql:searchAll",
                        &format!("ERROR after {pages} pages ({}): {e}", since(start)),
                    );
                    return Err(wrap("github graphql search", e));
                }
            };
            pages += 1;
            let search = q.search;
            all.extend(search.nodes.into_iter().map(convert_pr_fields));
            if !search.page_info.has_next_page {
                break;
            }
            variables["cursor"] = Value::String(search.page_info.end_cursor);
        }

        self.logf(
            "gql:searchAll",
            &format!(
                "OK {} PRs across {pages} pages in {}",
                all.len(),
                since(start)
            ),
        );
        Ok(all)
    }

    /// Fetch one page of a search (used by the UI). `cursor` is `""` for the first page.
    fn search_prs_page(&self, query_str: &str, page_size: i64, cursor: &str) -> Result<PrPage> {
        let page_size = if page_size <= 0 || page_size > 10 {
            10
        } else {
            page_size
        };

        let start = Instant::now();
        let cursor_label = if cursor.is_empty() {
            "(first)".to_string()
        } else if cursor.len() > 12 {
            format!("{}...", &cursor[..floor_char_boundary(cursor, 12)])
        } else {
            cursor.to_string()
        };
        self.logf(
            "gql:searchPage",
            &format!(
                "query={:?} pageSize={page_size} cursor={cursor_label}",
                truncate_query(query_str, 120)
            ),
        );

        let cursor_value = if cursor.is_empty() {
            Value::Null
        } else {
            Value::String(cursor.to_string())
        };
        let variables = json!({ "query": query_str, "first": page_size, "cursor": cursor_value });

        let q = match self.search_with_retry("gql:searchPage", &variables) {
            Ok(q) => q,
            Err(e) => {
                self.logf("gql:searchPage", &format!("ERROR ({}): {e}", since(start)));
                return Err(wrap("github graphql search", e));
            }
        };

        let search = q.search;
        let page = PrPage {
            page_info: PageInfo {
                has_next_page: search.page_info.has_next_page,
                end_cursor: search.page_info.end_cursor,
                total_count: search.issue_count,
            },
            pull_requests: search.nodes.into_iter().map(convert_pr_fields).collect(),
        };

        self.logf(
            "gql:searchPage",
            &format!(
                "OK {} PRs (total={} hasNext={}) in {}",
                page.pull_requests.len(),
                page.page_info.total_count,
                page.page_info.has_next_page,
                since(start)
            ),
        );
        Ok(page)
    }

    // ---- REST API for viewer's PRs (most reliable) ----

    /// All of the authenticated user's open PRs, via the REST search API (first 30).
    pub fn get_viewer_open_prs(&self) -> Result<Vec<PullRequest>> {
        let start = Instant::now();
        self.logf("rest:myPRs", "fetching all open PRs");

        let viewer = self.get_viewer().wrap_err("get viewer")?;

        let url = format!(
            "{API_URL}/search/issues?q=is:pr+author:{}+is:open&sort=updated&order=desc&per_page=30",
            viewer.login
        );
        let response = match self.rest_get(&url, "application/vnd.github+json") {
            Ok(r) => r,
            Err(e) => {
                self.logf("rest:myPRs", &format!("ERROR ({}): {e}", since(start)));
                return Err(wrap("search PRs", e));
            }
        };
        if response.status != 200 {
            self.logf(
                "rest:myPRs",
                &format!(
                    "ERROR ({}): status {}: {}",
                    since(start),
                    response.status,
                    String::from_utf8_lossy(&response.body)
                ),
            );
            let message = format!("search PRs: HTTP {}", response.status);
            return Err(GithubError::from_status(&response, message).into());
        }

        let result: RestSearchResult =
            decode_json(&response.body).wrap_err("decode search results")?;

        let prs: Vec<PullRequest> = result
            .items
            .into_iter()
            .map(|item| {
                let (repo_owner, repo_name) = parse_repo_from_url(&item.html_url);
                PullRequest {
                    node_id: item.node_id,
                    number: item.number,
                    url: item.html_url,
                    title: item.title,
                    state: item.state.to_uppercase(),
                    is_draft: item.draft,
                    author: item.user.login,
                    repo_owner,
                    repo_name,
                    created_at: parse_rfc3339(&item.created_at),
                    updated_at: parse_rfc3339(&item.updated_at),
                    ..Default::default()
                }
            })
            .collect();

        self.logf(
            "rest:myPRs",
            &format!("OK {} PRs in {}", prs.len(), since(start)),
        );
        Ok(prs)
    }

    // ---- Repository PR connection (bypasses search index) ----

    /// PRs from a repository's `pullRequests` connection (50 per page, up to `max_pages`),
    /// optionally filtered by author. More reliable than search on large repos. On error,
    /// Go also returned the PRs fetched so far; every caller discarded them.
    // Unused, as in Go (`fetchRepoPRs` has no callers); kept for parity.
    #[allow(dead_code)]
    pub(crate) fn fetch_repo_prs(
        &self,
        owner: &str,
        repo: &str,
        states: &[PullRequestState],
        author: &str,
        max_pages: usize,
    ) -> Result<Vec<PullRequest>> {
        let start = Instant::now();
        let state_list: Vec<&str> = states.iter().map(|s| s.as_str()).collect();
        self.logf(
            "gql:repoPRs",
            &format!(
                "owner={owner} repo={repo} states=[{}] author={author:?} maxPages={max_pages}",
                state_list.join(" ")
            ),
        );

        let mut variables = json!({
            "owner": owner,
            "name": repo,
            "states": states,
            "first": 50,
            "cursor": null,
        });

        let mut all = Vec::new();
        let mut pages = 0;
        while pages < max_pages {
            let q: RepoPrsData = match self.graphql(REPO_PRS_QUERY, Some(variables.clone())) {
                Ok(q) => q,
                Err(e) => {
                    self.logf(
                        "gql:repoPRs",
                        &format!("ERROR after {pages} pages ({}): {e}", since(start)),
                    );
                    return Err(wrap("repository pullRequests", e));
                }
            };
            pages += 1;

            let connection = q.repository.pull_requests;
            all.extend(
                connection
                    .nodes
                    .into_iter()
                    .map(convert_pr_fields_light)
                    .filter(|pr| {
                        author.is_empty() || pr.author.to_lowercase() == author.to_lowercase()
                    }),
            );

            if !connection.page_info.has_next_page {
                break;
            }
            variables["cursor"] = Value::String(connection.page_info.end_cursor);
        }

        self.logf(
            "gql:repoPRs",
            &format!(
                "OK {} PRs (filtered) across {pages} pages in {}",
                all.len(),
                since(start)
            ),
        );
        Ok(all)
    }

    // ---- Fetch-all variants (used by poller) ----

    /// All open PRs authored by `user` across every org.
    pub fn get_my_open_prs(
        &self,
        _org: &str,
        user: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<Vec<PullRequest>> {
        let q = build_query(
            &format!("is:pr author:{user} is:open sort:updated-desc"),
            filter_bots,
            excluded_repos,
        );
        self.search_all_prs(&q)
    }

    /// All PRs authored by `user` merged on or after `since`.
    pub fn get_my_recent_merged_prs(
        &self,
        _org: &str,
        user: &str,
        since: NaiveDate,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<Vec<PullRequest>> {
        let q = build_query(
            &format!(
                "is:pr author:{user} is:merged merged:>={} sort:updated-desc",
                date(since)
            ),
            filter_bots,
            excluded_repos,
        );
        self.search_all_prs(&q)
    }

    /// All open PRs with a pending review request for `user`, updated on or after `since`.
    pub fn get_review_requests_for_user(
        &self,
        _org: &str,
        user: &str,
        since: Option<NaiveDate>,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<Vec<PullRequest>> {
        let q = format!(
            "is:pr review-requested:{user} is:open sort:updated-desc{}",
            updated_since(since)
        );
        self.search_all_prs(&build_query(&q, filter_bots, excluded_repos))
    }

    /// All open PRs with a pending review request for `org/team`.
    pub fn get_team_review_requests(
        &self,
        org: &str,
        team: &str,
        since: Option<NaiveDate>,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<Vec<PullRequest>> {
        let q = format!(
            "is:pr team-review-requested:{org}/{team} is:open org:{org} sort:updated-desc{}",
            updated_since(since)
        );
        self.search_all_prs(&build_query(&q, filter_bots, excluded_repos))
    }

    /// All open PRs `user` has reviewed.
    pub fn get_reviewed_by_user(
        &self,
        _org: &str,
        user: &str,
        since: Option<NaiveDate>,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<Vec<PullRequest>> {
        let q = format!(
            "is:pr reviewed-by:{user} is:open sort:updated-desc{}",
            updated_since(since)
        );
        self.search_all_prs(&build_query(&q, filter_bots, excluded_repos))
    }

    // ---- Paginated variants (used by the UI) ----

    pub fn get_my_open_prs_page(
        &self,
        _org: &str,
        user: &str,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = build_query(
            &format!("is:pr author:{user} is:open sort:updated-desc"),
            filter_bots,
            excluded_repos,
        );
        self.search_prs_page(&q, page_size, cursor)
    }

    pub fn get_my_recent_merged_prs_page(
        &self,
        _org: &str,
        user: &str,
        since: NaiveDate,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = build_query(
            &format!(
                "is:pr author:{user} is:merged merged:>={} sort:updated-desc",
                date(since)
            ),
            filter_bots,
            excluded_repos,
        );
        self.search_prs_page(&q, page_size, cursor)
    }

    pub fn get_review_requests_page(
        &self,
        _org: &str,
        user: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = format!(
            "is:pr review-requested:{user} is:open sort:updated-desc{}",
            updated_since(since)
        );
        self.search_prs_page(
            &build_query(&q, filter_bots, excluded_repos),
            page_size,
            cursor,
        )
    }

    pub fn get_team_review_requests_page(
        &self,
        org: &str,
        team: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = format!(
            "is:pr team-review-requested:{org}/{team} is:open org:{org} sort:updated-desc{}",
            updated_since(since)
        );
        self.search_prs_page(
            &build_query(&q, filter_bots, excluded_repos),
            page_size,
            cursor,
        )
    }

    pub fn get_reviewed_by_user_page(
        &self,
        _org: &str,
        user: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = format!(
            "is:pr reviewed-by:{user} is:open sort:updated-desc{}",
            updated_since(since)
        );
        self.search_prs_page(
            &build_query(&q, filter_bots, excluded_repos),
            page_size,
            cursor,
        )
    }

    // ---- Repo-scoped fetch-all variants (used by poller) ----

    /// All of the viewer's open PRs (the repo arguments are ignored, as in Go).
    pub fn get_my_open_prs_for_repo(
        &self,
        _owner: &str,
        _repo: &str,
        _user: &str,
        _filter_bots: bool,
    ) -> Result<Vec<PullRequest>> {
        self.get_viewer_open_prs()
    }

    pub fn get_my_recent_merged_prs_for_repo(
        &self,
        owner: &str,
        repo: &str,
        user: &str,
        since: NaiveDate,
        filter_bots: bool,
    ) -> Result<Vec<PullRequest>> {
        let q = build_query(
            &format!(
                "is:pr author:{user} is:merged merged:>={} repo:{owner}/{repo}",
                date(since)
            ),
            filter_bots,
            &[],
        );
        self.search_all_prs(&q)
    }

    pub fn get_review_requests_for_repo(
        &self,
        owner: &str,
        repo: &str,
        user: &str,
        since: Option<NaiveDate>,
        filter_bots: bool,
    ) -> Result<Vec<PullRequest>> {
        let q = format!(
            "is:pr review-requested:{user} is:open repo:{owner}/{repo}{}",
            updated_since(since)
        );
        self.search_all_prs(&build_query(&q, filter_bots, &[]))
    }

    pub fn get_reviewed_by_user_for_repo(
        &self,
        owner: &str,
        repo: &str,
        user: &str,
        since: Option<NaiveDate>,
        filter_bots: bool,
    ) -> Result<Vec<PullRequest>> {
        let q = format!(
            "is:pr reviewed-by:{user} is:open repo:{owner}/{repo}{}",
            updated_since(since)
        );
        self.search_all_prs(&build_query(&q, filter_bots, &[]))
    }

    // ---- Repo-scoped paginated variants (used by the UI) ----

    /// All of the viewer's open PRs as one page (the other arguments are ignored, as in Go).
    pub fn get_my_open_prs_for_repo_page(
        &self,
        _owner: &str,
        _repo: &str,
        _user: &str,
        _page_size: i64,
        _cursor: &str,
        _filter_bots: bool,
    ) -> Result<PrPage> {
        let prs = self.get_viewer_open_prs()?;
        Ok(PrPage {
            page_info: PageInfo {
                total_count: prs.len() as i64,
                ..Default::default()
            },
            pull_requests: prs,
        })
    }

    pub fn get_my_recent_merged_prs_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        user: &str,
        since: NaiveDate,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
    ) -> Result<PrPage> {
        let q = build_query(
            &format!(
                "is:pr author:{user} is:merged merged:>={} repo:{owner}/{repo}",
                date(since)
            ),
            filter_bots,
            &[],
        );
        self.search_prs_page(&q, page_size, cursor)
    }

    pub fn get_review_requests_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        user: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
    ) -> Result<PrPage> {
        let q = format!(
            "is:pr review-requested:{user} is:open repo:{owner}/{repo}{}",
            updated_since(since)
        );
        self.search_prs_page(&build_query(&q, filter_bots, &[]), page_size, cursor)
    }

    pub fn get_reviewed_by_user_for_repo_page(
        &self,
        owner: &str,
        repo: &str,
        user: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
    ) -> Result<PrPage> {
        let q = format!(
            "is:pr reviewed-by:{user} is:open repo:{owner}/{repo}{}",
            updated_since(since)
        );
        self.search_prs_page(&build_query(&q, filter_bots, &[]), page_size, cursor)
    }

    // ---- Multi-repo paginated variants (used by "All Repos" mode) ----
    //
    // `excluded_repos` (`owner/name`) become `-repo:` qualifiers; empty leaves the query
    // as Go built it.

    pub fn get_my_open_prs_multi_repo_page(
        &self,
        repos: &[String],
        user: &str,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = build_query(
            &format!(
                "is:pr author:{user} is:open sort:updated-desc{}",
                build_repo_scope(repos)
            ),
            filter_bots,
            excluded_repos,
        );
        self.search_prs_page(&q, page_size, cursor)
    }

    pub fn get_my_recent_merged_prs_multi_repo_page(
        &self,
        repos: &[String],
        user: &str,
        since: NaiveDate,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = build_query(
            &format!(
                "is:pr author:{user} is:merged merged:>={} sort:updated-desc{}",
                date(since),
                build_repo_scope(repos)
            ),
            filter_bots,
            excluded_repos,
        );
        self.search_prs_page(&q, page_size, cursor)
    }

    /// Review requests across `repos`. `direct_only` excludes requests addressed only to
    /// teams.
    pub fn get_review_requests_multi_repo_page(
        &self,
        repos: &[String],
        user: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        direct_only: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let reviewer = if direct_only {
            "user-review-requested:@me".to_string()
        } else {
            format!("review-requested:{user}")
        };
        let q = format!(
            "is:pr {reviewer} is:open sort:updated-desc{}{}",
            build_repo_scope(repos),
            updated_since(since)
        );
        self.search_prs_page(
            &build_query(&q, filter_bots, excluded_repos),
            page_size,
            cursor,
        )
    }

    pub fn get_reviewed_by_user_multi_repo_page(
        &self,
        repos: &[String],
        user: &str,
        since: Option<NaiveDate>,
        page_size: i64,
        cursor: &str,
        filter_bots: bool,
        excluded_repos: &[String],
    ) -> Result<PrPage> {
        let q = format!(
            "is:pr reviewed-by:{user} is:open sort:updated-desc{}{}",
            build_repo_scope(repos),
            updated_since(since)
        );
        self.search_prs_page(
            &build_query(&q, filter_bots, excluded_repos),
            page_size,
            cursor,
        )
    }

    // ---- On-demand detail queries (used by the PR detail page) ----

    /// The CI check runs of a PR's last commit.
    pub fn get_pr_check_runs(&self, node_id: &str) -> Result<Vec<CheckRun>> {
        let start = Instant::now();
        self.logf("gql:checkRuns", &format!("nodeID={node_id}"));

        let q: NodeData<CheckRunsPr> = match self.graphql(CHECK_RUNS_QUERY, node_variables(node_id))
        {
            Ok(q) => q,
            Err(e) => {
                self.logf("gql:checkRuns", &format!("ERROR ({}): {e}", since(start)));
                return Err(wrap("github graphql check runs", e));
            }
        };

        let runs: Vec<CheckRun> = q
            .node
            .commits
            .nodes
            .into_iter()
            .flat_map(|c| c.commit.check_suites.nodes)
            .flat_map(|s| s.check_runs.nodes)
            .map(|r| CheckRun {
                name: r.name,
                status: r.status,
                conclusion: r.conclusion,
                details_url: r.details_url,
            })
            .collect();
        self.logf(
            "gql:checkRuns",
            &format!("OK {} runs in {}", runs.len(), since(start)),
        );
        Ok(runs)
    }

    /// A single pull request by owner, repo name and number.
    pub fn get_single_pr(&self, owner: &str, repo_name: &str, number: i64) -> Result<PullRequest> {
        let start = Instant::now();
        self.logf("gql:singlePR", &format!("{owner}/{repo_name}#{number}"));

        let variables = json!({ "owner": owner, "name": repo_name, "number": number });
        let q: SinglePrData = match self.graphql(SINGLE_PR_QUERY, Some(variables)) {
            Ok(q) => q,
            Err(e) => {
                self.logf("gql:singlePR", &format!("ERROR ({}): {e}", since(start)));
                return Err(wrap("github graphql single PR", e));
            }
        };

        let result = convert_pr_fields(q.repository.pull_request);
        self.logf(
            "gql:singlePR",
            &format!(
                "OK {owner}/{repo_name}#{number} {:?} in {}",
                result.title,
                since(start)
            ),
        );
        Ok(result)
    }

    /// A single pull request by its GraphQL node ID.
    pub fn get_single_pr_by_node_id(&self, node_id: &str) -> Result<PullRequest> {
        let start = Instant::now();
        self.logf("gql:singlePR", &format!("nodeID={node_id}"));

        let q: NodeData<PrFields> =
            match self.graphql(SINGLE_PR_BY_NODE_ID_QUERY, node_variables(node_id)) {
                Ok(q) => q,
                Err(e) => {
                    self.logf("gql:singlePR", &format!("ERROR ({}): {e}", since(start)));
                    return Err(wrap("github graphql single PR by node ID", e));
                }
            };

        let result = convert_pr_fields(q.node);
        self.logf(
            "gql:singlePR",
            &format!(
                "OK #{} {:?} in {}",
                result.number,
                result.title,
                since(start)
            ),
        );
        Ok(result)
    }

    /// The top-level comments and review threads of a pull request.
    pub fn get_pr_comments(&self, node_id: &str) -> Result<PrComments> {
        let start = Instant::now();
        self.logf("gql:comments", &format!("nodeID={node_id}"));

        let q: NodeData<CommentsPr> = match self.graphql(PR_COMMENTS_QUERY, node_variables(node_id))
        {
            Ok(q) => q,
            Err(e) => {
                self.logf("gql:comments", &format!("ERROR ({}): {e}", since(start)));
                return Err(wrap("github graphql pr comments", e));
            }
        };

        let pr = q.node;
        let issue_comments: Vec<IssueComment> = pr
            .comments
            .nodes
            .into_iter()
            .map(|c| IssueComment {
                id: c.id,
                url: c.url,
                author: c.author.login,
                author_avatar: c.author.avatar_url,
                body: c.body,
                created_at: c.created_at,
            })
            .collect();

        let review_threads: Vec<ReviewThread> = pr
            .review_threads
            .nodes
            .into_iter()
            .map(|t| {
                // The first comment's URL is the thread's permalink.
                let url = t
                    .comments
                    .nodes
                    .first()
                    .map(|c| c.url.clone())
                    .unwrap_or_default();
                ReviewThread {
                    id: t.id,
                    url,
                    is_resolved: t.is_resolved,
                    path: t.path,
                    line: t.line,
                    comments: t
                        .comments
                        .nodes
                        .into_iter()
                        .map(|c| ReviewComment {
                            id: c.id,
                            author: c.author.login,
                            author_avatar: c.author.avatar_url,
                            body: c.body,
                            path: c.path,
                            line: c.original_line,
                            diff_hunk: c.diff_hunk,
                            created_at: c.created_at,
                        })
                        .collect(),
                }
            })
            .collect();

        self.logf(
            "gql:comments",
            &format!(
                "OK {} comments + {} threads in {}",
                issue_comments.len(),
                review_threads.len(),
                since(start)
            ),
        );
        Ok(PrComments {
            issue_comments,
            review_threads,
        })
    }

    /// The commits of a pull request (first 250).
    pub fn get_pr_commits(&self, node_id: &str) -> Result<Vec<PrCommit>> {
        let start = Instant::now();
        self.logf("gql:commits", &format!("nodeID={node_id}"));

        let q: NodeData<CommitsPr> = match self.graphql(PR_COMMITS_QUERY, node_variables(node_id)) {
            Ok(q) => q,
            Err(e) => {
                self.logf("gql:commits", &format!("ERROR ({}): {e}", since(start)));
                return Err(wrap("github graphql pr commits", e));
            }
        };

        let commits: Vec<PrCommit> = q
            .node
            .commits
            .nodes
            .into_iter()
            .map(|n| {
                let c = n.commit;
                let user = c.author.user.unwrap_or_default();
                PrCommit {
                    oid: c.oid,
                    message_headline: c.message_headline,
                    message: c.message,
                    author_name: c.author.name,
                    author_login: user.login,
                    author_avatar: user.avatar_url,
                    committed_date: c.committed_date,
                    additions: c.additions,
                    deletions: c.deletions,
                }
            })
            .collect();
        self.logf(
            "gql:commits",
            &format!("OK {} commits in {}", commits.len(), since(start)),
        );
        Ok(commits)
    }

    /// Every label of a repository, by name.
    pub fn get_repo_labels(&self, owner: &str, repo: &str) -> Result<Vec<Label>> {
        let mut variables = json!({ "owner": owner, "repo": repo, "cursor": null });
        let mut all = Vec::new();
        loop {
            let q: LabelsData = self
                .graphql(REPO_LABELS_QUERY, Some(variables.clone()))
                .wrap_err("get repo labels")?;
            let labels = q.repository.labels;
            all.extend(labels.nodes.into_iter().map(|l| Label {
                id: l.id,
                name: l.name,
                color: l.color,
            }));
            if !labels.page_info.has_next_page {
                break;
            }
            variables["cursor"] = Value::String(labels.page_info.end_cursor);
        }
        Ok(all)
    }
}

#[cfg(test)]
#[path = "queries_tests.rs"]
mod tests;
