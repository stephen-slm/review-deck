//! AI PR description generation and applying a description with `gh pr edit`.

use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::process::CtxErr;
use super::{
    AiEvent, CodexRequest, GH_NOT_INSTALLED, GH_NOT_INSTALLED_URL, WorkspaceService, fetch_diff,
    gh_env, other, run_codex,
};
use crate::Result;

pub const DEFAULT_DESCRIPTION_PROMPT: &str = r###"You are a senior software engineer writing a pull request description. Based on the diff provided, generate a clear and comprehensive PR description in GitHub-flavored Markdown.

Structure your response as:

## Summary
A clear 1-3 sentence summary of what this PR does and why.

## Changes
- Bulleted list of the key changes made, grouped logically.
- Separate every bullet point with a blank line so each renders on its own line.

## Testing
- Brief notes on how the changes should be tested, or what was tested.

Be concise but thorough. Focus on the "what" and "why", not line-by-line details. Output ONLY the markdown description — no preamble, no wrapping code fences.

IMPORTANT: Use "## Summary" exactly, without an "[AI]" suffix.
Every other top-level markdown header must include an "[AI]" suffix to indicate AI-generated content.
For example, "## Changes" becomes "## Changes [AI]"."###;

const TIMEOUT: Duration = Duration::from_secs(3 * 60);

pub(crate) fn description_request(prompt: String) -> CodexRequest {
    CodexRequest {
        prompt,
        user_message: "Generate a description for this pull request diff:",
        output_schema: None,
    }
}

/// Run `gh pr edit <n> <flag> <value> --repo owner/name`, failing with `what`.
pub(crate) fn gh_pr_edit(
    service: &WorkspaceService,
    repo_owner: &str,
    repo_name: &str,
    pr_number: i64,
    flag: &str,
    value: &str,
    what: &str,
) -> Result<()> {
    if !crate::gitutil::is_gh_installed() {
        return Err(other(GH_NOT_INSTALLED));
    }
    let repo = service.tracked_repo(repo_owner, repo_name)?;
    edit_pr(
        &service.db,
        &repo.local_path,
        repo_owner,
        repo_name,
        pr_number,
        flag,
        value,
        what,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_pr(
    db: &crate::storage::Db,
    repo_dir: &str,
    repo_owner: &str,
    repo_name: &str,
    pr_number: i64,
    flag: &str,
    value: &str,
    what: &str,
) -> Result<()> {
    let out = Command::new("gh")
        .args([
            "pr",
            "edit",
            &pr_number.to_string(),
            flag,
            value,
            "--repo",
            &format!("{repo_owner}/{repo_name}"),
        ])
        .current_dir(repo_dir)
        .envs(gh_env(db))
        .stdin(std::process::Stdio::null())
        .output();
    let msg = match out {
        Ok(o) if o.status.success() => return Ok(()),
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if stderr.is_empty() {
                crate::gitutil::exit_status_string(o.status)
            } else {
                stderr
            }
        }
        Err(e) => crate::gitutil::spawn_error_string("gh", &e),
    };
    Err(other(format!("failed to update {what}: {msg}")))
}

impl WorkspaceService {
    pub fn get_default_description_prompt(&self) -> String {
        DEFAULT_DESCRIPTION_PROMPT.to_string()
    }

    /// Start generating a PR description. Emits `DescriptionStarted`, then
    /// `DescriptionResult` or `DescriptionError`. Cancels any running generation.
    pub fn start_generate_description(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        on_event: impl Fn(AiEvent) + Send + 'static,
    ) -> Result<()> {
        let repo = self.ai_preflight(repo_owner, repo_name, GH_NOT_INSTALLED_URL)?;
        let request = description_request(
            self.prompt_setting("ai_description_prompt", DEFAULT_DESCRIPTION_PROMPT),
        );
        let ctx = self.description.start(TIMEOUT);

        let db = Arc::clone(&self.db);
        let (owner, name) = (repo_owner.to_string(), repo_name.to_string());
        thread::spawn(move || {
            on_event(AiEvent::DescriptionStarted { pr_number });
            let error = |error: String| on_event(AiEvent::DescriptionError { error });

            let diff = match fetch_diff(&ctx, &db, &repo.local_path, &owner, &name, pr_number) {
                Ok(d) => d,
                Err(e) => return error(e),
            };
            let result = run_codex(&ctx, &repo.local_path, &diff, &request);
            if ctx.err() == Some(CtxErr::DeadlineExceeded) {
                return error("Codex description generation timed out (3 minute limit)".into());
            }
            match result {
                Ok(out) => on_event(AiEvent::DescriptionResult {
                    description: out.text,
                    cost: out.cost,
                    duration_ms: out.duration_ms,
                }),
                Err(e) => error(e),
            }
        });
        Ok(())
    }

    pub fn cancel_generate_description(&self) {
        self.description.cancel();
    }

    /// Replace a PR's body on GitHub with `gh pr edit --body`.
    pub fn apply_pr_description(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        body: &str,
    ) -> Result<()> {
        gh_pr_edit(
            self,
            repo_owner,
            repo_name,
            pr_number,
            "--body",
            body,
            "PR description",
        )
    }
}
