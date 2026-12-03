//! Pull request mutations: a port of Go's `mutations.go`.
//!
//! Documents and input objects match what shurcooL/githubv4 sends for the Go input
//! structs; `parity_tests` checks them against requests recorded from the Go client.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Client;
use crate::Result;
use crate::error::ResultExt;

const MERGE_PR: &str = "mutation($input:MergePullRequestInput!){mergePullRequest(input: $input){pullRequest{state,merged}}}";
const ENQUEUE_PR: &str = "mutation($input:EnqueuePullRequestInput!){enqueuePullRequest(input: $input){mergeQueueEntry{id}}}";
const RESOLVE_THREAD: &str = "mutation($input:ResolveReviewThreadInput!){resolveReviewThread(input: $input){thread{id,isResolved}}}";
const UNRESOLVE_THREAD: &str = "mutation($input:UnresolveReviewThreadInput!){unresolveReviewThread(input: $input){thread{id,isResolved}}}";
const ADD_REVIEW: &str = "mutation($input:AddPullRequestReviewInput!){addPullRequestReview(input: $input){pullRequestReview{id}}}";
const ADD_LABELS: &str = "mutation($input:AddLabelsToLabelableInput!){addLabelsToLabelable(input: $input){labelable{__typename}}}";
const REMOVE_LABELS: &str = "mutation($input:RemoveLabelsFromLabelableInput!){removeLabelsFromLabelable(input: $input){labelable{__typename}}}";
const REQUEST_REVIEWS: &str =
    "mutation($input:RequestReviewsInput!){requestReviews(input: $input){pullRequest{id}}}";
const ADD_REVIEW_THREAD: &str = "mutation($input:AddPullRequestReviewThreadInput!){addPullRequestReviewThread(input: $input){thread{id}}}";
const ADD_COMMENT: &str =
    "mutation($input:AddCommentInput!){addComment(input: $input){commentEdge{node{id}}}}";
const UPDATE_COMMENT: &str = "mutation($input:UpdateIssueCommentInput!){updateIssueComment(input: $input){issueComment{id}}}";
const REPLY_TO_THREAD: &str = "mutation($input:AddPullRequestReviewThreadReplyInput!){addPullRequestReviewThreadReply(input: $input){comment{id}}}";
const CLOSE_PR: &str =
    "mutation($input:ClosePullRequestInput!){closePullRequest(input: $input){pullRequest{id}}}";
const MARK_READY: &str = "mutation($input:MarkPullRequestReadyForReviewInput!){markPullRequestReadyForReview(input: $input){pullRequest{id}}}";

#[cfg(test)]
pub(super) const DOCUMENTS: [&str; 13] = [
    MERGE_PR,
    ENQUEUE_PR,
    RESOLVE_THREAD,
    UNRESOLVE_THREAD,
    ADD_REVIEW,
    ADD_LABELS,
    REMOVE_LABELS,
    REQUEST_REVIEWS,
    ADD_REVIEW_THREAD,
    ADD_COMMENT,
    UPDATE_COMMENT,
    REPLY_TO_THREAD,
    MARK_READY,
];

/// GitHub's `PullRequestMergeMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

/// A single inline comment to include in a batch review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftThread {
    pub path: String,
    /// The last line of the commented range.
    pub line: i64,
    pub body: String,
    /// `LEFT` (the base) or `RIGHT` (the head); empty means `RIGHT`, as Go always sent.
    pub side: String,
    /// The first line of a multi-line range on the same side; 0 for a single line.
    pub start_line: i64,
}

impl DraftThread {
    /// The `DraftPullRequestReviewThread` input: Go's shape for a single right-side line,
    /// plus `startLine`/`startSide` for a range.
    fn input(&self) -> Value {
        let side = if self.side == "LEFT" { "LEFT" } else { "RIGHT" };
        let mut input =
            json!({ "body": self.body, "path": self.path, "line": self.line, "side": side });
        if self.start_line > 0 && self.start_line < self.line {
            input["startLine"] = json!(self.start_line);
            input["startSide"] = json!(side);
        }
        input
    }
}

/// Responses whose fields are never read: decoding only checks the shape.
type Ignored = Value;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Id {
    id: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ThreadPayload {
    thread: Id,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AddThreadData {
    add_pull_request_review_thread: ThreadPayload,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CommentEdge {
    node: Id,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AddCommentPayload {
    comment_edge: CommentEdge,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AddCommentData {
    add_comment: AddCommentPayload,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ReplyPayload {
    comment: Id,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ReplyData {
    add_pull_request_review_thread_reply: ReplyPayload,
}

/// `AddPullRequestReviewInput` with an optional body, as githubv4 omits nil pointers.
fn review_input(pr_node_id: &str, body: Option<&str>, event: &str) -> Value {
    let mut input = json!({ "pullRequestId": pr_node_id, "event": event });
    if let Some(body) = body {
        input["body"] = Value::String(body.to_string());
    }
    input
}

impl Client {
    /// Merge a pull request by node ID.
    pub fn merge_pr(&self, pr_node_id: &str, method: MergeMethod) -> Result<()> {
        let input = json!({ "pullRequestId": pr_node_id, "mergeMethod": method });
        self.mutate::<Ignored>(MERGE_PR, input)
            .wrap_err("merge pull request")
            .map(drop)
    }

    /// Add a pull request to its repository's merge queue.
    pub fn enqueue_pr(&self, pr_node_id: &str) -> Result<()> {
        self.mutate::<Ignored>(ENQUEUE_PR, json!({ "pullRequestId": pr_node_id }))
            .wrap_err("enqueue pull request")
            .map(drop)
    }

    pub fn resolve_thread(&self, thread_id: &str) -> Result<()> {
        self.mutate::<Ignored>(RESOLVE_THREAD, json!({ "threadId": thread_id }))
            .wrap_err("resolve review thread")
            .map(drop)
    }

    pub fn unresolve_thread(&self, thread_id: &str) -> Result<()> {
        self.mutate::<Ignored>(UNRESOLVE_THREAD, json!({ "threadId": thread_id }))
            .wrap_err("unresolve review thread")
            .map(drop)
    }

    /// Submit an approving review; an empty body is omitted.
    pub fn approve_pr(&self, pr_node_id: &str, body: &str) -> Result<()> {
        let body = (!body.is_empty()).then_some(body);
        self.mutate::<Ignored>(ADD_REVIEW, review_input(pr_node_id, body, "APPROVE"))
            .wrap_err("approve pull request")
            .map(drop)
    }

    /// Submit a "request changes" review. GitHub requires a body, so it is always sent.
    pub fn request_changes_pr(&self, pr_node_id: &str, body: &str) -> Result<()> {
        self.mutate::<Ignored>(
            ADD_REVIEW,
            review_input(pr_node_id, Some(body), "REQUEST_CHANGES"),
        )
        .wrap_err("request changes on pull request")
        .map(drop)
    }

    /// Submit a review with inline comment threads in one call. `event` is `APPROVE`,
    /// `REQUEST_CHANGES` or anything else for `COMMENT`. Threads go on the RIGHT side unless
    /// they say otherwise.
    pub fn submit_batch_review(
        &self,
        pr_node_id: &str,
        body: &str,
        event: &str,
        threads: &[DraftThread],
    ) -> Result<()> {
        let event = match event {
            "APPROVE" => "APPROVE",
            "REQUEST_CHANGES" => "REQUEST_CHANGES",
            _ => "COMMENT",
        };
        let mut input = review_input(pr_node_id, (!body.is_empty()).then_some(body), event);
        if !threads.is_empty() {
            input["threads"] = threads.iter().map(DraftThread::input).collect();
        }
        self.mutate::<Ignored>(ADD_REVIEW, input)
            .wrap_err("submit batch review")
            .map(drop)
    }

    /// Add labels to a pull request (or any labelable).
    pub fn add_labels(&self, labelable_id: &str, label_ids: &[String]) -> Result<()> {
        let input = json!({ "labelableId": labelable_id, "labelIds": label_ids });
        self.mutate::<Ignored>(ADD_LABELS, input)
            .wrap_err("add labels")
            .map(drop)
    }

    /// Remove labels from a pull request (or any labelable).
    pub fn remove_labels(&self, labelable_id: &str, label_ids: &[String]) -> Result<()> {
        let input = json!({ "labelableId": labelable_id, "labelIds": label_ids });
        self.mutate::<Ignored>(REMOVE_LABELS, input)
            .wrap_err("remove labels")
            .map(drop)
    }

    /// Request reviews from users and teams (both lists are always sent).
    pub fn request_reviews(
        &self,
        pr_node_id: &str,
        user_ids: &[String],
        team_ids: &[String],
    ) -> Result<()> {
        let input =
            json!({ "pullRequestId": pr_node_id, "userIds": user_ids, "teamIds": team_ids });
        self.mutate::<Ignored>(REQUEST_REVIEWS, input)
            .wrap_err("request reviews")
            .map(drop)
    }

    /// Create a review thread (inline comment) on the RIGHT side; returns the thread ID.
    pub fn add_pr_review_thread(
        &self,
        pr_node_id: &str,
        body: &str,
        path: &str,
        line: i64,
    ) -> Result<String> {
        let input = json!({
            "pullRequestId": pr_node_id,
            "body": body,
            "path": path,
            "line": line,
            "side": "RIGHT",
        });
        let data: AddThreadData = self
            .mutate(ADD_REVIEW_THREAD, input)
            .wrap_err("add review thread")?;
        Ok(data.add_pull_request_review_thread.thread.id)
    }

    /// Add a top-level comment to a pull request or issue; returns the comment ID.
    pub fn add_comment(&self, subject_node_id: &str, body: &str) -> Result<String> {
        let input = json!({ "subjectId": subject_node_id, "body": body });
        let data: AddCommentData = self.mutate(ADD_COMMENT, input).wrap_err("add comment")?;
        Ok(data.add_comment.comment_edge.node.id)
    }

    /// Edit the body of an issue/PR comment.
    pub fn update_comment(&self, comment_id: &str, body: &str) -> Result<()> {
        self.mutate::<Ignored>(UPDATE_COMMENT, json!({ "id": comment_id, "body": body }))
            .wrap_err("update comment")
            .map(drop)
    }

    /// Reply to a review thread; returns the new comment's ID.
    pub fn reply_to_thread(&self, thread_id: &str, body: &str) -> Result<String> {
        let input = json!({ "pullRequestReviewThreadId": thread_id, "body": body });
        let data: ReplyData = self
            .mutate(REPLY_TO_THREAD, input)
            .wrap_err("reply to review thread")?;
        Ok(data.add_pull_request_review_thread_reply.comment.id)
    }

    /// Close a pull request without merging it.
    pub fn close_pull_request(&self, pr_node_id: &str) -> Result<()> {
        self.mutate::<Ignored>(CLOSE_PR, json!({ "pullRequestId": pr_node_id }))
            .wrap_err("close pull request")
            .map(drop)
    }

    /// Mark a draft pull request ready for review.
    pub fn mark_ready_for_review(&self, pr_node_id: &str) -> Result<()> {
        self.mutate::<Ignored>(MARK_READY, json!({ "pullRequestId": pr_node_id }))
            .wrap_err("mark ready for review")
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::github::GithubError;
    use crate::github::fake::FakeTransport;

    fn client(fake: &FakeTransport) -> Client {
        Client::with_transport(Arc::new(fake.clone()))
    }

    fn input(fake: &FakeTransport) -> Value {
        let calls = fake.graphql_calls();
        assert_eq!(calls.len(), 1);
        calls[0].variables.clone().unwrap()["input"].clone()
    }

    #[test]
    fn mutations_send_go_input_shapes() {
        type Run = Box<dyn Fn(&Client) -> Result<()>>;
        let ids = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cases: Vec<(&str, Run, Value)> = vec![
            (
                "mergePullRequest",
                Box::new(|c| c.merge_pr("PR_1", MergeMethod::Squash)),
                json!({"pullRequestId": "PR_1", "mergeMethod": "SQUASH"}),
            ),
            (
                "enqueuePullRequest",
                Box::new(|c| c.enqueue_pr("PR_1")),
                json!({"pullRequestId": "PR_1"}),
            ),
            (
                "resolveReviewThread",
                Box::new(|c| c.resolve_thread("T_1")),
                json!({"threadId": "T_1"}),
            ),
            (
                "unresolveReviewThread",
                Box::new(|c| c.unresolve_thread("T_1")),
                json!({"threadId": "T_1"}),
            ),
            (
                "addPullRequestReview",
                Box::new(|c| c.approve_pr("PR_1", "")),
                json!({"pullRequestId": "PR_1", "event": "APPROVE"}),
            ),
            (
                "addPullRequestReview",
                Box::new(|c| c.approve_pr("PR_1", "lgtm")),
                json!({"pullRequestId": "PR_1", "event": "APPROVE", "body": "lgtm"}),
            ),
            (
                "addPullRequestReview",
                Box::new(|c| c.request_changes_pr("PR_1", "")),
                json!({"pullRequestId": "PR_1", "event": "REQUEST_CHANGES", "body": ""}),
            ),
            (
                "addPullRequestReview",
                Box::new(|c| {
                    c.submit_batch_review(
                        "PR_1",
                        "",
                        "REQUEST_CHANGES",
                        &[DraftThread {
                            path: "a.go".into(),
                            line: 3,
                            body: "x".into(),
                            ..Default::default()
                        }],
                    )
                }),
                json!({"pullRequestId": "PR_1", "event": "REQUEST_CHANGES",
                       "threads": [{"body": "x", "path": "a.go", "line": 3, "side": "RIGHT"}]}),
            ),
            (
                "addPullRequestReview",
                Box::new(|c| {
                    c.submit_batch_review(
                        "PR_1",
                        "",
                        "COMMENT",
                        &[DraftThread {
                            path: "a.go".into(),
                            line: 9,
                            body: "x".into(),
                            side: "LEFT".into(),
                            start_line: 7,
                        }],
                    )
                }),
                json!({"pullRequestId": "PR_1", "event": "COMMENT",
                       "threads": [{"body": "x", "path": "a.go", "line": 9, "side": "LEFT",
                                    "startLine": 7, "startSide": "LEFT"}]}),
            ),
            (
                "addPullRequestReview",
                Box::new(|c| c.submit_batch_review("PR_1", "b", "nonsense", &[])),
                json!({"pullRequestId": "PR_1", "event": "COMMENT", "body": "b"}),
            ),
            (
                "addLabelsToLabelable",
                Box::new(move |c| c.add_labels("PR_1", &ids(&["L1", "L2"]))),
                json!({"labelableId": "PR_1", "labelIds": ["L1", "L2"]}),
            ),
            (
                "addLabelsToLabelable",
                Box::new(|c| c.add_labels("PR_1", &[])),
                json!({"labelableId": "PR_1", "labelIds": []}),
            ),
            (
                "removeLabelsFromLabelable",
                Box::new(move |c| c.remove_labels("PR_1", &ids(&["L1"]))),
                json!({"labelableId": "PR_1", "labelIds": ["L1"]}),
            ),
            (
                "requestReviews",
                Box::new(move |c| c.request_reviews("PR_1", &ids(&["U1"]), &[])),
                json!({"pullRequestId": "PR_1", "userIds": ["U1"], "teamIds": []}),
            ),
            (
                "updateIssueComment",
                Box::new(|c| c.update_comment("IC_1", "hi")),
                json!({"id": "IC_1", "body": "hi"}),
            ),
            (
                "markPullRequestReadyForReview",
                Box::new(|c| c.mark_ready_for_review("PR_1")),
                json!({"pullRequestId": "PR_1"}),
            ),
            (
                "closePullRequest",
                Box::new(|c| c.close_pull_request("PR_1")),
                json!({"pullRequestId": "PR_1"}),
            ),
        ];

        for (field, run, want) in cases {
            let fake = FakeTransport::new();
            fake.on_graphql(&format!("{{{field}(input: $input)"), r#"{"data":{}}"#);
            run(&client(&fake)).unwrap_or_else(|e| panic!("{field}: {e}"));
            assert_eq!(input(&fake), want, "{field}");

            fake.on_graphql(
                "mutation(",
                r#"{"data":null,"errors":[{"message":"Could not resolve to a node with the global id of 'PR_1'"}]}"#,
            );
            let err = run(&client(&fake)).unwrap_err();
            assert!(
                matches!(err.github(), Some(GithubError::GraphQl(m)) if m[0].starts_with("Could not resolve")),
                "{field}: {err:?}"
            );
        }
    }

    #[test]
    fn mutations_return_created_ids() {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "addPullRequestReviewThread(",
            r#"{"data":{"addPullRequestReviewThread":{"thread":{"id":"PRRT_1"}}}}"#,
        );
        fake.on_graphql(
            "addComment(",
            r#"{"data":{"addComment":{"commentEdge":{"node":{"id":"IC_9"}}}}}"#,
        );
        fake.on_graphql(
            "addPullRequestReviewThreadReply(",
            r#"{"data":{"addPullRequestReviewThreadReply":{"comment":{"id":"PRRC_3"}}}}"#,
        );
        let c = client(&fake);
        assert_eq!(
            c.add_pr_review_thread("PR_1", "b", "a.go", 7).unwrap(),
            "PRRT_1"
        );
        assert_eq!(c.add_comment("PR_1", "hi").unwrap(), "IC_9");
        assert_eq!(c.reply_to_thread("T_1", "hi").unwrap(), "PRRC_3");

        let calls = fake.graphql_calls();
        assert_eq!(
            calls[0].variables,
            Some(
                json!({"input": {"pullRequestId": "PR_1", "body": "b", "path": "a.go", "line": 7, "side": "RIGHT"}})
            )
        );
        assert_eq!(
            calls[1].variables,
            Some(json!({"input": {"subjectId": "PR_1", "body": "hi"}}))
        );
        assert_eq!(
            calls[2].variables,
            Some(json!({"input": {"pullRequestReviewThreadId": "T_1", "body": "hi"}}))
        );
    }

    #[test]
    fn mutation_errors_carry_go_context() {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "mutation(",
            r#"{"errors":[{"message":"Pull request is not mergeable"}]}"#,
        );
        let err = client(&fake)
            .merge_pr("PR_1", MergeMethod::Merge)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "merge pull request: Pull request is not mergeable"
        );
        let err = client(&fake).add_comment("PR_1", "x").unwrap_err();
        assert_eq!(
            err.to_string(),
            "add comment: Pull request is not mergeable"
        );
    }
}
