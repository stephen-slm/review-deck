//! GitHub data types, serialized with the same JSON keys as Go's `internal/github/models.go`.
//!
//! Deserialization is lenient like Go's `encoding/json`: missing fields take their default
//! and `null` slices become empty vectors.

use serde::{Deserialize, Deserializer, Serialize};

use crate::time::GoTime;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct User {
    pub node_id: String,
    pub login: String,
    pub name: String,
    pub avatar_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub color: String,
}

/// An individual CI/CD check run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckRun {
    pub name: String,
    /// QUEUED, IN_PROGRESS, COMPLETED, etc.
    pub status: String,
    /// SUCCESS, FAILURE, NEUTRAL, CANCELLED, TIMED_OUT, etc.
    pub conclusion: String,
    pub details_url: String,
}

/// A single comment within a review thread.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewComment {
    pub id: String,
    pub author: String,
    pub author_avatar: String,
    pub body: String,
    pub path: String,
    pub line: i64,
    pub diff_hunk: String,
    pub created_at: GoTime,
}

/// A threaded conversation on a pull request diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewThread {
    pub id: String,
    /// URL of the first comment in the thread.
    pub url: String,
    pub is_resolved: bool,
    pub path: String,
    pub line: i64,
    #[serde(deserialize_with = "null_as_default")]
    pub comments: Vec<ReviewComment>,
}

/// A top-level (non-review) comment on a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IssueComment {
    pub id: String,
    pub url: String,
    pub author: String,
    pub author_avatar: String,
    pub body: String,
    pub created_at: GoTime,
}

/// All comment data for a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrComments {
    #[serde(deserialize_with = "null_as_default")]
    pub issue_comments: Vec<IssueComment>,
    #[serde(deserialize_with = "null_as_default")]
    pub review_threads: Vec<ReviewThread>,
}

/// A pending review request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewRequest {
    pub reviewer: String,
    /// "user" or "team".
    pub reviewer_type: String,
}

/// A completed review on a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Review {
    pub id: String,
    pub author: String,
    pub author_avatar: String,
    /// APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED, PENDING.
    pub state: String,
    pub body: String,
    pub submitted_at: GoTime,
    pub commit_oid: String,
}

/// A GitHub pull request with all relevant details.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PullRequest {
    pub node_id: String,
    pub number: i64,
    pub url: String,

    pub repo_owner: String,
    pub repo_name: String,

    pub title: String,
    pub body: String,
    pub head_ref: String,
    pub head_ref_oid: String,
    pub base_ref: String,

    /// OPEN, CLOSED, MERGED.
    pub state: String,
    pub is_draft: bool,
    pub is_in_merge_queue: bool,
    /// MERGEABLE, CONFLICTING, UNKNOWN.
    pub mergeable: String,
    /// APPROVED, CHANGES_REQUESTED, REVIEW_REQUIRED, "".
    pub review_decision: String,

    pub author: String,
    pub author_avatar: String,

    pub additions: i64,
    pub deletions: i64,
    pub changed_files: i64,
    pub commit_count: i64,

    #[serde(deserialize_with = "null_as_default")]
    pub assignees: Vec<User>,
    #[serde(deserialize_with = "null_as_default")]
    pub review_requests: Vec<ReviewRequest>,
    #[serde(deserialize_with = "null_as_default")]
    pub reviews: Vec<Review>,

    #[serde(deserialize_with = "null_as_default")]
    pub labels: Vec<Label>,

    /// SUCCESS, FAILURE, PENDING, "".
    pub checks_status: String,

    pub created_at: GoTime,
    pub updated_at: GoTime,
    pub merged_at: Option<GoTime>,
    pub closed_at: Option<GoTime>,

    pub merged_by: String,
}

/// A single commit in a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrCommit {
    pub oid: String,
    pub message_headline: String,
    pub message: String,
    pub author_name: String,
    pub author_login: String,
    pub author_avatar: String,
    pub committed_date: GoTime,
    pub additions: i64,
    pub deletions: i64,
}

/// A file changed in a pull request, including its unified diff patch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrFile {
    pub filename: String,
    /// added, removed, modified, renamed, copied.
    pub status: String,
    pub additions: i64,
    pub deletions: i64,
    pub changes: i64,
    pub patch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub previous_filename: String,
    /// Immutable commit parsed from GitHub's contents link, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_head: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Team {
    pub slug: String,
    pub name: String,
}

/// Cursor-based pagination metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PageInfo {
    pub has_next_page: bool,
    pub end_cursor: String,
    pub total_count: i64,
}

/// A single page of pull request results.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrPage {
    #[serde(deserialize_with = "null_as_default")]
    pub pull_requests: Vec<PullRequest>,
    pub page_info: PageInfo,
}

/// The authenticated user's details.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewerInfo {
    pub login: String,
    pub name: String,
    pub avatar_url: String,
    #[serde(deserialize_with = "null_as_default")]
    pub teams: Vec<Team>,
}

/// Go marshals nil slices as `null`; accept that as an empty value.
pub(crate) fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use serde_json::Value;

    fn keys(value: &Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    fn json<T: Serialize>(value: T) -> Value {
        serde_json::to_value(value).unwrap()
    }

    #[test]
    fn models_json_matches_go_tags() {
        // (type, serialized default, json tags from models.go)
        let cases: Vec<(&str, Value, Vec<&str>)> = vec![
            (
                "User",
                json(User::default()),
                vec!["nodeId", "login", "name", "avatarUrl"],
            ),
            ("Label", json(Label::default()), vec!["id", "name", "color"]),
            (
                "CheckRun",
                json(CheckRun::default()),
                vec!["name", "status", "conclusion", "detailsUrl"],
            ),
            (
                "ReviewComment",
                json(ReviewComment::default()),
                vec![
                    "id",
                    "author",
                    "authorAvatar",
                    "body",
                    "path",
                    "line",
                    "diffHunk",
                    "createdAt",
                ],
            ),
            (
                "ReviewThread",
                json(ReviewThread::default()),
                vec!["id", "url", "isResolved", "path", "line", "comments"],
            ),
            (
                "IssueComment",
                json(IssueComment::default()),
                vec!["id", "url", "author", "authorAvatar", "body", "createdAt"],
            ),
            (
                "PrComments",
                json(PrComments::default()),
                vec!["issueComments", "reviewThreads"],
            ),
            (
                "ReviewRequest",
                json(ReviewRequest::default()),
                vec!["reviewer", "reviewerType"],
            ),
            (
                "Review",
                json(Review::default()),
                vec![
                    "id",
                    "author",
                    "authorAvatar",
                    "state",
                    "body",
                    "submittedAt",
                    "commitOid",
                ],
            ),
            (
                "PullRequest",
                json(PullRequest::default()),
                vec![
                    "nodeId",
                    "number",
                    "url",
                    "repoOwner",
                    "repoName",
                    "title",
                    "body",
                    "headRef",
                    "headRefOid",
                    "baseRef",
                    "state",
                    "isDraft",
                    "isInMergeQueue",
                    "mergeable",
                    "reviewDecision",
                    "author",
                    "authorAvatar",
                    "additions",
                    "deletions",
                    "changedFiles",
                    "commitCount",
                    "assignees",
                    "reviewRequests",
                    "reviews",
                    "labels",
                    "checksStatus",
                    "createdAt",
                    "updatedAt",
                    "mergedAt",
                    "closedAt",
                    "mergedBy",
                ],
            ),
            (
                "PrCommit",
                json(PrCommit::default()),
                vec![
                    "oid",
                    "messageHeadline",
                    "message",
                    "authorName",
                    "authorLogin",
                    "authorAvatar",
                    "committedDate",
                    "additions",
                    "deletions",
                ],
            ),
            (
                "PrFile",
                json(PrFile {
                    previous_filename: "old.rs".into(),
                    ..Default::default()
                }),
                vec![
                    "filename",
                    "status",
                    "additions",
                    "deletions",
                    "changes",
                    "patch",
                    "previousFilename",
                ],
            ),
            ("Team", json(Team::default()), vec!["slug", "name"]),
            (
                "PageInfo",
                json(PageInfo::default()),
                vec!["hasNextPage", "endCursor", "totalCount"],
            ),
            (
                "PrPage",
                json(PrPage::default()),
                vec!["pullRequests", "pageInfo"],
            ),
            (
                "ViewerInfo",
                json(ViewerInfo::default()),
                vec!["login", "name", "avatarUrl", "teams"],
            ),
        ];

        for (name, value, mut expected) in cases {
            expected.sort_unstable();
            assert_eq!(keys(&value), expected, "{name}");
        }
    }

    #[test]
    fn zero_values_serialize_like_go() {
        let pr = json(PullRequest::default());
        assert_eq!(pr["createdAt"], "0001-01-01T00:00:00Z");
        assert!(pr["mergedAt"].is_null());
        assert_eq!(
            json(PrFile::default()).get("previousFilename"),
            None,
            "omitempty"
        );
    }

    #[test]
    fn deserializes_go_json_with_null_slices() {
        let json = r#"{"nodeId":"PR_1","number":7,"labels":null,"reviews":null,
            "createdAt":"2026-09-16T20:44:27+01:00","mergedAt":null,"unknown":1}"#;
        let pr: PullRequest = serde_json::from_str(json).unwrap();
        assert_eq!(pr.node_id, "PR_1");
        assert!(pr.labels.is_empty());
        assert_eq!(
            *pr.created_at,
            Utc.with_ymd_and_hms(2026, 9, 16, 19, 44, 27).unwrap()
        );
        assert!(
            crate::time::is_go_zero(&pr.updated_at),
            "missing time is Go's zero"
        );
        assert_eq!(pr.merged_at, None);
    }
}
