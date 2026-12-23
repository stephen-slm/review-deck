//! AI TL;DR summary of a PR, cached in `ai_summaries`.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::process::CtxErr;
use super::{
    AiEvent, AiSummaryResult, CodexRequest, GH_NOT_INSTALLED, WorkspaceService, fetch_diff,
    now_rfc3339, rfc3339, run_codex,
};
use crate::Result;

pub const DEFAULT_SUMMARY_PROMPT: &str = "You are a senior software engineer. Based on the pull request diff, write a brief TL;DR summary in 2-3 sentences. Focus on WHAT changed and WHY. Be specific — mention key files, functions, or features affected. Output ONLY the summary text, no headings or formatting.";

const TIMEOUT: Duration = Duration::from_secs(2 * 60);

pub(crate) fn summary_request() -> CodexRequest {
    CodexRequest {
        prompt: DEFAULT_SUMMARY_PROMPT.to_string(),
        user_message: "Write a brief TL;DR summary of this pull request diff:",
        output_schema: None,
    }
}

impl WorkspaceService {
    /// The cached AI summary for a PR, if any.
    pub fn get_ai_summary(&self, pr_node_id: &str) -> Result<Option<AiSummaryResult>> {
        Ok(self
            .db
            .get_ai_summary(pr_node_id)?
            .map(|s| AiSummaryResult {
                summary: s.summary,
                cost: s.cost,
                duration: s.duration_ms as f64 / 1000.0,
                created_at: rfc3339(&s.created_at),
            }))
    }

    pub fn delete_ai_summary(&self, pr_node_id: &str) -> Result<()> {
        self.db.delete_ai_summary(pr_node_id)
    }

    /// Start a Codex summary of a PR. Emits `SummaryStarted`, then `SummaryResult` or
    /// `SummaryError`. Cancels any running summary.
    pub fn start_ai_summary(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        pr_node_id: &str,
        on_event: impl Fn(AiEvent) + Send + 'static,
    ) -> Result<()> {
        // Go's summary check omits the install link the other tasks give.
        let repo = self.ai_preflight(repo_owner, repo_name, GH_NOT_INSTALLED)?;
        let request = summary_request();
        let ctx = self.summary.start(TIMEOUT);

        let db = Arc::clone(&self.db);
        let (owner, name, node_id) = (
            repo_owner.to_string(),
            repo_name.to_string(),
            pr_node_id.to_string(),
        );
        thread::spawn(move || {
            on_event(AiEvent::SummaryStarted { pr_number });
            let error = |error: String| on_event(AiEvent::SummaryError { error });

            let diff = match fetch_diff(&ctx, &db, &repo.local_path, &owner, &name, pr_number) {
                Ok(d) => d,
                Err(e) => return error(e),
            };
            let result = run_codex(&ctx, &repo.local_path, &diff, &request);
            if ctx.err() == Some(CtxErr::DeadlineExceeded) {
                return error("Codex summary timed out (2 minute limit)".into());
            }
            let out = match result {
                Ok(o) => o,
                Err(e) => return error(e),
            };
            if !node_id.is_empty() {
                let _ = db.save_ai_summary(
                    &node_id,
                    &owner,
                    &name,
                    pr_number,
                    &out.text,
                    out.cost,
                    out.duration_ms,
                );
            }
            on_event(AiEvent::SummaryResult {
                summary: out.text,
                cost: out.cost,
                duration_ms: out.duration_ms,
                created_at: now_rfc3339(),
            });
        });
        Ok(())
    }

    pub fn cancel_ai_summary(&self) {
        self.summary.cancel();
    }
}
