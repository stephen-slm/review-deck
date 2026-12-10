//! PR list filtering, ordering and grouping from the React pages and `PRTable.tsx`.
//!
//! The pipeline the Reviews page used is:
//! [`merge_review_lists`] → [`exclude_authors`] (`filtered_review_users`) →
//! [`oldest_first`] → [`sort_by_priority`] → [`TableFilters::apply`] → [`group_by_teams`] or
//! [`group_by_repo`]. [`TableFilters::should_fetch_more`] is the page auto-fill rule.

use std::collections::{HashMap, HashSet};

use crate::github::models::{IssueComment, PrComments, PullRequest, Review, ReviewThread};
use crate::storage::{ReviewPriority, TrackedTeam};

/// Base branches that are not "stacked" (`DEFAULT_BRANCHES` in `lib/clipboard.ts`).
pub const DEFAULT_BRANCHES: [&str; 4] = ["main", "master", "develop", "development"];

/// Whether a PR targets a non-default branch, i.e. is stacked on another PR's branch.
pub fn is_stacked(pr: &PullRequest) -> bool {
    !DEFAULT_BRANCHES.contains(&pr.base_ref.as_str())
}

/// The base branch of a stacked PR (`stackedPRs` in `PRTable`).
pub fn stacked_on(pr: &PullRequest) -> Option<&str> {
    is_stacked(pr).then_some(pr.base_ref.as_str())
}

/// Whether the viewer is requested directly as a user, not only through a team
/// (`isDirectReviewRequest`). Case-insensitive; `false` without a viewer.
pub fn is_direct_review_request(pr: &PullRequest, viewer_login: &str) -> bool {
    if viewer_login.is_empty() {
        return false;
    }
    let login = viewer_login.to_lowercase();
    pr.review_requests
        .iter()
        .any(|r| r.reviewer_type == "user" && r.reviewer.to_lowercase() == login)
}

/// Whether the viewer has approved the PR (case-sensitive, as in `PRTable`).
pub fn is_approved_by(pr: &PullRequest, viewer_login: &str) -> bool {
    pr.reviews
        .iter()
        .any(|r| r.author == viewer_login && r.state == "APPROVED")
}

/// The client-side table filters (`PRTable`'s `filteredData`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableFilters {
    /// Keep only direct review requests for the viewer (`directReviewRequestsOnly`).
    pub direct_review_requests_only: bool,
    /// Hide PRs whose author ends in `[bot]` (`filter_bots`).
    pub filter_bots: bool,
    /// Hide stacked PRs (`hide_stacked_prs`, toggleable per table).
    pub hide_stacked: bool,
    /// Hide drafts (`hide_draft_prs`, toggleable per table).
    pub hide_drafts: bool,
    /// Hide PRs the viewer approved (per-table toggle; needs a viewer).
    pub hide_approved: bool,
    /// Node IDs the user dismissed (`hidden_prs`).
    pub hidden: HashSet<String>,
    /// The viewer's login; empty when unknown.
    pub viewer_login: String,
}

impl TableFilters {
    /// Whether `pr` survives every active filter.
    pub fn keeps(&self, pr: &PullRequest) -> bool {
        if self.direct_review_requests_only && !is_direct_review_request(pr, &self.viewer_login) {
            return false;
        }
        if self.filter_bots && pr.author.ends_with("[bot]") {
            return false;
        }
        if self.hide_stacked && is_stacked(pr) {
            return false;
        }
        if self.hide_drafts && pr.is_draft {
            return false;
        }
        if self.hidden.contains(&pr.node_id) {
            return false;
        }
        if self.hide_approved
            && !self.viewer_login.is_empty()
            && is_approved_by(pr, &self.viewer_login)
        {
            return false;
        }
        true
    }

    pub fn apply(&self, prs: &[PullRequest]) -> Vec<PullRequest> {
        prs.iter().filter(|pr| self.keeps(pr)).cloned().collect()
    }

    /// Whether any filter can drop rows (`anyFilterActive`).
    pub fn any_active(&self) -> bool {
        self.direct_review_requests_only
            || self.filter_bots
            || self.hide_stacked
            || self.hide_drafts
            || self.hide_approved
            || !self.hidden.is_empty()
    }

    /// The auto-fill rule: when filters leave fewer visible rows than a page and the server
    /// has more, fetch the next page and append it
    /// ([`super::pagination::PaginationState::append_page`]).
    pub fn should_fetch_more(
        &self,
        visible: usize,
        loaded: usize,
        page_size: usize,
        has_next_page: bool,
        is_loading: bool,
    ) -> bool {
        self.any_active() && !is_loading && has_next_page && visible < page_size && loaded > 0
    }
}

/// The Reviews page list (`mergedItems`): review requests, then reviewed-by-me PRs not
/// already present and not authored by the viewer. With `just_me` only the requests.
pub fn merge_review_lists(
    review_requests: &[PullRequest],
    reviewed_by_me: &[PullRequest],
    viewer_login: &str,
    just_me: bool,
) -> Vec<PullRequest> {
    let mut merged = review_requests.to_vec();
    if just_me {
        return merged;
    }
    let seen: HashSet<&str> = review_requests.iter().map(|p| p.node_id.as_str()).collect();
    merged.extend(
        reviewed_by_me
            .iter()
            .filter(|pr| !seen.contains(pr.node_id.as_str()) && pr.author != viewer_login)
            .cloned(),
    );
    merged
}

/// Drop PRs authored by any of `users`, case-insensitively (`filtered_review_users` on
/// the Reviews page).
pub fn exclude_authors(prs: &[PullRequest], users: &[String]) -> Vec<PullRequest> {
    if users.is_empty() {
        return prs.to_vec();
    }
    let blocked = lowercase_set(users);
    prs.iter()
        .filter(|pr| !blocked.contains(&pr.author.to_lowercase()))
        .cloned()
        .collect()
}

/// Reviews not written by any of `users`, case-insensitively (PR detail page).
pub fn filter_reviews(reviews: &[Review], users: &[String]) -> Vec<Review> {
    let blocked = lowercase_set(users);
    reviews
        .iter()
        .filter(|r| !blocked.contains(&r.author.to_lowercase()))
        .cloned()
        .collect()
}

/// Comments with those by `users` removed (`CommentsTab`): issue comments by author, and
/// threads whose first comment is by a filtered user.
pub fn filter_comments(comments: &PrComments, users: &[String]) -> PrComments {
    let blocked = lowercase_set(users);
    if blocked.is_empty() {
        return comments.clone();
    }
    let issue_comments: Vec<IssueComment> = comments
        .issue_comments
        .iter()
        .filter(|c| !blocked.contains(&c.author.to_lowercase()))
        .cloned()
        .collect();
    let review_threads: Vec<ReviewThread> = comments
        .review_threads
        .iter()
        .filter(|t| {
            t.comments
                .first()
                .is_none_or(|c| !blocked.contains(&c.author.to_lowercase()))
        })
        .cloned()
        .collect();
    PrComments {
        issue_comments,
        review_threads,
    }
}

fn lowercase_set(users: &[String]) -> HashSet<String> {
    users.iter().map(|u| u.to_lowercase()).collect()
}

/// Every priority user and team name across orgs (`getPriorityNames`).
pub fn priority_names<'a>(
    priorities: impl IntoIterator<Item = &'a ReviewPriority>,
) -> HashSet<String> {
    priorities.into_iter().map(|p| p.name.clone()).collect()
}

/// Whether the author or any requested reviewer is a priority (case-sensitive).
pub fn is_priority(pr: &PullRequest, names: &HashSet<String>) -> bool {
    names.contains(&pr.author)
        || pr
            .review_requests
            .iter()
            .any(|r| names.contains(&r.reviewer))
}

/// The oldest-created PRs first: the Reviews page's order before any column sort.
pub fn oldest_first(prs: &[PullRequest]) -> Vec<PullRequest> {
    let mut sorted = prs.to_vec();
    sorted.sort_by_key(|pr| pr.created_at.0);
    sorted
}

/// The newest-created PRs first: the other pages' order before any column sort.
pub fn newest_first(prs: &[PullRequest]) -> Vec<PullRequest> {
    let mut sorted = prs.to_vec();
    sorted.sort_by_key(|pr| std::cmp::Reverse(pr.created_at.0));
    sorted
}

/// Stable sort putting priority PRs first (`sortedItems`).
pub fn sort_by_priority(prs: &[PullRequest], names: &HashSet<String>) -> Vec<PullRequest> {
    let mut sorted = prs.to_vec();
    if !names.is_empty() {
        sorted.sort_by_key(|pr| !is_priority(pr, names));
    }
    sorted
}

/// A viewer team (`viewerTeams`: `{ slug, name }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerTeam {
    pub slug: String,
    pub name: String,
}

/// The viewer's teams across `orgs`, in org order (`viewerTeams` on the pages).
pub fn viewer_teams(
    orgs: &[String],
    teams_by_org: &HashMap<String, Vec<TrackedTeam>>,
) -> Vec<ViewerTeam> {
    orgs.iter()
        .flat_map(|org| teams_by_org.get(org).into_iter().flatten())
        .map(|t| ViewerTeam {
            slug: t.team_slug.clone(),
            name: t.team_name.clone(),
        })
        .collect()
}

/// A labelled run of rows (a separator header followed by its PRs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrGroup {
    pub label: String,
    pub prs: Vec<PullRequest>,
}

/// Group rows by the viewer's teams (`PRTable`'s team grouping).
///
/// A PR goes into the bucket of every viewer team requested on it (sorted slugs joined
/// with `,`, labelled with names joined by `, `). A PR with no team request but a review
/// by the viewer goes under the first team. Order: priority teams, the remaining
/// single-team buckets in `teams` order, multi-team buckets, then "Other". Returns a
/// single unlabelled group when there are no teams or nothing matched.
pub fn group_by_teams(
    prs: &[PullRequest],
    teams: &[ViewerTeam],
    viewer_login: &str,
    priority_names: &HashSet<String>,
) -> Vec<PrGroup> {
    let ungrouped_all = || {
        vec![PrGroup {
            label: String::new(),
            prs: prs.to_vec(),
        }]
    };
    if teams.is_empty() {
        return ungrouped_all();
    }
    let slugs: HashSet<&str> = teams.iter().map(|t| t.slug.as_str()).collect();
    let slug_to_name: HashMap<&str, &str> = teams
        .iter()
        .map(|t| (t.slug.as_str(), t.name.as_str()))
        .collect();

    // Buckets in insertion order.
    let mut keys: Vec<String> = Vec::new();
    let mut buckets: HashMap<String, (String, Vec<PullRequest>)> = HashMap::new();
    let mut ungrouped = Vec::new();

    for pr in prs {
        let mut matches: Vec<&str> = pr
            .review_requests
            .iter()
            .filter(|r| r.reviewer_type == "team" && slugs.contains(r.reviewer.as_str()))
            .map(|r| r.reviewer.as_str())
            .collect();
        let (key, label) = if !matches.is_empty() {
            matches.sort_unstable();
            let label = matches
                .iter()
                .map(|s| slug_to_name.get(s).copied().unwrap_or(s))
                .collect::<Vec<_>>()
                .join(", ");
            (matches.join(","), label)
        } else if !viewer_login.is_empty() && pr.reviews.iter().any(|r| r.author == viewer_login) {
            (teams[0].slug.clone(), teams[0].name.clone())
        } else {
            ungrouped.push(pr.clone());
            continue;
        };
        buckets
            .entry(key.clone())
            .or_insert_with(|| {
                keys.push(key);
                (label, Vec::new())
            })
            .1
            .push(pr.clone());
    }

    if buckets.is_empty() {
        return ungrouped_all();
    }

    let mut groups = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    let take = |slug: &str, label: &str, groups: &mut Vec<PrGroup>, used: &mut HashSet<String>| {
        if used.contains(slug) {
            return;
        }
        if let Some((_, bucket)) = buckets.get(slug).filter(|(_, b)| !b.is_empty()) {
            groups.push(PrGroup {
                label: label.to_string(),
                prs: bucket.clone(),
            });
            used.insert(slug.to_string());
        }
    };
    if !priority_names.is_empty() {
        for team in teams {
            if priority_names.contains(&team.slug) || priority_names.contains(&team.name) {
                take(&team.slug, &team.name, &mut groups, &mut used);
            }
        }
    }
    for team in teams {
        take(&team.slug, &team.name, &mut groups, &mut used);
    }
    for key in &keys {
        if used.contains(key) {
            continue;
        }
        let (label, bucket) = &buckets[key];
        if !bucket.is_empty() {
            groups.push(PrGroup {
                label: if label.is_empty() {
                    key.clone()
                } else {
                    label.clone()
                },
                prs: bucket.clone(),
            });
        }
    }
    if !ungrouped.is_empty() {
        groups.push(PrGroup {
            label: "Other".to_string(),
            prs: ungrouped,
        });
    }
    groups
}

/// Group rows by `owner/name` (`groupByRepo`): repos in alphabetical order (like
/// `localeCompare`: case-insensitive first), PRs in their incoming order within each repo,
/// so the page's default order and any column sort carry through.
pub fn group_by_repo(prs: &[PullRequest]) -> Vec<PrGroup> {
    let mut keys: Vec<String> = Vec::new();
    let mut buckets: HashMap<String, Vec<PullRequest>> = HashMap::new();
    for pr in prs {
        let key = format!("{}/{}", pr.repo_owner, pr.repo_name);
        buckets
            .entry(key.clone())
            .or_insert_with(|| {
                keys.push(key);
                Vec::new()
            })
            .push(pr.clone());
    }
    keys.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    keys.into_iter()
        .map(|key| {
            let prs = buckets.remove(&key).unwrap_or_default();
            PrGroup { label: key, prs }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::models::{ReviewComment, ReviewRequest};
    use crate::time::GoTime;
    use chrono::{TimeZone, Utc};

    fn pr(id: &str) -> PullRequest {
        PullRequest {
            node_id: id.into(),
            author: "alice".into(),
            base_ref: "main".into(),
            repo_owner: "acme".into(),
            repo_name: "api".into(),
            ..Default::default()
        }
    }

    fn user_request(login: &str) -> ReviewRequest {
        ReviewRequest {
            reviewer: login.into(),
            reviewer_type: "user".into(),
        }
    }

    fn team_request(slug: &str) -> ReviewRequest {
        ReviewRequest {
            reviewer: slug.into(),
            reviewer_type: "team".into(),
        }
    }

    fn review(author: &str, state: &str) -> Review {
        Review {
            author: author.into(),
            state: state.into(),
            ..Default::default()
        }
    }

    fn ids(prs: &[PullRequest]) -> Vec<&str> {
        prs.iter().map(|p| p.node_id.as_str()).collect()
    }

    #[test]
    fn table_filters_match_prtable() {
        let mut bot = pr("bot");
        bot.author = "dependabot[bot]".into();
        let mut stacked = pr("stacked");
        stacked.base_ref = "feat/base".into();
        let mut draft = pr("draft");
        draft.is_draft = true;
        let hidden = pr("hidden");
        let mut approved = pr("approved");
        approved.reviews = vec![review("me", "APPROVED")];
        let mut commented = pr("commented");
        commented.reviews = vec![review("me", "COMMENTED")];
        let mut direct = pr("direct");
        direct.review_requests = vec![user_request("Me")];
        let all = vec![bot, stacked, draft, hidden, approved, commented, direct];

        let none = TableFilters::default();
        assert!(!none.any_active());
        assert_eq!(none.apply(&all).len(), all.len());

        let filters = TableFilters {
            filter_bots: true,
            hide_stacked: true,
            hide_drafts: true,
            hide_approved: true,
            hidden: HashSet::from(["hidden".to_string()]),
            viewer_login: "me".into(),
            ..Default::default()
        };
        assert!(filters.any_active());
        assert_eq!(ids(&filters.apply(&all)), ["commented", "direct"]);

        let direct_only = TableFilters {
            direct_review_requests_only: true,
            viewer_login: "me".into(),
            ..Default::default()
        };
        assert_eq!(ids(&direct_only.apply(&all)), ["direct"]);
        let no_viewer = TableFilters {
            direct_review_requests_only: true,
            ..Default::default()
        };
        assert!(no_viewer.apply(&all).is_empty());

        let approved_without_viewer = TableFilters {
            hide_approved: true,
            ..Default::default()
        };
        assert_eq!(approved_without_viewer.apply(&all).len(), all.len());
    }

    #[test]
    fn stacked_detection_uses_default_branches() {
        for (base, stacked) in [
            ("main", false),
            ("master", false),
            ("develop", false),
            ("development", false),
            ("release/1.0", true),
            ("", true),
        ] {
            let mut p = pr("x");
            p.base_ref = base.into();
            assert_eq!(is_stacked(&p), stacked, "{base:?}");
        }
    }

    #[test]
    fn auto_fill_when_filters_drop_rows() {
        let active = TableFilters {
            hide_drafts: true,
            ..Default::default()
        };
        assert!(active.should_fetch_more(3, 10, 10, true, false));
        assert!(
            !active.should_fetch_more(10, 12, 10, true, false),
            "page is full"
        );
        assert!(
            !active.should_fetch_more(3, 10, 10, false, false),
            "no more pages"
        );
        assert!(
            !active.should_fetch_more(3, 10, 10, true, true),
            "already loading"
        );
        assert!(
            !active.should_fetch_more(0, 0, 10, true, false),
            "nothing loaded"
        );
        assert!(!TableFilters::default().should_fetch_more(3, 3, 10, true, false));
    }

    #[test]
    fn merge_review_lists_dedupes_and_skips_own_prs() {
        let requests = vec![pr("a"), pr("b")];
        let mut mine = pr("mine");
        mine.author = "me".into();
        let reviewed = vec![pr("b"), pr("c"), mine];
        assert_eq!(
            ids(&merge_review_lists(&requests, &reviewed, "me", false)),
            ["a", "b", "c"]
        );
        assert_eq!(
            ids(&merge_review_lists(&requests, &reviewed, "me", true)),
            ["a", "b"]
        );
    }

    #[test]
    fn filtered_users_are_case_insensitive() {
        let mut bot = pr("bot");
        bot.author = "Copilot-Pull-Request-Reviewer[bot]".into();
        let prs = vec![pr("a"), bot];
        let users = vec!["copilot-pull-request-reviewer[bot]".to_string()];
        assert_eq!(ids(&exclude_authors(&prs, &users)), ["a"]);
        assert_eq!(exclude_authors(&prs, &[]).len(), 2);

        let reviews = vec![
            review("GitHub-Actions[bot]", "COMMENTED"),
            review("bob", "APPROVED"),
        ];
        let kept = filter_reviews(&reviews, &["github-actions[bot]".to_string()]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].author, "bob");

        let comment = |author: &str| IssueComment {
            author: author.into(),
            ..Default::default()
        };
        let thread = |first: &str| ReviewThread {
            comments: vec![
                ReviewComment {
                    author: first.into(),
                    ..Default::default()
                },
                ReviewComment {
                    author: "bob".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let comments = PrComments {
            issue_comments: vec![comment("bot"), comment("bob")],
            review_threads: vec![thread("BOT"), thread("bob"), ReviewThread::default()],
        };
        let filtered = filter_comments(&comments, &["bot".to_string()]);
        assert_eq!(filtered.issue_comments.len(), 1);
        assert_eq!(filtered.review_threads.len(), 2, "empty threads are kept");
    }

    #[test]
    fn oldest_first_orders_by_creation_not_update() {
        let at = |id: &str, created: &str, updated: &str| {
            let mut p = pr(id);
            p.created_at = created
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap()
                .into();
            p.updated_at = updated
                .parse::<chrono::DateTime<chrono::Utc>>()
                .unwrap()
                .into();
            p
        };
        let prs = vec![
            at("new", "2026-03-01T00:00:00Z", "2026-03-02T00:00:00Z"),
            at("old", "2026-01-01T00:00:00Z", "2026-04-01T00:00:00Z"),
            at("mid", "2026-02-01T00:00:00Z", "2026-02-01T00:00:00Z"),
        ];
        assert_eq!(ids(&oldest_first(&prs)), ["old", "mid", "new"]);
    }

    #[test]
    fn priority_sort_is_stable() {
        let mut by_lead = pr("lead-author");
        by_lead.author = "lead".into();
        let mut team_req = pr("team");
        team_req.review_requests = vec![team_request("core")];
        let prs = vec![pr("x"), by_lead, pr("y"), team_req, pr("z")];
        let names = HashSet::from(["lead".to_string(), "core".to_string()]);
        assert_eq!(
            ids(&sort_by_priority(&prs, &names)),
            ["lead-author", "team", "x", "y", "z"]
        );
        assert_eq!(ids(&sort_by_priority(&prs, &HashSet::new())), ids(&prs));

        let priorities = [ReviewPriority {
            name: "lead".into(),
            kind: "user".into(),
            ..Default::default()
        }];
        assert_eq!(
            priority_names(&priorities),
            HashSet::from(["lead".to_string()])
        );
    }

    #[test]
    fn team_grouping_orders_priority_single_multi_other() {
        let teams = vec![
            ViewerTeam {
                slug: "web".into(),
                name: "Web".into(),
            },
            ViewerTeam {
                slug: "core".into(),
                name: "Core".into(),
            },
        ];
        let mut web = pr("web");
        web.review_requests = vec![team_request("web")];
        let mut core = pr("core");
        core.review_requests = vec![team_request("core"), user_request("me")];
        let mut both = pr("both");
        both.review_requests = vec![team_request("web"), team_request("core")];
        let mut fulfilled = pr("fulfilled");
        fulfilled.reviews = vec![review("me", "APPROVED")];
        let mut foreign = pr("foreign");
        foreign.review_requests = vec![team_request("other-team")];
        let prs = vec![foreign, both, core, web, fulfilled];

        let groups = group_by_teams(&prs, &teams, "me", &HashSet::from(["Core".to_string()]));
        let summary: Vec<(&str, Vec<&str>)> = groups
            .iter()
            .map(|g| (g.label.as_str(), ids(&g.prs)))
            .collect();
        assert_eq!(
            summary,
            [
                ("Core", vec!["core"]),
                ("Web", vec!["web", "fulfilled"]),
                ("Core, Web", vec!["both"]),
                ("Other", vec!["foreign"]),
            ]
        );

        let unprioritised = group_by_teams(&prs, &teams, "me", &HashSet::new());
        assert_eq!(unprioritised[0].label, "Web");

        let flat = group_by_teams(&prs, &[], "me", &HashSet::new());
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].prs.len(), prs.len());
    }

    #[test]
    fn repo_grouping_sorts_repos_and_keeps_row_order() {
        let at = |day| GoTime(Utc.with_ymd_and_hms(2026, 11, day, 0, 0, 0).unwrap());
        let mk = |id: &str, owner: &str, repo: &str, day| PullRequest {
            created_at: at(day),
            repo_owner: owner.into(),
            repo_name: repo.into(),
            ..pr(id)
        };
        let prs = vec![
            mk("z1", "acme", "zeta", 1),
            mk("a1", "acme", "Alpha", 1),
            mk("a2", "acme", "Alpha", 5),
            mk("b1", "acme", "beta", 3),
        ];
        let groups = group_by_repo(&prs);
        let summary: Vec<(&str, Vec<&str>)> = groups
            .iter()
            .map(|g| (g.label.as_str(), ids(&g.prs)))
            .collect();
        assert_eq!(
            summary,
            [
                ("acme/Alpha", vec!["a1", "a2"]),
                ("acme/beta", vec!["b1"]),
                ("acme/zeta", vec!["z1"]),
            ]
        );
    }

    #[test]
    fn viewer_teams_follow_org_order() {
        let team = |org: &str, slug: &str| TrackedTeam {
            org_name: org.into(),
            team_slug: slug.into(),
            team_name: slug.to_uppercase(),
            enabled: true,
        };
        let by_org = HashMap::from([
            ("b".to_string(), vec![team("b", "two")]),
            ("a".to_string(), vec![team("a", "one")]),
        ]);
        let teams = viewer_teams(&["a".into(), "b".into(), "missing".into()], &by_org);
        let slugs: Vec<&str> = teams.iter().map(|t| t.slug.as_str()).collect();
        assert_eq!(slugs, ["one", "two"]);
    }
}
