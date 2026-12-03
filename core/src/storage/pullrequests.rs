use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Row, params};

use super::Db;
use crate::Result;
use crate::error::DbContext;
use crate::github::models::PullRequest;
use crate::time::GoTime;

const COLUMNS: &str = "node_id, number, repo_owner, repo_name, title, state, author_login, author_avatar, \
    is_draft, is_in_merge_queue, additions, deletions, changed_files, commits_count, \
    mergeable, review_decision, head_ref, head_ref_oid, base_ref, url, body, checks_status, merged_by, \
    created_at, updated_at, merged_at, closed_at";

/// A pull request row. Relations (reviews, labels, ...) are not loaded, as in Go.
fn from_row(r: &Row<'_>) -> rusqlite::Result<PullRequest> {
    let text = |i: usize| -> rusqlite::Result<String> {
        Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default())
    };
    Ok(PullRequest {
        node_id: r.get(0)?,
        number: r.get(1)?,
        repo_owner: r.get(2)?,
        repo_name: r.get(3)?,
        title: r.get(4)?,
        state: r.get(5)?,
        author: r.get(6)?,
        author_avatar: text(7)?,
        is_draft: r.get(8)?,
        is_in_merge_queue: r.get(9)?,
        additions: r.get(10)?,
        deletions: r.get(11)?,
        changed_files: r.get(12)?,
        commit_count: r.get(13)?,
        mergeable: text(14)?,
        review_decision: text(15)?,
        head_ref: text(16)?,
        head_ref_oid: r.get(17)?,
        base_ref: text(18)?,
        url: r.get(19)?,
        body: text(20)?,
        checks_status: text(21)?,
        merged_by: text(22)?,
        created_at: r.get(23)?,
        updated_at: r.get(24)?,
        merged_at: r.get(25)?,
        closed_at: r.get(26)?,
        ..Default::default()
    })
}

impl Db {
    /// Store or update a pull request, replacing its reviews and review requests.
    pub fn upsert_pull_request(&self, pr: &PullRequest) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction().context("begin tx")?;

        tx.execute(
            "INSERT INTO pull_requests (
                node_id, number, repo_owner, repo_name, title, state, author_login, author_avatar,
                is_draft, is_in_merge_queue, additions, deletions, changed_files, commits_count,
                mergeable, review_decision, head_ref, head_ref_oid, base_ref, url, body, checks_status, merged_by,
                created_at, updated_at, merged_at, closed_at, last_synced_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(node_id) DO UPDATE SET
                title=excluded.title, state=excluded.state, is_draft=excluded.is_draft,
                is_in_merge_queue=excluded.is_in_merge_queue,
                additions=excluded.additions, deletions=excluded.deletions, changed_files=excluded.changed_files,
                commits_count=excluded.commits_count, mergeable=excluded.mergeable,
                review_decision=excluded.review_decision, head_ref_oid=excluded.head_ref_oid,
                checks_status=excluded.checks_status,
                merged_by=excluded.merged_by, updated_at=excluded.updated_at,
                merged_at=excluded.merged_at, closed_at=excluded.closed_at,
                last_synced_at=excluded.last_synced_at",
            params![
                pr.node_id, pr.number, pr.repo_owner, pr.repo_name, pr.title, pr.state,
                pr.author, pr.author_avatar, pr.is_draft, pr.is_in_merge_queue,
                pr.additions, pr.deletions, pr.changed_files, pr.commit_count,
                pr.mergeable, pr.review_decision, pr.head_ref, pr.head_ref_oid, pr.base_ref, pr.url, pr.body,
                pr.checks_status, pr.merged_by,
                pr.created_at, pr.updated_at, pr.merged_at, pr.closed_at, GoTime::now(),
            ],
        )
        .context("upsert pull request")?;

        tx.execute("DELETE FROM reviews WHERE pr_node_id = ?", [&pr.node_id])
            .context("delete old reviews")?;
        for r in &pr.reviews {
            tx.execute(
                "INSERT INTO reviews (id, pr_node_id, author_login, author_avatar, state, body, submitted_at, commit_oid) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![r.id, pr.node_id, r.author, r.author_avatar, r.state, r.body, r.submitted_at, r.commit_oid],
            )
            .context("insert review")?;
        }

        tx.execute(
            "DELETE FROM review_requests WHERE pr_node_id = ?",
            [&pr.node_id],
        )
        .context("delete old review requests")?;
        for rr in &pr.review_requests {
            tx.execute(
                "INSERT INTO review_requests (pr_node_id, reviewer, reviewer_type) VALUES (?, ?, ?)",
                params![pr.node_id, rr.reviewer, rr.reviewer_type],
            )
            .context("insert review request")?;
        }

        tx.commit().context("commit pull request")
    }

    /// Store several pull requests, stopping at the first failure.
    pub fn upsert_pull_requests(&self, prs: &[PullRequest]) -> Result<()> {
        prs.iter().try_for_each(|pr| self.upsert_pull_request(pr))
    }

    /// Cached pull requests, optionally filtered by author and state (empty = any),
    /// most recently updated first.
    pub fn get_pull_requests(&self, author_login: &str, state: &str) -> Result<Vec<PullRequest>> {
        let mut sql = format!("SELECT {COLUMNS} FROM pull_requests WHERE 1=1");
        let mut args: Vec<&str> = Vec::new();
        if !author_login.is_empty() {
            sql.push_str(" AND author_login = ?");
            args.push(author_login);
        }
        if !state.is_empty() {
            sql.push_str(" AND state = ?");
            args.push(state);
        }
        sql.push_str(" ORDER BY updated_at DESC");

        self.with_conn(|c| {
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(args), from_row)?;
            rows.collect()
        })
        .context("query pull requests")
    }

    /// Delete pull requests not synced since `older_than`, returning how many were removed.
    pub fn prune_stale_pull_requests(&self, older_than: DateTime<Utc>) -> Result<usize> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM pull_requests WHERE last_synced_at < ?",
                [GoTime(older_than)],
            )
        })
        .context("prune stale pull requests")
    }

    /// One cached pull request (without relations). Go's `GetPullRequestJSON` returns the
    /// marshalled form of this; serialize it with `serde_json` for the same bytes.
    pub fn get_pull_request(&self, node_id: &str) -> Result<Option<PullRequest>> {
        self.with_conn(|c| {
            c.query_row(
                &format!("SELECT {COLUMNS} FROM pull_requests WHERE node_id = ?"),
                [node_id],
                from_row,
            )
            .optional()
        })
        .with_context(|| format!("get pull request {node_id}"))
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone, Utc};

    use crate::github::models::{PullRequest, Review, ReviewRequest};
    use crate::storage::test_db;

    fn pr(node_id: &str, author: &str, updated_hour: u32) -> PullRequest {
        PullRequest {
            node_id: node_id.into(),
            number: 42,
            repo_owner: "acme".into(),
            repo_name: "app".into(),
            title: "Add thing".into(),
            state: "OPEN".into(),
            author: author.into(),
            url: format!("https://github.com/acme/app/pull/{node_id}"),
            head_ref_oid: "abc123".into(),
            created_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap().into(),
            updated_at: (Utc
                .with_ymd_and_hms(2026, 1, 2, updated_hour, 0, 0)
                .unwrap()
                + Duration::microseconds(250))
            .into(),
            ..Default::default()
        }
    }

    #[test]
    fn pull_requests_upsert_get_prune() {
        let db = test_db();
        let mut first = pr("PR_1", "alice", 1);
        first.reviews = vec![
            Review {
                id: "R_1".into(),
                author: "bob".into(),
                state: "APPROVED".into(),
                submitted_at: Utc.with_ymd_and_hms(2026, 1, 2, 0, 0, 0).unwrap().into(),
                commit_oid: "abc123".into(),
                ..Default::default()
            },
            Review {
                id: "R_2".into(),
                author: "carol".into(),
                state: "COMMENTED".into(),
                submitted_at: Utc.with_ymd_and_hms(2026, 1, 3, 0, 0, 0).unwrap().into(),
                ..Default::default()
            },
        ];
        first.review_requests = vec![ReviewRequest {
            reviewer: "dave".into(),
            reviewer_type: "user".into(),
        }];
        db.upsert_pull_requests(&[first.clone(), pr("PR_2", "bob", 5)])
            .unwrap();

        let got = db.get_pull_request("PR_1").unwrap().unwrap();
        assert_eq!(got.updated_at, first.updated_at);
        assert_eq!(got.head_ref_oid, "abc123");
        assert!(got.reviews.is_empty(), "relations are not loaded, as in Go");
        assert_eq!(db.get_pull_request("missing").unwrap(), None);

        let reviews = db.get_reviews_for_pr("PR_1").unwrap();
        assert_eq!(
            reviews.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["R_2", "R_1"]
        );
        assert_eq!(reviews[1].commit_oid, "abc123");

        let all: Vec<_> = db
            .get_pull_requests("", "")
            .unwrap()
            .into_iter()
            .map(|p| p.node_id)
            .collect();
        assert_eq!(all, ["PR_2", "PR_1"]);
        assert_eq!(db.get_pull_requests("alice", "OPEN").unwrap().len(), 1);
        assert_eq!(db.get_pull_requests("alice", "MERGED").unwrap().len(), 0);

        // Upsert updates mutable fields and replaces reviews.
        let mut merged = first.clone();
        merged.state = "MERGED".into();
        merged.merged_at = Some(Utc.with_ymd_and_hms(2026, 1, 4, 0, 0, 0).unwrap().into());
        merged.reviews.truncate(1);
        db.upsert_pull_request(&merged).unwrap();
        let got = db.get_pull_request("PR_1").unwrap().unwrap();
        assert_eq!(got.state, "MERGED");
        assert_eq!(got.merged_at, merged.merged_at);
        assert_eq!(db.get_reviews_for_pr("PR_1").unwrap().len(), 1);

        assert_eq!(
            db.prune_stale_pull_requests(Utc::now() - Duration::hours(1))
                .unwrap(),
            0
        );
        assert_eq!(
            db.prune_stale_pull_requests(Utc::now() + Duration::seconds(1))
                .unwrap(),
            2
        );
        assert!(
            db.get_reviews_for_pr("PR_1").unwrap().is_empty(),
            "reviews cascade"
        );
    }
}
