//! Local Git repositories and CLI tools: port of Go's `internal/gitutil`.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// The GitHub owner and repo name parsed from a Git remote URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    pub owner: String,
    pub repo: String,
    #[serde(rename = "remoteURL")]
    pub remote_url: String,
}

/// Run `git remote get-url origin` in `repo_path` and parse the owner and repo name.
pub fn get_remote_info(repo_path: &str) -> Result<RepoInfo> {
    let abs = abs_path(repo_path)?;
    let out = Command::new("git")
        .arg("-C")
        .arg(&abs)
        .args(["remote", "get-url", "origin"])
        .output();
    let out = match out {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            return Err(other(format!(
                "not a git repository or no origin remote: {}",
                exit_status_string(o.status)
            )));
        }
        Err(e) => {
            return Err(other(format!(
                "not a git repository or no origin remote: {}",
                spawn_error_string("git", &e)
            )));
        }
    };

    let remote_url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if remote_url.is_empty() {
        return Err(other("empty remote URL"));
    }
    let (owner, repo) = parse_remote_url(&remote_url)?;
    Ok(RepoInfo {
        owner,
        repo,
        remote_url,
    })
}

/// Extract owner/repo from an HTTPS or SSH Git remote URL, like Go's `parseRemoteURL`:
/// `https://github.com/owner/repo(.git)`, `git@github.com:owner/repo.git`,
/// `ssh://git@github.com/owner/repo.git`, on any host.
pub fn parse_remote_url(raw: &str) -> Result<(String, String)> {
    if raw.starts_with("https://") || raw.starts_with("http://") {
        let path = url_path(raw).map_err(|e| other(format!("parse URL: {e}")))?;
        return extract_from_path(&path);
    }
    if let Some(path) = ssh_path(raw) {
        return extract_from_path(&format!("/{path}"));
    }
    Err(other(format!("unrecognized remote URL format: {raw}")))
}

/// The decoded path of an `http(s)://` URL, like Go's `url.Parse(raw).Path`.
fn url_path(raw: &str) -> std::result::Result<String, String> {
    let rest = &raw[raw.find("://").map_or(0, |i| i + 3)..];
    // Fragment, then query, then authority.
    let rest = rest.split('#').next().unwrap_or_default();
    let rest = rest.split('?').next().unwrap_or_default();
    let path = rest.find('/').map_or("", |i| &rest[i..]);
    percent_decode(path).map_err(|e| format!("parse {raw:?}: {e}"))
}

/// Decode `%XX` escapes; Go rejects malformed escapes with an error.
fn percent_decode(s: &str) -> std::result::Result<String, String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            match hex {
                Some(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                None => {
                    let end = (i + 3).min(bytes.len());
                    return Err(format!(
                        "invalid URL escape {:?}",
                        String::from_utf8_lossy(&bytes[i..end])
                    ));
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The path group of Go's `^(?:ssh://)?(?:[^@]+@)?([^:/]+)[:/](.+?)(?:\.git)?/?$`,
/// trying the optional groups in the regex's leftmost-first order.
fn ssh_path(raw: &str) -> Option<String> {
    let prefixes: &[&str] = if raw.starts_with("ssh://") {
        &["ssh://", ""]
    } else {
        &[""]
    };
    for prefix in prefixes {
        let s = &raw[prefix.len()..];
        let mut starts = Vec::with_capacity(2);
        // `[^@]+@` needs at least one character before the first '@'.
        if let Some(at) = s.find('@').filter(|&at| at > 0) {
            starts.push(at + 1);
        }
        starts.push(0);
        for start in starts {
            if let Some(path) = ssh_host_and_path(&s[start..]) {
                return Some(path);
            }
        }
    }
    None
}

/// `([^:/]+)[:/](.+?)(?:\.git)?/?$` anchored at the start of `s`.
fn ssh_host_and_path(s: &str) -> Option<String> {
    let host_len = s.find([':', '/']).unwrap_or(s.len());
    if host_len == 0 || host_len == s.len() {
        return None;
    }
    let rest = &s[host_len + 1..];
    // `.` does not match a newline, and nor does the optional suffix.
    if rest.is_empty() || rest.contains('\n') {
        return None;
    }
    // The lazy group takes the shortest non-empty prefix whose remainder the suffix matches.
    for suffix in [".git/", ".git", "/"] {
        if let Some(path) = rest.strip_suffix(suffix).filter(|p| !p.is_empty()) {
            return Some(path.to_string());
        }
    }
    Some(rest.to_string())
}

/// Parse `/owner/repo.git` or `/owner/repo` into owner and repo, like Go's `extractFromPath`.
pub fn extract_from_path(path: &str) -> Result<(String, String)> {
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);

    let parts: Vec<&str> = path.splitn(3, '/').collect();
    if parts.len() < 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(other(format!(
            "cannot extract owner/repo from path: {path}"
        )));
    }
    Ok((parts[0].to_string(), parts[1].to_string()))
}

/// Whether `path` is inside a Git repository.
pub fn is_git_repo(path: &str) -> bool {
    Command::new("git")
        .args(["-C", path, "rev-parse", "--git-dir"])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Run `gh pr checkout <number>` in `repo_path` and return its trimmed combined output.
///
/// `env` is layered over the inherited environment; Go passes `os.Environ()` plus
/// `GH_TOKEN`, which is the same thing.
pub fn checkout_pr(repo_path: &str, pr_number: i64, env: &[(String, String)]) -> Result<String> {
    let abs = abs_path(repo_path)?;
    let mut cmd = Command::new("gh");
    cmd.args(["pr", "checkout", &pr_number.to_string()])
        .current_dir(&abs)
        .envs(env.iter().map(|(k, v)| (k, v)));

    let out = combined_output(&mut cmd)
        .map_err(|e| other(format!("gh pr checkout: {}", spawn_error_string("gh", &e))))?;
    let output = String::from_utf8_lossy(&out.1).trim().to_string();
    if !out.0.success() {
        if !output.is_empty() {
            return Err(other(output));
        }
        return Err(other(format!(
            "gh pr checkout: {}",
            exit_status_string(out.0)
        )));
    }
    Ok(output)
}

/// The currently checked-out branch of `repo_path`.
pub fn get_current_branch(repo_path: &str) -> Result<String> {
    let abs = abs_path(repo_path)?;
    let out = git_output(&abs, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map_err(|e| other(format!("get current branch: {e}")))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// Whether the working tree of `repo_path` has uncommitted changes.
pub fn has_uncommitted_changes(repo_path: &str) -> Result<bool> {
    let abs = abs_path(repo_path)?;
    let out = git_output(&abs, &["status", "--porcelain"])
        .map_err(|e| other(format!("git status: {e}")))?;
    Ok(!String::from_utf8_lossy(&out).trim().is_empty())
}

/// Whether the `gh` CLI is on the PATH.
pub fn is_gh_installed() -> bool {
    look_path("gh").is_some()
}

/// Whether the `codex` CLI is on the PATH.
pub fn is_codex_installed() -> bool {
    look_path("codex").is_some()
}

/// Open a terminal window at `dir`: iTerm2 if installed, otherwise Terminal.app.
pub fn open_terminal(dir: &str) -> Result<()> {
    let abs = abs_path(dir)?;
    if std::fs::metadata(&abs).is_err() {
        return Err(other(format!(
            "directory does not exist: {}",
            abs.display()
        )));
    }
    let abs = abs.to_string_lossy();
    if Path::new("/Applications/iTerm.app").exists() {
        open_iterm2(&abs)
    } else {
        open_terminal_app(&abs)
    }
}

/// The AppleScript that opens an iTerm2 window at `dir`. iTerm2 is addressed by bundle ID:
/// `application "iTerm2"` (Go's form) fails to compile its terms on current installs
/// ("A class name can't go after this identifier", -2740). The path is single-quoted for
/// the shell, then the command is escaped as an AppleScript string literal (`\` and
/// `"`); Go skipped the second step, which broke paths with `'`, `"` or `\`.
pub(crate) fn iterm2_script(dir: &str) -> String {
    let shell_quoted = dir.replace('\'', "'\\''");
    let command = format!("cd '{shell_quoted}' && exec $SHELL");
    let literal = command.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        r#"tell application id "com.googlecode.iterm2" to create window with default profile command "{literal}""#
    )
}

fn open_iterm2(dir: &str) -> Result<()> {
    let mut cmd = Command::new("osascript");
    cmd.arg("-e").arg(iterm2_script(dir));
    run_combined(&mut cmd, "osascript", "open iTerm2")
}

fn open_terminal_app(dir: &str) -> Result<()> {
    let mut cmd = Command::new("open");
    cmd.args(["-a", "Terminal", dir]);
    run_combined(&mut cmd, "open", "open Terminal")
}

/// Run `cmd`, failing with Go's `"<what>: <err>: <output>"`.
fn run_combined(cmd: &mut Command, program: &str, what: &str) -> Result<()> {
    match combined_output(cmd) {
        Ok((status, _)) if status.success() => Ok(()),
        Ok((status, out)) => Err(other(format!(
            "{what}: {}: {}",
            exit_status_string(status),
            String::from_utf8_lossy(&out).trim()
        ))),
        Err(e) => Err(other(format!(
            "{what}: {}: ",
            spawn_error_string(program, &e)
        ))),
    }
}

/// `git -C <dir> <args>` stdout, or Go's `exec.Cmd.Output` error text.
fn git_output(dir: &Path, args: &[&str]) -> std::result::Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| spawn_error_string("git", &e))?;
    if !out.status.success() {
        return Err(exit_status_string(out.status));
    }
    Ok(out.stdout)
}

/// Stdout and stderr interleaved into one buffer, like Go's `CombinedOutput`.
fn combined_output(cmd: &mut Command) -> io::Result<(ExitStatus, Vec<u8>)> {
    let (mut reader, writer) = io::pipe()?;
    let writer2 = writer.try_clone()?;
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(writer)
        .stderr(writer2)
        .spawn()?;
    // Drop our copies of the write end (held by `cmd`) so the read ends at child exit.
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut out = Vec::new();
    io::Read::read_to_end(&mut reader, &mut out)?;
    let status = child.wait()?;
    Ok((status, out))
}

/// `filepath.Abs`.
pub(crate) fn abs_path(path: &str) -> Result<PathBuf> {
    std::path::absolute(path).map_err(|e| other(format!("resolve path: {e}")))
}

/// Go's `exec.LookPath`: the first executable `name` on PATH. Go refuses a match found
/// through a relative PATH entry (`ErrDot`), so that counts as not found.
pub(crate) fn look_path(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        let p = PathBuf::from(name);
        return is_executable(&p).then_some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let dir = if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir
        };
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return candidate.is_absolute().then_some(candidate);
        }
    }
    None
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| !m.is_dir() && m.permissions().mode() & 0o111 != 0)
}

/// Go's `ProcessState.String()` for a failed command: `exit status 1`, `signal: killed`.
pub(crate) fn exit_status_string(status: ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    if let Some(code) = status.code() {
        return format!("exit status {code}");
    }
    match status.signal() {
        Some(sig) => format!("signal: {}", signal_name(sig)),
        None => status.to_string(),
    }
}

fn signal_name(sig: i32) -> String {
    match sig {
        1 => "hangup".into(),
        2 => "interrupt".into(),
        3 => "quit".into(),
        6 => "abort trap".into(),
        9 => "killed".into(),
        11 => "segmentation fault".into(),
        13 => "broken pipe".into(),
        15 => "terminated".into(),
        n => format!("signal {n}"),
    }
}

/// Go's error text when a command cannot start.
pub(crate) fn spawn_error_string(program: impl AsRef<OsStr>, e: &io::Error) -> String {
    let program = program.as_ref().to_string_lossy();
    if e.kind() == io::ErrorKind::NotFound {
        format!("exec: {program:?}: executable file not found in $PATH")
    } else {
        format!("exec: {program:?}: {e}")
    }
}

pub(crate) fn other(msg: impl Into<String>) -> Error {
    Error::Other(msg.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> std::result::Result<(String, String), String> {
        parse_remote_url(raw).map_err(|e| e.to_string())
    }

    fn ok(owner: &str, repo: &str) -> std::result::Result<(String, String), String> {
        Ok((owner.to_string(), repo.to_string()))
    }

    #[test]
    fn parse_remote_url_cases() {
        let cases = [
            ("https://github.com/owner/repo.git", ok("owner", "repo")),
            ("https://github.com/owner/repo", ok("owner", "repo")),
            ("https://github.com/owner/repo/", ok("owner", "repo")),
            ("http://github.com/owner/repo.git", ok("owner", "repo")),
            ("https://user:tok@github.com/owner/repo.git", ok("owner", "repo")),
            ("https://github.com/owner/repo/pulls?x=1#y", ok("owner", "repo")),
            ("https://github.com/my%20org/repo", ok("my org", "repo")),
            ("git@github.com:owner/repo.git", ok("owner", "repo")),
            ("git@github.com:owner/repo", ok("owner", "repo")),
            ("git@github.com:owner/repo.git/", ok("owner", "repo")),
            ("ssh://git@github.com/owner/repo.git", ok("owner", "repo")),
            ("ssh://git@github.com:22/owner/repo.git", ok("22", "owner")),
            ("github.com:owner/repo", ok("owner", "repo")),
            // Enterprise hosts parse the same way.
            ("git@github.example.com:org/svc.git", ok("org", "svc")),
            ("https://github.example.com/org/svc.git", ok("org", "svc")),
            ("ssh://git@ghe.corp.internal/org/svc", ok("org", "svc")),
            (
                "https://github.com/owner",
                Err("cannot extract owner/repo from path: owner".into()),
            ),
            (
                "https://github.com/owner/repo%zz",
                Err(
                    "parse URL: parse \"https://github.com/owner/repo%zz\": invalid URL escape \"%zz\""
                        .into(),
                ),
            ),
            (
                "git@github.com:owner",
                Err("cannot extract owner/repo from path: owner".into()),
            ),
            (
                "not a url",
                Err("unrecognized remote URL format: not a url".into()),
            ),
            ("", Err("unrecognized remote URL format: ".into())),
        ];
        for (raw, want) in cases {
            assert_eq!(parse(raw), want, "{raw}");
        }
    }

    #[test]
    fn extract_from_path_trims_once() {
        assert_eq!(
            extract_from_path("/o/r.git").unwrap(),
            ("o".into(), "r".into())
        );
        assert_eq!(
            extract_from_path("o/r/extra/more").unwrap(),
            ("o".into(), "r".into())
        );
        assert!(extract_from_path("/").is_err());
        assert!(extract_from_path("//r").is_err());
    }

    #[test]
    fn iterm2_script_escapes_quotes() {
        assert_eq!(
            iterm2_script("/tmp/plain"),
            r#"tell application id "com.googlecode.iterm2" to create window with default profile command "cd '/tmp/plain' && exec $SHELL""#
        );
        assert_eq!(
            iterm2_script(r#"/tmp/it's "q" \b"#),
            r#"tell application id "com.googlecode.iterm2" to create window with default profile command "cd '/tmp/it'\\''s \"q\" \\b' && exec $SHELL""#
        );
    }

    /// The whole script compiles against the installed iTerm2's terms (without running).
    #[test]
    fn iterm2_script_compiles() {
        if look_path("osacompile").is_none() || !Path::new("/Applications/iTerm.app").exists() {
            return;
        }
        let out_dir = tempfile::tempdir().unwrap();
        let out = Command::new("osacompile")
            .arg("-o")
            .arg(out_dir.path().join("t.scpt"))
            .arg("-e")
            .arg(iterm2_script("/tmp"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// AppleScript decodes the literal back to the shell command, and the shell `cd`s
    /// into the exact path.
    #[test]
    fn iterm2_script_round_trips_through_osascript_and_sh() {
        if look_path("osascript").is_none() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(r#"it's "q" \b"#);
        std::fs::create_dir(&dir).unwrap();
        let script = iterm2_script(dir.to_str().unwrap());
        // Take the command literal out of the script and let AppleScript evaluate it.
        let literal = script.split_once("command ").map(|(_, rest)| rest).unwrap();
        let out = Command::new("osascript")
            .args(["-e", &format!("return {literal}")])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let command = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        let command = command.replace("exec $SHELL", "pwd -P");
        let out = Command::new("sh").args(["-c", &command]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim_end(),
            dir.canonicalize().unwrap().to_str().unwrap()
        );
    }

    #[test]
    fn exit_status_strings() {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            exit_status_string(ExitStatus::from_raw(1 << 8)),
            "exit status 1"
        );
        assert_eq!(
            exit_status_string(ExitStatus::from_raw(9)),
            "signal: killed"
        );
    }

    #[test]
    fn git_helpers_on_a_temp_repo() {
        if look_path("git").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        assert!(!is_git_repo(path));
        let st = Command::new("git")
            .args(["init", "-q", "-b", "main", path])
            .status()
            .unwrap();
        assert!(st.success());
        assert!(is_git_repo(path));
        assert!(!has_uncommitted_changes(path).unwrap());
        std::fs::write(dir.path().join("f"), "x").unwrap();
        assert!(has_uncommitted_changes(path).unwrap());
        // No commits yet: rev-parse --abbrev-ref HEAD fails.
        assert!(get_current_branch(path).is_err());
        assert!(get_remote_info(path).is_err());
    }
}
