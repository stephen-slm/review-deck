//! AI code review. Unlike Go's markdown review, Codex returns JSON matching
//! [`REVIEW_SCHEMA`] (via `--output-schema`), stored as-is in `ai_reviews.review`.

use std::sync::Arc;
use std::thread;

use serde::{Deserialize, Serialize};

use super::process::CtxErr;
use super::{
    AiEvent, AiReviewResult, CodexRequest, GH_NOT_INSTALLED_URL, WorkspaceService,
    ai_review_timeout, fetch_diff, now_rfc3339, rfc3339, run_codex,
};
use crate::Result;

/// The built-in, user-replaceable part of the review prompt: what to look for.
/// [`STRUCTURED_REVIEW_FORMAT`] is always appended, so this no longer describes an
/// output layout as Go's markdown prompt did.
pub const DEFAULT_REVIEW_PROMPT: &str = "You are a senior code reviewer. Analyze this pull request diff for: bugs, security vulnerabilities, performance issues, and code quality concerns. Be concise and actionable.";

/// Go's full markdown default review prompt. Go's "Reset to default" saved it as the
/// custom prompt, so a stored copy counts as unset: its layout contradicts the JSON format.
const GO_DEFAULT_REVIEW_PROMPT: &str = r###"You are a senior code reviewer. Analyze this pull request diff for: bugs, security vulnerabilities, performance issues, and code quality concerns. Be concise and actionable. Structure your response as:

## Summary
1-2 sentence overview of the changes.

## Issues Found
- Bulleted list of problems found (bugs, security, performance). If none, say "No issues found."

## Suggestions
- Bulleted list of improvements or best practices. If none, say "No suggestions."

Keep your response focused and under 500 words."###;

/// Output instructions appended to every review prompt, built-in or custom.
pub const STRUCTURED_REVIEW_FORMAT: &str = r#"Respond with a single JSON object matching the provided output schema. This format overrides any output format described above.

- "summary": 1-3 sentences on what the pull request changes and why. Markdown allowed.
- "cohorts": group the changed files into a few logical areas of the change (for example "Storage", "API handlers", "Tests"). Each cohort has a short "name", the repository-relative "files" it covers exactly as they appear in the diff, and a one-sentence "summary". List every changed file in exactly one cohort.
- "findings": concrete problems or improvements, most important first. Use an empty array when there are none. Each finding has:
  - "severity": "issue" for bugs, security vulnerabilities, data loss or incorrect behavior; "refactor" for maintainability, performance or design improvements; "nitpick" for minor style or naming.
  - "path": the repository-relative file path as it appears in the diff.
  - "start_line" and "end_line": the inclusive line range in the new version of the file that the finding refers to. Use lines that appear in the diff; for a single line, use the same number for both.
  - "title": a short headline (under 80 characters).
  - "body": a concise markdown explanation of the problem and why it matters.
  - "suggestion": replacement code for exactly lines start_line..end_line in the new file, without diff markers or code fences, or null when no concrete replacement applies.

Report only findings you are confident about, and keep the whole response under 800 words."#;

/// JSON Schema for the structured review. Strict mode: every property required, no
/// additional properties, `suggestion` nullable.
pub const REVIEW_SCHEMA: &str = r#"{
  "type": "object",
  "additionalProperties": false,
  "required": ["summary", "cohorts", "findings"],
  "properties": {
    "summary": { "type": "string" },
    "cohorts": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "files", "summary"],
        "properties": {
          "name": { "type": "string" },
          "files": { "type": "array", "items": { "type": "string" } },
          "summary": { "type": "string" }
        }
      }
    },
    "findings": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["severity", "path", "start_line", "end_line", "title", "body", "suggestion"],
        "properties": {
          "severity": { "type": "string", "enum": ["issue", "refactor", "nitpick"] },
          "path": { "type": "string" },
          "start_line": { "type": "integer", "minimum": 1 },
          "end_line": { "type": "integer", "minimum": 1 },
          "title": { "type": "string" },
          "body": { "type": "string" },
          "suggestion": { "type": ["string", "null"] }
        }
      }
    }
  }
}"#;

const USER_MESSAGE: &str = "Review this pull request diff:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Issue,
    Refactor,
    Nitpick,
}

/// A logical group of changed files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cohort {
    pub name: String,
    pub files: Vec<String>,
    pub summary: String,
}

/// One review comment anchored to a line range in the new file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    pub path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub title: String,
    pub body: String,
    pub suggestion: Option<String>,
}

/// A review in the [`REVIEW_SCHEMA`] shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredReview {
    pub summary: String,
    pub cohorts: Vec<Cohort>,
    pub findings: Vec<Finding>,
}

/// A stored review: structured JSON, or markdown from the Go build or unparseable output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiReview {
    Structured(StructuredReview),
    Markdown(String),
}

impl AiReview {
    /// Structured if `text` is a JSON object of the review shape, otherwise markdown.
    /// Findings with an unknown severity or no usable line range are dropped rather
    /// than failing the whole review.
    pub fn parse(text: &str) -> Self {
        let trimmed = text.trim();
        if trimmed.starts_with('{')
            && let Ok(raw) = serde_json::from_str::<RawReview>(trimmed)
        {
            return AiReview::Structured(raw.into_review());
        }
        AiReview::Markdown(text.to_string())
    }
}

/// The parse-time shape: line numbers and severity are checked per finding.
#[derive(Deserialize)]
struct RawReview {
    summary: String,
    cohorts: Vec<Cohort>,
    findings: Vec<RawFinding>,
}

#[derive(Deserialize)]
struct RawFinding {
    severity: String,
    path: String,
    start_line: i64,
    end_line: i64,
    title: String,
    body: String,
    suggestion: Option<String>,
}

impl RawReview {
    fn into_review(self) -> StructuredReview {
        StructuredReview {
            summary: self.summary,
            cohorts: self.cohorts,
            findings: self
                .findings
                .into_iter()
                .filter_map(RawFinding::into_finding)
                .collect(),
        }
    }
}

impl RawFinding {
    /// A finding needs a known severity and a start line of at least 1; an end line
    /// before the start (or out of range) is clamped to the start.
    fn into_finding(self) -> Option<Finding> {
        let severity = match self.severity.as_str() {
            "issue" => Severity::Issue,
            "refactor" => Severity::Refactor,
            "nitpick" => Severity::Nitpick,
            _ => return None,
        };
        let start_line = u32::try_from(self.start_line).ok().filter(|&l| l >= 1)?;
        let end_line = u32::try_from(self.end_line)
            .ok()
            .filter(|&l| l >= start_line)
            .unwrap_or(start_line);
        Some(Finding {
            severity,
            path: self.path,
            start_line,
            end_line,
            title: self.title,
            body: self.body,
            suggestion: self.suggestion,
        })
    }
}

/// The review prompt: the user's prompt (or the default) followed by the output format.
pub(crate) fn review_prompt(custom: Option<&str>) -> String {
    let base = custom
        .filter(|p| !p.trim().is_empty() && p.trim() != GO_DEFAULT_REVIEW_PROMPT)
        .unwrap_or(DEFAULT_REVIEW_PROMPT);
    format!("{base}\n\n{STRUCTURED_REVIEW_FORMAT}")
}

pub(crate) fn review_request(custom: Option<&str>) -> CodexRequest {
    CodexRequest {
        prompt: review_prompt(custom),
        user_message: USER_MESSAGE,
        output_schema: Some(REVIEW_SCHEMA),
    }
}

impl WorkspaceService {
    /// The built-in review prompt shown in settings.
    pub fn get_default_review_prompt(&self) -> String {
        DEFAULT_REVIEW_PROMPT.to_string()
    }

    /// The cached AI review for a PR, if one exists and is under seven days old.
    pub fn get_ai_review(&self, pr_node_id: &str) -> Result<Option<AiReviewResult>> {
        Ok(self.db.get_ai_review(pr_node_id)?.map(|r| AiReviewResult {
            review: r.review,
            cost: r.cost,
            duration: r.duration_ms as f64 / 1000.0,
            created_at: rfc3339(&r.created_at),
        }))
    }

    pub fn delete_ai_review(&self, pr_node_id: &str) -> Result<()> {
        self.db.delete_ai_review(pr_node_id)
    }

    /// Start a Codex review of a PR. Emits `ReviewStarted`, then `ReviewResult` or
    /// `ReviewError`. Cancels a review of the same PR that is still running; reviews of
    /// other PRs keep running.
    pub fn start_ai_review(
        &self,
        repo_owner: &str,
        repo_name: &str,
        pr_number: i64,
        pr_node_id: &str,
        on_event: impl Fn(AiEvent) + Send + 'static,
    ) -> Result<()> {
        let repo = self.ai_preflight(repo_owner, repo_name, GH_NOT_INSTALLED_URL)?;
        let custom = self.db.get_setting("ai_review_prompt").ok().flatten();
        let request = review_request(custom.as_deref());
        let timeout = ai_review_timeout(&self.db);
        let ctx = self.review.start(pr_node_id, timeout);
        let slots = Arc::clone(&self.review);

        let db = Arc::clone(&self.db);
        let (owner, name, node_id) = (
            repo_owner.to_string(),
            repo_name.to_string(),
            pr_node_id.to_string(),
        );
        thread::spawn(move || {
            // A closure, so every early return still reaches `finish`.
            let run = || {
                on_event(AiEvent::ReviewStarted { pr_number });
                let error = |error: String| on_event(AiEvent::ReviewError { error });

                let diff = match fetch_diff(&ctx, &db, &repo.local_path, &owner, &name, pr_number) {
                    Ok(d) => d,
                    Err(e) => return error(e),
                };
                let result = run_codex(&ctx, &repo.local_path, &diff, &request);
                if ctx.err() == Some(CtxErr::DeadlineExceeded) {
                    return error(format!(
                        "Codex review timed out ({} minute limit)",
                        timeout.as_secs() / 60
                    ));
                }
                let out = match result {
                    Ok(o) => o,
                    Err(e) => return error(e),
                };

                if !node_id.is_empty() {
                    let _ = db.save_ai_review(
                        &node_id,
                        &owner,
                        &name,
                        pr_number,
                        &out.text,
                        out.cost,
                        out.duration_ms,
                    );
                }
                on_event(AiEvent::ReviewResult {
                    review: out.text,
                    cost: out.cost,
                    duration_ms: out.duration_ms,
                    created_at: now_rfc3339(),
                });
            };
            run();
            slots.finish(&node_id, &ctx);
        });
        Ok(())
    }

    /// Cancel the PR's running review, if any.
    pub fn cancel_ai_review(&self, pr_node_id: &str) {
        self.review.cancel(pr_node_id);
    }

    /// Whether a review of the PR is running.
    pub fn is_ai_review_running(&self, pr_node_id: &str) -> bool {
        self.review.is_running(pr_node_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::codex_args;

    const STRUCTURED: &str = r#"{
        "summary": "Adds retries.",
        "cohorts": [{"name": "Client", "files": ["src/client.rs"], "summary": "Retry loop."}],
        "findings": [
            {"severity": "issue", "path": "src/client.rs", "start_line": 10, "end_line": 12,
             "title": "Unbounded retries", "body": "Loops forever.", "suggestion": "for _ in 0..3 {}"},
            {"severity": "nitpick", "path": "src/client.rs", "start_line": 3, "end_line": 3,
             "title": "Naming", "body": "Rename.", "suggestion": null}
        ]
    }"#;

    #[test]
    fn parse_structured() {
        let AiReview::Structured(r) = AiReview::parse(STRUCTURED) else {
            panic!("expected structured review");
        };
        assert_eq!(r.summary, "Adds retries.");
        assert_eq!(r.cohorts[0].files, vec!["src/client.rs"]);
        assert_eq!(r.findings.len(), 2);
        assert_eq!(r.findings[0].severity, Severity::Issue);
        assert_eq!(
            r.findings[0].suggestion.as_deref(),
            Some("for _ in 0..3 {}")
        );
        assert_eq!(r.findings[1].severity, Severity::Nitpick);
        assert_eq!(r.findings[1].suggestion, None);
    }

    #[test]
    fn parse_round_trips() {
        let AiReview::Structured(r) = AiReview::parse(STRUCTURED) else {
            panic!()
        };
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(AiReview::parse(&json), AiReview::Structured(r));
    }

    #[test]
    fn parse_legacy_markdown() {
        let md = "## Summary\nAdds retries.\n\n## Issues Found\n- No issues found.";
        assert_eq!(AiReview::parse(md), AiReview::Markdown(md.to_string()));
    }

    #[test]
    fn parse_malformed_falls_back_to_markdown() {
        for bad in [
            r#"{"summary": "x""#,
            r#"{"summary": "x", "cohorts": []}"#,
            r#"{"summary": "x", "cohorts": [], "findings": [{"severity": "issue", "path": "a", "start_line": 1.5, "end_line": 1, "title": "t", "body": "b", "suggestion": null}]}"#,
            "[]",
            "",
        ] {
            assert_eq!(
                AiReview::parse(bad),
                AiReview::Markdown(bad.to_string()),
                "{bad}"
            );
        }
    }

    #[test]
    fn parse_drops_or_clamps_bad_findings() {
        let f = |sev: &str, start: i64, end: i64| {
            format!(
                r#"{{"severity": "{sev}", "path": "a", "start_line": {start}, "end_line": {end}, "title": "t", "body": "b", "suggestion": null}}"#
            )
        };
        let text = format!(
            r#"{{"summary": "x", "cohorts": [], "findings": [{}, {}, {}, {}, {}, {}]}}"#,
            f("blocker", 1, 1),
            f("issue", -1, 4),
            f("issue", 0, 0),
            f("issue", 5, 3),
            f("refactor", 7, -2),
            f("nitpick", 9, 10),
        );
        let AiReview::Structured(r) = AiReview::parse(&text) else {
            panic!("expected structured review");
        };
        let lines: Vec<(Severity, u32, u32)> = r
            .findings
            .iter()
            .map(|f| (f.severity, f.start_line, f.end_line))
            .collect();
        assert_eq!(
            lines,
            vec![
                (Severity::Issue, 5, 5),
                (Severity::Refactor, 7, 7),
                (Severity::Nitpick, 9, 10)
            ]
        );
    }

    #[test]
    fn go_default_prompt_counts_as_unset() {
        assert_eq!(
            review_prompt(Some(GO_DEFAULT_REVIEW_PROMPT)),
            review_prompt(None)
        );
        let saved = format!("{GO_DEFAULT_REVIEW_PROMPT}\n");
        assert_eq!(review_prompt(Some(&saved)), review_prompt(None));
    }

    #[test]
    fn schema_is_strict() {
        let schema: serde_json::Value = serde_json::from_str(REVIEW_SCHEMA).unwrap();
        fn check(v: &serde_json::Value) {
            if v["type"] == "object" {
                assert_eq!(v["additionalProperties"], false);
                let props = v["properties"].as_object().unwrap();
                let mut required: Vec<&str> = v["required"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| r.as_str().unwrap())
                    .collect();
                let mut keys: Vec<&str> = props.keys().map(String::as_str).collect();
                required.sort();
                keys.sort();
                assert_eq!(required, keys);
                props.values().for_each(check);
            }
            if let Some(items) = v.get("items") {
                check(items);
            }
        }
        check(&schema);
        let finding = &schema["properties"]["findings"]["items"]["properties"];
        assert_eq!(finding["start_line"]["minimum"], 1);
        assert_eq!(finding["end_line"]["minimum"], 1);
        assert_eq!(
            schema["properties"]["findings"]["items"]["properties"]["suggestion"]["type"],
            serde_json::json!(["string", "null"])
        );
    }

    #[test]
    fn prompt_keeps_custom_instructions() {
        let p = review_prompt(None);
        assert!(p.starts_with(DEFAULT_REVIEW_PROMPT));
        assert!(p.ends_with(STRUCTURED_REVIEW_FORMAT));
        let p = review_prompt(Some("Focus on SQL injection."));
        assert!(p.starts_with("Focus on SQL injection.\n\n"));
        assert!(p.ends_with(STRUCTURED_REVIEW_FORMAT));
        assert!(!p.contains(DEFAULT_REVIEW_PROMPT));
        assert_eq!(review_prompt(Some("  \n")), review_prompt(None));
    }

    #[test]
    fn review_request_uses_schema() {
        let req = review_request(None);
        assert_eq!(req.user_message, "Review this pull request diff:");
        assert_eq!(req.output_schema, Some(REVIEW_SCHEMA));
        let args = codex_args("/repo", "/tmp/out.txt", Some("/tmp/schema.json"));
        let i = args.iter().position(|a| a == "--output-schema").unwrap();
        assert_eq!(args[i + 1], "/tmp/schema.json");
        assert_eq!(args.last().unwrap(), "-");
    }
}
