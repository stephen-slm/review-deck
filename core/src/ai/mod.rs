//! Local workspace actions and Codex-backed AI tasks: port of Go's
//! `internal/services/workspace.go`.
//!
//! Wails events become [`AiEvent`]s passed to the `on_event` callback each `start_*`
//! method takes. `start_*` validates, then runs the task on a thread and returns at once.
//! One task of each kind runs at a time: starting another cancels the previous one,
//! which then reports its error (`"cancelled"`, or a killed `gh pr diff`) as Go does.
//! Callers that bind state to each start's callback can tell stale events apart.

mod description;
pub mod process;
mod review;
mod summary;
mod title;
mod tour;
mod workspace;

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};

use crate::gitutil;
use crate::storage::{Db, TrackedRepo};
use crate::{Error, Result};
use process::{CtxErr, RunError, TaskCtx, TaskSlot};

pub use review::{AiReview, Cohort, Finding, Severity, StructuredReview};
pub use title::ticket_prefix;
pub use tour::merge_code_tour_into_body;

/// Codex model, pinned so user-level Codex configuration cannot change it.
pub const CODEX_MODEL: &str = "gpt-5.6-sol";
pub const CODEX_REASONING_EFFORT: &str = "high";
pub const CODEX_INSTALL_URL: &str = "https://developers.openai.com/codex/cli/";

/// Developer instructions that keep Codex to a single unattended analysis run.
pub const CODEX_TASK_INSTRUCTIONS: &str = "You are running inside Review Deck, an unattended application that has already fetched the pull request diff.
Complete the requested analysis in a single run and return only the requested final response.
Do not invoke skills, interactive review workflows, subagents, or external services.
Use targeted read-only source lookups only when needed to verify a concrete issue in the supplied diff; do not perform broad repository exploration.
Do not run tests, builds, linters, package installation, or other long-running commands.
The local checkout may differ from the supplied diff, so treat the diff as the source of truth.
Do not ask questions or wait for user input.";

const GH_NOT_INSTALLED: &str = "the GitHub CLI (gh) is not installed";
const GH_NOT_INSTALLED_URL: &str =
    "the GitHub CLI (gh) is not installed — install it from https://cli.github.com";

/// Which CLI tools are installed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct ToolAvailability {
    pub gh: bool,
    pub codex: bool,
}

/// A cached AI review. `duration` is in seconds, as Go returns it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct AiReviewResult {
    pub review: String,
    pub cost: f64,
    pub duration: f64,
    pub created_at: String,
}

impl AiReviewResult {
    pub fn parsed(&self) -> AiReview {
        AiReview::parse(&self.review)
    }
}

/// A cached AI summary. `duration` is in seconds.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct AiSummaryResult {
    pub summary: String,
    pub cost: f64,
    pub duration: f64,
    pub created_at: String,
}

/// A cached code tour. `duration` is in seconds.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CodeTourResult {
    pub tour: String,
    pub cost: f64,
    pub duration: f64,
    pub comment_node_id: String,
    pub created_at: String,
}

/// Progress of an AI task: Go's `{ai,description,title,tour,summary}:{started,result,error}`
/// events with the same payloads. Result durations are milliseconds, as Go emits them.
#[derive(Debug, Clone, PartialEq)]
pub enum AiEvent {
    ReviewStarted {
        pr_number: i64,
    },
    ReviewResult {
        review: String,
        cost: f64,
        duration_ms: i64,
        created_at: String,
    },
    ReviewError {
        error: String,
    },
    DescriptionStarted {
        pr_number: i64,
    },
    DescriptionResult {
        description: String,
        cost: f64,
        duration_ms: i64,
    },
    DescriptionError {
        error: String,
    },
    TitleStarted {
        pr_number: i64,
    },
    TitleResult {
        title: String,
    },
    TitleError {
        error: String,
    },
    TourStarted {
        pr_number: i64,
    },
    TourResult {
        tour: String,
        cost: f64,
        duration_ms: i64,
        comment_node_id: String,
        created_at: String,
    },
    TourError {
        error: String,
    },
    SummaryStarted {
        pr_number: i64,
    },
    SummaryResult {
        summary: String,
        cost: f64,
        duration_ms: i64,
        created_at: String,
    },
    SummaryError {
        error: String,
    },
}

impl AiEvent {
    /// The Go event name, e.g. `ai:started`.
    pub fn name(&self) -> &'static str {
        match self {
            AiEvent::ReviewStarted { .. } => "ai:started",
            AiEvent::ReviewResult { .. } => "ai:result",
            AiEvent::ReviewError { .. } => "ai:error",
            AiEvent::DescriptionStarted { .. } => "description:started",
            AiEvent::DescriptionResult { .. } => "description:result",
            AiEvent::DescriptionError { .. } => "description:error",
            AiEvent::TitleStarted { .. } => "title:started",
            AiEvent::TitleResult { .. } => "title:result",
            AiEvent::TitleError { .. } => "title:error",
            AiEvent::TourStarted { .. } => "tour:started",
            AiEvent::TourResult { .. } => "tour:result",
            AiEvent::TourError { .. } => "tour:error",
            AiEvent::SummaryStarted { .. } => "summary:started",
            AiEvent::SummaryResult { .. } => "summary:result",
            AiEvent::SummaryError { .. } => "summary:error",
        }
    }
}

/// Local checkout, terminal and AI task actions (Go's `WorkspaceService`).
pub struct WorkspaceService {
    db: Arc<Db>,
    review: TaskSlot,
    description: TaskSlot,
    title: TaskSlot,
    tour: TaskSlot,
    summary: TaskSlot,
}

impl WorkspaceService {
    pub fn new(db: Arc<Db>) -> Self {
        Self {
            db,
            review: TaskSlot::default(),
            description: TaskSlot::default(),
            title: TaskSlot::default(),
            tour: TaskSlot::default(),
            summary: TaskSlot::default(),
        }
    }

    /// Which CLI tools (gh, codex) are installed.
    pub fn check_tool_availability(&self) -> ToolAvailability {
        ToolAvailability {
            gh: gitutil::is_gh_installed(),
            codex: gitutil::is_codex_installed(),
        }
    }

    /// The tracked local clone of `owner/name`.
    fn tracked_repo(&self, owner: &str, name: &str) -> Result<TrackedRepo> {
        match self.db.get_tracked_repo_by_owner_name(owner, name) {
            Ok(Some(repo)) => Ok(repo),
            _ => Err(other(format!(
                "repository {owner}/{name} is not tracked locally"
            ))),
        }
    }

    /// Go's checks before starting an AI task: gh, codex, then the tracked repo.
    fn ai_preflight(&self, owner: &str, name: &str, gh_message: &str) -> Result<TrackedRepo> {
        if !gitutil::is_gh_installed() {
            return Err(other(gh_message));
        }
        if !gitutil::is_codex_installed() {
            return Err(other(format!(
                "the Codex CLI is not installed — install it from {CODEX_INSTALL_URL}"
            )));
        }
        self.tracked_repo(owner, name)
    }

    /// A setting's value, or `default` when unset, blank or unreadable.
    fn prompt_setting(&self, key: &str, default: &str) -> String {
        match self.db.get_setting(key) {
            Ok(Some(p)) if !p.trim().is_empty() => p,
            _ => default.to_string(),
        }
    }
}

/// Environment overrides that authenticate `gh` with the stored PAT, so it works when
/// `gh auth` is not configured (apps launched from Finder or Spotlight).
fn gh_env(db: &Db) -> Vec<(String, String)> {
    match db.get_setting("github_token") {
        Ok(Some(token)) if !token.is_empty() => vec![("GH_TOKEN".to_string(), token)],
        _ => Vec::new(),
    }
}

/// `ai_review_timeout_minutes` clamped to [1, 60], defaulting to five minutes.
fn ai_review_timeout(db: &Db) -> Duration {
    crate::services::SettingsService::new(db).ai_review_timeout()
}

/// `gh pr diff <n> --repo owner/name` in the checkout, with Go's error messages.
fn fetch_diff(
    ctx: &TaskCtx,
    db: &Db,
    repo_dir: &str,
    owner: &str,
    name: &str,
    pr_number: i64,
) -> std::result::Result<Vec<u8>, String> {
    let mut cmd = Command::new("gh");
    cmd.args([
        "pr",
        "diff",
        &pr_number.to_string(),
        "--repo",
        &format!("{owner}/{name}"),
    ])
    .current_dir(repo_dir)
    .envs(gh_env(db));

    let out = process::run(ctx, cmd, None, true).map_err(|e| {
        let stderr = String::from_utf8_lossy(e.stderr()).trim().to_string();
        if stderr.is_empty() {
            format!("failed to get PR diff: {}", e.go_string())
        } else {
            format!("failed to get PR diff: {stderr}")
        }
    })?;
    if out.stdout.trim_ascii().is_empty() {
        return Err("PR diff is empty".to_string());
    }
    Ok(out.stdout)
}

/// What one Codex run asks for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CodexRequest {
    pub prompt: String,
    pub user_message: &'static str,
    /// JSON Schema for the final response, passed with `--output-schema`.
    pub output_schema: Option<&'static str>,
}

/// Arguments to `codex`. The model and reasoning effort are explicit so user-level Codex
/// configuration cannot change Review Deck's behavior; the developer instructions keep
/// the run to diff analysis.
pub(crate) fn codex_args(
    repo_dir: &str,
    output_path: &str,
    schema_path: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "exec",
        "--ephemeral",
        "--sandbox",
        "read-only",
        "--color",
        "never",
        "--model",
        CODEX_MODEL,
        "--config",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    args.push(format!(
        "model_reasoning_effort={}",
        go_quote(CODEX_REASONING_EFFORT)
    ));
    args.push("--config".into());
    args.push(format!(
        "developer_instructions={}",
        go_quote(CODEX_TASK_INSTRUCTIONS)
    ));
    args.push("--output-last-message".into());
    args.push(output_path.into());
    if let Some(schema) = schema_path {
        args.push("--output-schema".into());
        args.push(schema.into());
    }
    args.push("--cd".into());
    args.push(repo_dir.into());
    args.push("-".into());
    args
}

/// The prompt Codex reads on stdin.
pub(crate) fn codex_input(prompt: &str, user_message: &str, diff: &[u8]) -> Vec<u8> {
    let mut input = format!("{prompt}\n\n{user_message}\n\nPull request diff:\n\n").into_bytes();
    input.extend_from_slice(diff);
    input
}

/// A successful Codex run.
struct CodexOutput {
    text: String,
    /// Codex reports no cost; always zero, as in Go.
    cost: f64,
    duration_ms: i64,
}

/// Run Codex non-interactively with the prompt and diff on stdin, reading the final
/// message from a temp file.
fn run_codex(
    ctx: &TaskCtx,
    repo_dir: &str,
    diff: &[u8],
    req: &CodexRequest,
) -> std::result::Result<CodexOutput, String> {
    let output = TempFile::create("review-deck-codex-", ".txt", b"")
        .map_err(|e| format!("create Codex output file: {e}"))?;
    let schema = match req.output_schema {
        Some(s) => Some(
            TempFile::create("review-deck-codex-schema-", ".json", s.as_bytes())
                .map_err(|e| format!("create Codex schema file: {e}"))?,
        ),
        None => None,
    };

    let args = codex_args(
        repo_dir,
        &output.path.to_string_lossy(),
        schema.as_ref().map(|s| s.path.to_string_lossy()).as_deref(),
    );
    let mut cmd = Command::new("codex");
    cmd.args(&args).current_dir(repo_dir);

    let started = Instant::now();
    let result = process::run(
        ctx,
        cmd,
        Some(codex_input(&req.prompt, req.user_message, diff)),
        false,
    );
    let duration_ms = started.elapsed().as_millis() as i64;

    if let Err(e) = result {
        match ctx.err() {
            Some(CtxErr::DeadlineExceeded) => return Err("Codex timed out".into()),
            Some(CtxErr::Canceled) => return Err("cancelled".into()),
            None => {}
        }
        let mut msg = String::from_utf8_lossy(e.stderr()).trim().to_string();
        if msg.len() > 1500 {
            let mut cut = msg.len() - 1500;
            while !msg.is_char_boundary(cut) {
                cut += 1;
            }
            msg = format!("...{}", &msg[cut..]);
        }
        if msg.is_empty() {
            msg = match &e {
                RunError::Ctx(c) => c.message().to_string(),
                other => other.go_string(),
            };
        }
        return Err(format!("Codex CLI failed: {msg}"));
    }

    let text = std::fs::read(&output.path).map_err(|e| format!("read Codex response: {e}"))?;
    let text = String::from_utf8_lossy(&text).trim().to_string();
    if text.is_empty() {
        return Err("Codex CLI returned an empty response".into());
    }
    Ok(CodexOutput {
        text,
        cost: 0.0,
        duration_ms,
    })
}

/// A file in the temp dir removed on drop, like Go's `os.CreateTemp` + `defer os.Remove`.
struct TempFile {
    path: PathBuf,
}

impl TempFile {
    fn create(prefix: &str, suffix: &str, contents: &[u8]) -> std::io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir();
        loop {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = Utc::now().timestamp_subsec_nanos();
            let path = dir.join(format!(
                "{prefix}{}{nanos:09}{n}{suffix}",
                std::process::id()
            ));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(mut f) => {
                    std::io::Write::write_all(&mut f, contents)?;
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    #[cfg(test)]
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Go's `strconv.Quote` (`%q`) for the strings Review Deck passes; the result is also a
/// valid TOML basic string.
pub(crate) fn go_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{7}' => out.push_str("\\a"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\u{b}' => out.push_str("\\v"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The first valid JSON object in `text`: the whole text, a fenced block, or the
/// outermost `{...}`. Empty when none is found.
pub(crate) fn extract_json(text: &str) -> String {
    let text = text.trim();
    let valid = |s: &str| serde_json::from_str::<serde_json::Value>(s).is_ok();
    if valid(text) {
        return text.to_string();
    }

    if let Some(start) = text.find("```") {
        let mut inner = &text[start + 3..];
        if let Some(nl) = inner.find('\n') {
            inner = &inner[nl + 1..];
        }
        if let Some(end) = inner.rfind("```") {
            let inner = inner[..end].trim();
            if valid(inner) {
                return inner.to_string();
            }
        }
    }

    if let Some(start) = text.find('{') {
        let bytes = text.as_bytes();
        let (mut depth, mut in_string, mut escaped) = (0i32, false, false);
        for (i, &ch) in bytes.iter().enumerate().skip(start) {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == b'\\' && in_string {
                escaped = true;
                continue;
            }
            if ch == b'"' {
                in_string = !in_string;
                continue;
            }
            if in_string {
                continue;
            }
            if ch == b'{' {
                depth += 1;
            } else if ch == b'}' {
                depth -= 1;
                if depth == 0 {
                    let candidate = &text[start..=i];
                    if valid(candidate) {
                        return candidate.to_string();
                    }
                    break;
                }
            }
        }
    }
    String::new()
}

/// Go's `t.Format(time.RFC3339)` for a UTC time.
fn rfc3339(t: &DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn now_rfc3339() -> String {
    rfc3339(&Utc::now())
}

fn other(msg: impl Into<String>) -> Error {
    Error::Other(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_quote_matches_strconv_quote() {
        assert_eq!(go_quote("high"), r#""high""#);
        assert_eq!(go_quote("a\"b\\c\nd\te\u{1}"), r#""a\"b\\c\nd\te\x01""#);
    }

    #[test]
    fn codex_instructions_quote_as_one_line() {
        let q = go_quote(CODEX_TASK_INSTRUCTIONS);
        assert!(!q.contains('\n'));
        assert!(q.starts_with("\"You are running inside Review Deck"));
        assert!(q.contains("diff.\\nComplete the requested"));
    }

    #[test]
    fn codex_args_for_every_task() {
        let base = |schema: Option<&str>| {
            let mut v: Vec<String> = [
                "exec",
                "--ephemeral",
                "--sandbox",
                "read-only",
                "--color",
                "never",
                "--model",
                "gpt-5.6-sol",
                "--config",
                "model_reasoning_effort=\"high\"",
                "--config",
            ]
            .map(String::from)
            .to_vec();
            v.push(format!(
                "developer_instructions={}",
                go_quote(CODEX_TASK_INSTRUCTIONS)
            ));
            v.extend(["--output-last-message", "/tmp/out.txt"].map(String::from));
            if let Some(s) = schema {
                v.extend(["--output-schema", s].map(String::from));
            }
            v.extend(["--cd", "/repo", "-"].map(String::from));
            v
        };
        let requests = [
            ("review", review::review_request(None), true),
            (
                "description",
                description::description_request("p".into()),
                false,
            ),
            ("title", title::title_request("p".into()), false),
            ("tour", tour::tour_request(), false),
            ("summary", summary::summary_request(), false),
        ];
        for (kind, req, structured) in requests {
            assert_eq!(req.output_schema.is_some(), structured, "{kind}");
            let schema_path = req.output_schema.map(|_| "/tmp/schema.json");
            assert_eq!(
                codex_args("/repo", "/tmp/out.txt", schema_path),
                base(schema_path),
                "{kind}"
            );
        }
    }

    #[test]
    fn codex_input_layout() {
        let req = summary::summary_request();
        let input = codex_input(&req.prompt, req.user_message, b"diff --git a b\n");
        assert_eq!(
            String::from_utf8(input).unwrap(),
            format!(
                "{}\n\nWrite a brief TL;DR summary of this pull request diff:\n\nPull request diff:\n\ndiff --git a b\n",
                summary::DEFAULT_SUMMARY_PROMPT
            )
        );
    }

    #[test]
    fn extract_json_cases() {
        assert_eq!(extract_json(r#" {"a":1} "#), r#"{"a":1}"#);
        assert_eq!(
            extract_json("Here:\n```json\n{\"a\": [1]}\n```\nDone"),
            "{\"a\": [1]}"
        );
        assert_eq!(
            extract_json(r#"Sure! {"a":"}{\"x"} trailing"#),
            r#"{"a":"}{\"x"}"#
        );
        assert_eq!(extract_json("no json"), "");
        assert_eq!(extract_json("{ broken"), "");
    }

    #[test]
    fn temp_file_is_removed_on_drop() {
        let f = TempFile::create("review-deck-test-", ".json", b"{}").unwrap();
        let p = f.path().to_path_buf();
        assert_eq!(std::fs::read(&p).unwrap(), b"{}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        drop(f);
        assert!(!p.exists());
    }

    #[test]
    fn review_timeout_setting() {
        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        assert_eq!(ai_review_timeout(&db), Duration::from_secs(300));
        for (v, want) in [
            ("12", 12),
            ("0", 5),
            ("-3", 5),
            ("abc", 5),
            ("", 5),
            ("999", 60),
        ] {
            db.set_setting("ai_review_timeout_minutes", v).unwrap();
            assert_eq!(
                ai_review_timeout(&db),
                Duration::from_secs(want * 60),
                "{v}"
            );
        }
    }

    #[test]
    fn rfc3339_has_second_precision() {
        let t = DateTime::parse_from_rfc3339("2026-12-03T09:17:10.123Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(rfc3339(&t), "2026-12-03T09:17:10Z");
    }

    #[test]
    fn event_names() {
        assert_eq!(AiEvent::ReviewStarted { pr_number: 1 }.name(), "ai:started");
        assert_eq!(
            AiEvent::TourError {
                error: String::new()
            }
            .name(),
            "tour:error"
        );
        assert_eq!(
            AiEvent::SummaryResult {
                summary: String::new(),
                cost: 0.0,
                duration_ms: 0,
                created_at: String::new()
            }
            .name(),
            "summary:result"
        );
    }
}
