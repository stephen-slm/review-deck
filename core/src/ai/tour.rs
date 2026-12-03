//! AI code tour of a PR, cached in `code_tours`, and its tracked block in the PR body.

use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::description::edit_pr;
use super::process::CtxErr;
use super::{
    AiEvent, CodeTourResult, CodexRequest, GH_NOT_INSTALLED, GH_NOT_INSTALLED_URL,
    WorkspaceService, extract_json, fetch_diff, gh_env, now_rfc3339, other, rfc3339, run_codex,
};
use crate::{Result, gitutil};

pub const DEFAULT_TOUR_PROMPT: &str = r#"You are generating a code tour of a pull request for an engineer who already reads code. Be dense. Explain what the diff does NOT already show: why this change, what invariant it preserves, what it replaces, what non-obvious constraint it satisfies.

Output ONLY a JSON object (no markdown fences, no preamble) with this exact structure:
{
  "title": "Short title (under 60 chars, imperative mood)",
  "summary": "2-3 sentences: what changed and why. No preamble.",
  "steps": [
    {
      "title": "Terse step title",
      "description": "Markdown body.",
      "file": "path/to/file.go",
      "startLine": 10,
      "endLine": 25,
      "changeType": "added"
    }
  ]
}

Step count is a HARD CAP scaled to diff size:
- Under 200 changed lines: 1-3 steps.
- 200-1000 changed lines: 3-6 steps.
- Over 1000 changed lines: 6-10 steps. Never more than 10.

Step rules:
- Description: under 60 words. Bullet-first when listing things. No "In this step...", no "Let's look at...", no colleague-walking-through-code voice.
- Title: symbol name, subsystem, or action verb phrase ("Add retry backoff", not "We introduce a retry mechanism").
- One step per meaningful change. Do NOT split a large single-purpose change into multiple steps just because it spans many lines — a 200-line range is fine if it is one logical unit.
- Skip trivial changes (renames, formatting, import reshuffles) unless they matter.
- Order steps by importance, not file order.
- changeType must be one of: "added", "modified", "removed", "context".
- A step may use file="" and omit line numbers if it describes cross-cutting structure, but prefer concrete file+line steps.
- Output ONLY valid JSON — no trailing commas, no comments."#;

const TIMEOUT: Duration = Duration::from_secs(8 * 60);

/// HTML comments delimiting the code-tour block in a PR description, so re-runs replace
/// the block instead of growing the description.
pub const CODE_TOUR_BLOCK_START: &str = "<!-- review-deck:code-tour-start -->";
pub const CODE_TOUR_BLOCK_END: &str = "<!-- review-deck:code-tour-end -->";

pub(crate) fn tour_request() -> CodexRequest {
    CodexRequest {
        prompt: DEFAULT_TOUR_PROMPT.to_string(),
        user_message: "Generate a guided code tour for this pull request diff:",
        output_schema: None,
    }
}

const BLANKS: &[char] = &[' ', '\t', '\n'];

/// `current_body` with the tour block replacing an existing tracked block, or appended.
pub fn merge_code_tour_into_body(current_body: &str, tour_markdown: &str) -> String {
    let block = format!(
        "{CODE_TOUR_BLOCK_START}\n{}\n{CODE_TOUR_BLOCK_END}",
        tour_markdown.trim()
    );

    if let (Some(start), Some(end)) = (
        current_body.find(CODE_TOUR_BLOCK_START),
        current_body.find(CODE_TOUR_BLOCK_END),
    ) && end > start
    {
        let before = current_body[..start].trim_end_matches(BLANKS);
        let after = current_body[end + CODE_TOUR_BLOCK_END.len()..].trim_start_matches(BLANKS);
        let mut parts = Vec::with_capacity(3);
        if !before.is_empty() {
            parts.push(before);
        }
        parts.push(&block);
        if !after.is_empty() {
            parts.push(after);
        }
        return parts.join("\n\n");
    }

    let trimmed = current_body.trim_end_matches(BLANKS);
    if trimmed.is_empty() {
        return block;
    }
    format!("{trimmed}\n\n{block}")
}

impl WorkspaceService {
    /// The cached code tour for a PR, if one exists and is under seven days old.
    pub fn get_code_tour(&self, pr_node_id: &str) -> Result<Option<CodeTourResult>> {
        Ok(self.db.get_code_tour(pr_node_id)?.map(|t| CodeTourResult {
            tour: t.tour,
            cost: t.cost,
            duration: t.duration_ms as f64 / 1000.0,
            comment_node_id: t.tour_comment_node_id,
            created_at: rfc3339(&t.created_at),
        }))
    }

    pub fn delete_code_tour(&self, pr_node_id: &str) -> Result<()> {
        self.db.delete_code_tour(pr_node_id)
    }

    /// Start a Codex code tour of a PR. Emits `TourStarted`, then `TourResult` or
    /// `TourError`; a cancelled tour stops silently. Cancels any running tour.
    pub fn start_code_tour(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        pr_node_id: &str,
        on_event: impl Fn(AiEvent) + Send + 'static,
    ) -> Result<()> {
        let repo = self.ai_preflight(repo_owner, repo_name, GH_NOT_INSTALLED_URL)?;
        let request = tour_request();
        let ctx = self.tour.start(TIMEOUT);

        let db = Arc::clone(&self.db);
        let (owner, name, node_id) = (
            repo_owner.to_string(),
            repo_name.to_string(),
            pr_node_id.to_string(),
        );
        thread::spawn(move || {
            on_event(AiEvent::TourStarted { pr_number });
            let error = |error: String| on_event(AiEvent::TourError { error });

            let diff = match fetch_diff(&ctx, &db, &repo.local_path, &owner, &name, pr_number) {
                Ok(d) => d,
                Err(e) => return error(e),
            };
            let result = run_codex(&ctx, &repo.local_path, &diff, &request);
            match ctx.err() {
                Some(CtxErr::DeadlineExceeded) => {
                    return error("Codex code tour timed out (8 minute limit)".into());
                }
                // Cancelled by the user: stop silently.
                Some(CtxErr::Canceled) => return,
                None => {}
            }
            let out = match result {
                Ok(o) => o,
                Err(e) => return error(e),
            };

            let tour = extract_json(&out.text);
            if tour.is_empty() {
                return error("Codex returned invalid JSON for the code tour".into());
            }

            // Saving keeps any stored comment node ID so re-posting updates that comment.
            let mut comment_node_id = String::new();
            if !node_id.is_empty() {
                let _ = db.save_code_tour(
                    &node_id,
                    &owner,
                    &name,
                    pr_number,
                    &tour,
                    out.cost,
                    out.duration_ms,
                );
                if let Ok(Some(saved)) = db.get_code_tour(&node_id) {
                    comment_node_id = saved.tour_comment_node_id;
                }
            }
            on_event(AiEvent::TourResult {
                tour,
                cost: out.cost,
                duration_ms: out.duration_ms,
                comment_node_id,
                created_at: now_rfc3339(),
            });
        });
        Ok(())
    }

    /// Record the PR comment hosting a cached tour, so later posts update it.
    pub fn set_code_tour_comment_id(&self, pr_node_id: &str, comment_id: &str) -> Result<()> {
        if pr_node_id.is_empty() {
            return Err(other("pr node ID is required"));
        }
        self.db.set_code_tour_comment_id(pr_node_id, comment_id)
    }

    pub fn cancel_code_tour(&self) {
        self.tour.cancel();
    }

    /// Add or replace the tracked code-tour block in the PR description on GitHub.
    pub fn append_code_tour_to_description(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        tour_markdown: &str,
    ) -> Result<()> {
        if tour_markdown.trim().is_empty() {
            return Err(other("tour markdown is empty"));
        }
        if !gitutil::is_gh_installed() {
            return Err(other(GH_NOT_INSTALLED));
        }
        let repo = self.tracked_repo(repo_owner, repo_name)?;

        let out = Command::new("gh")
            .args([
                "pr",
                "view",
                &pr_number.to_string(),
                "--json",
                "body",
                "--repo",
                &format!("{repo_owner}/{repo_name}"),
            ])
            .current_dir(&repo.local_path)
            .envs(gh_env(&self.db))
            .stdin(std::process::Stdio::null())
            .output();
        let view = match out {
            Ok(o) if o.status.success() => o.stdout,
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                let msg = if stderr.is_empty() {
                    gitutil::exit_status_string(o.status)
                } else {
                    stderr
                };
                return Err(other(format!("failed to fetch PR description: {msg}")));
            }
            Err(e) => {
                return Err(other(format!(
                    "failed to fetch PR description: {}",
                    gitutil::spawn_error_string("gh", &e)
                )));
            }
        };

        #[derive(serde::Deserialize)]
        struct View {
            #[serde(default)]
            body: Option<String>,
        }
        let parsed: View = serde_json::from_slice(&view)
            .map_err(|e| other(format!("failed to parse PR description: {e}")))?;
        let new_body =
            merge_code_tour_into_body(parsed.body.as_deref().unwrap_or_default(), tour_markdown);

        edit_pr(
            &self.db,
            &repo.local_path,
            repo_owner,
            repo_name,
            pr_number,
            "--body",
            &new_body,
            "PR description",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(md: &str) -> String {
        format!("{CODE_TOUR_BLOCK_START}\n{md}\n{CODE_TOUR_BLOCK_END}")
    }

    #[test]
    fn appends_to_empty_body() {
        assert_eq!(merge_code_tour_into_body("", "  tour\n"), block("tour"));
        assert_eq!(merge_code_tour_into_body(" \n\t", "tour"), block("tour"));
    }

    #[test]
    fn appends_after_existing_body() {
        assert_eq!(
            merge_code_tour_into_body("## Summary\nText\n\n", "tour"),
            format!("## Summary\nText\n\n{}", block("tour"))
        );
    }

    #[test]
    fn replaces_existing_block() {
        let body = format!("Intro\n\n{}\n\nOutro\n", block("old"));
        assert_eq!(
            merge_code_tour_into_body(&body, "new"),
            format!("Intro\n\n{}\n\nOutro\n", block("new"))
        );
    }

    #[test]
    fn replaces_block_at_edges() {
        assert_eq!(
            merge_code_tour_into_body(&block("old"), "new"),
            block("new")
        );
        let body = format!("{}\n\n\nAfter", block("old"));
        assert_eq!(
            merge_code_tour_into_body(&body, "new"),
            format!("{}\n\nAfter", block("new"))
        );
    }

    #[test]
    fn re_running_is_idempotent() {
        let once = merge_code_tour_into_body("Body", "tour");
        assert_eq!(merge_code_tour_into_body(&once, "tour"), once);
    }

    #[test]
    fn end_marker_before_start_appends() {
        let body = format!("{CODE_TOUR_BLOCK_END} x {CODE_TOUR_BLOCK_START}");
        assert_eq!(
            merge_code_tour_into_body(&body, "t"),
            format!("{body}\n\n{}", block("t"))
        );
    }
}
