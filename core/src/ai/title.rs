//! AI PR title generation, with the ticket prefix taken from the branch name.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::description::gh_pr_edit;
use super::process::CtxErr;
use super::{AiEvent, CodexRequest, GH_NOT_INSTALLED_URL, WorkspaceService, fetch_diff, run_codex};
use crate::Result;

pub const DEFAULT_TITLE_PROMPT: &str = r#"You are a senior software engineer writing a pull request title. Based on the diff provided, generate a single concise PR title that summarizes the changes.

Rules:
- Output ONLY the title text — no quotes, no prefix, no preamble, no explanation.
- Keep it under 72 characters.
- Use imperative mood (e.g. "Add user authentication" not "Added user authentication").
- Be specific about what changed, not vague.
- Do not include ticket/issue numbers — those will be added automatically."#;

const TIMEOUT: Duration = Duration::from_secs(3 * 60);

pub(crate) fn title_request(prompt: String) -> CodexRequest {
    CodexRequest {
        prompt,
        user_message: "Generate a short concise title for this pull request diff:",
        output_schema: None,
    }
}

/// The Jira-style ticket ID at the start of a branch name (`JIRA-123/add-login` gives
/// `JIRA-123`): Go's `^([A-Z][A-Z0-9]+-\d+)`.
pub fn ticket_prefix(branch: &str) -> Option<&str> {
    let b = branch.as_bytes();
    if !b.first()?.is_ascii_uppercase() {
        return None;
    }
    let mut i = 1;
    while i < b.len() && (b[i].is_ascii_uppercase() || b[i].is_ascii_digit()) {
        i += 1;
    }
    if i < 2 || b.get(i) != Some(&b'-') {
        return None;
    }
    let digits_start = i + 1;
    let mut j = digits_start;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    (j > digits_start).then(|| &branch[..j])
}

/// Codex's title cleaned of whitespace and wrapping quotes, prefixed with the ticket.
pub(crate) fn finish_title(raw: &str, branch: &str) -> String {
    let title = raw
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '`'))
        .trim();
    match ticket_prefix(branch) {
        Some(ticket) => format!("{ticket}: {title}"),
        None => title.to_string(),
    }
}

impl WorkspaceService {
    pub fn get_default_title_prompt(&self) -> String {
        DEFAULT_TITLE_PROMPT.to_string()
    }

    /// Start generating a PR title. Emits `TitleStarted`, then `TitleResult` or
    /// `TitleError`. Cancels any running generation.
    pub fn start_generate_title(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        branch_name: &str,
        on_event: impl Fn(AiEvent) + Send + 'static,
    ) -> Result<()> {
        let repo = self.ai_preflight(repo_owner, repo_name, GH_NOT_INSTALLED_URL)?;
        let request = title_request(self.prompt_setting("ai_title_prompt", DEFAULT_TITLE_PROMPT));
        let ctx = self.title.start(TIMEOUT);

        let db = Arc::clone(&self.db);
        let (owner, name, branch) = (
            repo_owner.to_string(),
            repo_name.to_string(),
            branch_name.to_string(),
        );
        thread::spawn(move || {
            on_event(AiEvent::TitleStarted { pr_number });
            let error = |error: String| on_event(AiEvent::TitleError { error });

            let diff = match fetch_diff(&ctx, &db, &repo.local_path, &owner, &name, pr_number) {
                Ok(d) => d,
                Err(e) => return error(e),
            };
            let result = run_codex(&ctx, &repo.local_path, &diff, &request);
            if ctx.err() == Some(CtxErr::DeadlineExceeded) {
                return error("Codex title generation timed out (3 minute limit)".into());
            }
            match result {
                Ok(out) => on_event(AiEvent::TitleResult {
                    title: finish_title(&out.text, &branch),
                }),
                Err(e) => error(e),
            }
        });
        Ok(())
    }

    pub fn cancel_generate_title(&self) {
        self.title.cancel();
    }

    /// Replace a PR's title on GitHub with `gh pr edit --title`.
    pub fn apply_pr_title(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        title: &str,
    ) -> Result<()> {
        gh_pr_edit(
            self, repo_owner, repo_name, pr_number, "--title", title, "PR title",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_prefix_cases() {
        let cases = [
            ("JIRA-123/add-login", Some("JIRA-123")),
            ("JIRA-123", Some("JIRA-123")),
            ("ABC-1-fix", Some("ABC-1")),
            ("AB12-345_thing", Some("AB12-345")),
            ("A1-2x", Some("A1-2")),
            ("PROJ-0042", Some("PROJ-0042")),
            ("A-1", None),
            ("abc-123", None),
            ("Jira-123", None),
            ("feature/JIRA-123", None),
            ("JIRA-abc", None),
            ("JIRA-", None),
            ("JIRA123", None),
            ("1ABC-2", None),
            ("", None),
            ("main", None),
        ];
        for (branch, want) in cases {
            assert_eq!(ticket_prefix(branch), want, "{branch}");
        }
    }

    #[test]
    fn finish_title_cleans_and_prefixes() {
        assert_eq!(
            finish_title("  \"Add retry backoff\"\n", "PAY-42/retries"),
            "PAY-42: Add retry backoff"
        );
        assert_eq!(finish_title("`'Add x'`", "main"), "Add x");
        assert_eq!(finish_title("\" Add x \"", "main"), "Add x");
    }
}
