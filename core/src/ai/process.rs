//! Cancellable child processes: the parts of Go's `context.WithTimeout` and
//! `exec.CommandContext` the AI tasks use.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use crate::gitutil::{exit_status_string, spawn_error_string};

/// Why a [`TaskCtx`] is done, like Go's `context.Canceled` and `DeadlineExceeded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtxErr {
    Canceled,
    DeadlineExceeded,
}

impl CtxErr {
    pub fn message(self) -> &'static str {
        match self {
            CtxErr::Canceled => "context canceled",
            CtxErr::DeadlineExceeded => "context deadline exceeded",
        }
    }
}

/// A cancellation token with a deadline. The first of cancel and deadline sticks.
#[derive(Debug, Clone)]
pub struct TaskCtx {
    inner: Arc<CtxInner>,
}

#[derive(Debug)]
struct CtxInner {
    deadline: Instant,
    err: OnceLock<CtxErr>,
}

impl TaskCtx {
    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            inner: Arc::new(CtxInner {
                deadline: Instant::now() + timeout,
                err: OnceLock::new(),
            }),
        }
    }

    pub fn cancel(&self) {
        let _ = self.inner.err.set(CtxErr::Canceled);
    }

    /// `ctx.Err()`.
    pub fn err(&self) -> Option<CtxErr> {
        if let Some(e) = self.inner.err.get() {
            return Some(*e);
        }
        if Instant::now() >= self.inner.deadline {
            return Some(*self.inner.err.get_or_init(|| CtxErr::DeadlineExceeded));
        }
        None
    }

    /// Whether `other` is a clone of this context.
    pub fn same(&self, other: &TaskCtx) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

/// One running task of a kind. Starting another cancels the previous one.
#[derive(Debug, Default)]
pub struct TaskSlot {
    current: Mutex<Option<TaskCtx>>,
}

impl TaskSlot {
    /// Cancel any running task and register a new one with `timeout`.
    pub fn start(&self, timeout: Duration) -> TaskCtx {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = cur.take() {
            old.cancel();
        }
        let ctx = TaskCtx::with_timeout(timeout);
        *cur = Some(ctx.clone());
        ctx
    }

    /// Cancel the running task, if any.
    pub fn cancel(&self) {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ctx) = cur.take() {
            ctx.cancel();
        }
    }
}

/// One running task per key (a PR's node ID): starting a key cancels only that key's
/// previous task, so tasks for different keys run side by side.
#[derive(Debug, Default)]
pub struct KeyedTaskSlots {
    current: Mutex<HashMap<String, TaskCtx>>,
}

impl KeyedTaskSlots {
    /// Cancel `key`'s running task, if any, and register a new one with `timeout`.
    pub fn start(&self, key: &str, timeout: Duration) -> TaskCtx {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let ctx = TaskCtx::with_timeout(timeout);
        if let Some(old) = cur.insert(key.to_string(), ctx.clone()) {
            old.cancel();
        }
        ctx
    }

    /// Cancel `key`'s running task, if any.
    pub fn cancel(&self, key: &str) {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ctx) = cur.remove(key) {
            ctx.cancel();
        }
    }

    /// Forget `ctx` once its task is done, unless a newer task replaced it.
    pub fn finish(&self, key: &str, ctx: &TaskCtx) {
        let mut cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if cur.get(key).is_some_and(|c| c.same(ctx)) {
            cur.remove(key);
        }
    }

    /// Whether `key` has a task that is not done.
    pub fn is_running(&self, key: &str) -> bool {
        let cur = self.current.lock().unwrap_or_else(|e| e.into_inner());
        cur.get(key).is_some_and(|c| c.err().is_none())
    }
}

/// A finished process.
#[derive(Debug)]
pub struct ProcOutput {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// How a cancellable run failed.
#[derive(Debug)]
pub enum RunError {
    /// The context was done before the process started.
    Ctx(CtxErr),
    /// The process could not start; Go's error text.
    Spawn(String),
    /// The process ran and failed (or was killed); stderr is captured.
    Exit(ProcOutput),
}

impl RunError {
    /// Go's `err.Error()` for this failure.
    pub fn go_string(&self) -> String {
        match self {
            RunError::Ctx(e) => e.message().to_string(),
            RunError::Spawn(s) => s.clone(),
            RunError::Exit(o) => exit_status_string(o.status),
        }
    }

    /// Stderr of a process that ran, like Go's `ExitError.Stderr`.
    pub fn stderr(&self) -> &[u8] {
        match self {
            RunError::Exit(o) => &o.stderr,
            _ => &[],
        }
    }
}

const POLL: Duration = Duration::from_millis(25);
/// How long to wait for the output pipes to close once the process has exited: a
/// descendant (backgrounded, or killed with the group but not yet reaped) may hold them.
const PIPE_GRACE: Duration = Duration::from_secs(2);

/// Run `cmd`, feeding `stdin`, capturing stdout if `capture_stdout` and always stderr.
/// When `ctx` is done the process's whole group is killed with SIGKILL (Go's
/// `CommandContext` kills only the process; Codex's tool commands would outlive it).
pub fn run(
    ctx: &TaskCtx,
    mut cmd: Command,
    stdin: Option<Vec<u8>>,
    capture_stdout: bool,
) -> Result<ProcOutput, RunError> {
    use std::os::unix::process::CommandExt;

    if let Some(e) = ctx.err() {
        return Err(RunError::Ctx(e));
    }
    let program = cmd.get_program().to_owned();
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(if capture_stdout {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stderr(Stdio::piped())
    // Its own process group, so cancelling reaches every descendant.
    .process_group(0);

    let mut child = cmd
        .spawn()
        .map_err(|e| RunError::Spawn(spawn_error_string(&program, &e)))?;

    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        thread::spawn(move || {
            // The child may exit without reading everything; Go ignores EPIPE here too.
            let _ = pipe.write_all(&input);
        });
    }
    let stdout_rx = child.stdout.take().map(read_all);
    let stderr_rx = child.stderr.take().map(read_all);

    let status = wait(ctx, &mut child).map_err(|e| RunError::Spawn(e.to_string()))?;
    let deadline = Instant::now() + PIPE_GRACE;
    let out = ProcOutput {
        status,
        stdout: collect(stdout_rx, deadline),
        stderr: collect(stderr_rx, deadline),
    };
    if out.status.success() {
        Ok(out)
    } else {
        Err(RunError::Exit(out))
    }
}

/// Wait for `child`, killing its process group when `ctx` is done or waiting fails.
fn wait(ctx: &TaskCtx, child: &mut Child) -> std::io::Result<ExitStatus> {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(e) => {
                kill_group(child);
                let _ = child.wait();
                return Err(e);
            }
        }
        if ctx.err().is_some() {
            kill_group(child);
            return child.wait();
        }
        thread::sleep(POLL);
    }
}

/// SIGKILL the process group `child` leads, falling back to the child alone.
fn kill_group(child: &mut Child) {
    let Ok(pgid) = libc::pid_t::try_from(child.id()) else {
        let _ = child.kill();
        return;
    };
    // SAFETY: kill(2) takes no pointers; the group is the unreaped child's own, created
    // by `process_group(0)` at spawn, so its ID cannot have been reused.
    if unsafe { libc::kill(-pgid, libc::SIGKILL) } != 0 {
        let _ = child.kill();
    }
}

/// Output read so far, and a signal when the pipe closes.
struct Reader {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

fn read_all(mut r: impl Read + Send + 'static) -> Reader {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, done) = mpsc::channel();
    let sink = Arc::clone(&buf);
    thread::spawn(move || {
        let mut chunk = [0u8; 64 * 1024];
        loop {
            match r.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => sink
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = tx.send(());
    });
    Reader { buf, done }
}

/// A reader's output once its pipe closes, or what it has read by `deadline`.
fn collect(reader: Option<Reader>, deadline: Instant) -> Vec<u8> {
    let Some(reader) = reader else {
        return Vec::new();
    };
    let _ = reader
        .done
        .recv_timeout(deadline.saturating_duration_since(Instant::now()));
    std::mem::take(&mut *reader.buf.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctx_first_reason_sticks() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(60));
        assert_eq!(ctx.err(), None);
        ctx.cancel();
        assert_eq!(ctx.err(), Some(CtxErr::Canceled));

        let ctx = TaskCtx::with_timeout(Duration::ZERO);
        assert_eq!(ctx.err(), Some(CtxErr::DeadlineExceeded));
        ctx.cancel();
        assert_eq!(ctx.err(), Some(CtxErr::DeadlineExceeded));
    }

    #[test]
    fn slot_start_cancels_previous() {
        let slot = TaskSlot::default();
        let a = slot.start(Duration::from_secs(60));
        let b = slot.start(Duration::from_secs(60));
        assert_eq!(a.err(), Some(CtxErr::Canceled));
        assert_eq!(b.err(), None);
        slot.cancel();
        assert_eq!(b.err(), Some(CtxErr::Canceled));
    }

    #[test]
    fn keyed_slots_cancel_only_their_own_key() {
        let slots = KeyedTaskSlots::default();
        let a = slots.start("A", Duration::from_secs(60));
        let b = slots.start("B", Duration::from_secs(60));
        assert_eq!(a.err(), None);
        let a2 = slots.start("A", Duration::from_secs(60));
        assert_eq!(a.err(), Some(CtxErr::Canceled));
        assert_eq!(b.err(), None);
        slots.finish("A", &a);
        assert!(slots.is_running("A"), "a stale finish keeps the newer task");
        slots.finish("A", &a2);
        assert!(!slots.is_running("A"));
        slots.cancel("B");
        assert_eq!(b.err(), Some(CtxErr::Canceled));
        assert!(!slots.is_running("B"));
    }

    #[test]
    fn run_captures_and_feeds_stdin() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(10));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "cat; echo err >&2"]);
        let out = run(&ctx, cmd, Some(b"hello".to_vec()), true).unwrap();
        assert_eq!(out.stdout, b"hello");
        assert_eq!(out.stderr, b"err\n");
    }

    #[test]
    fn run_reports_exit_and_stderr() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(10));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo bad >&2; exit 3"]);
        let err = run(&ctx, cmd, None, true).unwrap_err();
        assert_eq!(err.go_string(), "exit status 3");
        assert_eq!(err.stderr(), b"bad\n");
    }

    #[test]
    fn cancel_kills_the_process() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(60));
        let c2 = ctx.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            c2.cancel();
        });
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let started = Instant::now();
        let err = run(&ctx, cmd, None, true).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(err.go_string(), "signal: killed");
    }

    #[test]
    fn deadline_kills_the_process() {
        let ctx = TaskCtx::with_timeout(Duration::from_millis(100));
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let err = run(&ctx, cmd, None, false).unwrap_err();
        assert_eq!(err.go_string(), "signal: killed");
        assert_eq!(ctx.err(), Some(CtxErr::DeadlineExceeded));
    }

    #[test]
    fn cancel_kills_grandchildren() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let ctx = TaskCtx::with_timeout(Duration::from_secs(60));
        let c2 = ctx.clone();
        let pid_ready = pid_file.clone();
        let canceller = thread::spawn(move || {
            // Cancel only once the grandchild exists, so a loaded machine
            // cannot cancel before `sh` has started it.
            let deadline = Instant::now() + Duration::from_secs(10);
            while !pid_ready.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            thread::sleep(Duration::from_millis(50));
            c2.cancel();
            Instant::now()
        });
        // The grandchild inherits stderr; without a group kill it would hold the pipe.
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("sleep 30 & echo $! > {}; wait", pid_file.display()));
        let err = run(&ctx, cmd, None, true).unwrap_err();
        let returned_at = Instant::now();
        let cancelled_at = canceller.join().unwrap();
        assert_eq!(err.go_string(), "signal: killed");

        let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // Returning promptly after cancel shows the pipe was not held open.
        let after_cancel = returned_at.saturating_duration_since(cancelled_at);
        assert!(
            after_cancel < PIPE_GRACE,
            "returned {after_cancel:?} after cancel"
        );
        // The grandchild is gone (or a zombie awaiting init) shortly after.
        let gone = (0..200).any(|_| {
            thread::sleep(Duration::from_millis(25));
            // SAFETY: signal 0 only checks for existence.
            let exists = unsafe { libc::kill(pid, 0) } == 0;
            !exists || is_zombie(pid)
        });
        assert!(gone, "grandchild {pid} survived");
    }

    fn is_zombie(pid: libc::pid_t) -> bool {
        Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().starts_with('Z'))
    }

    #[test]
    fn normal_exit_does_not_wait_on_background_holders() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(60));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo out; sleep 4 &"]);
        let started = Instant::now();
        let out = run(&ctx, cmd, None, true).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        // The background sleep keeps the pipe open; output read before the grace is kept.
        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!(out.stdout, b"out\n");
    }

    #[test]
    fn done_ctx_does_not_start() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(60));
        ctx.cancel();
        let err = run(&ctx, Command::new("true"), None, false).unwrap_err();
        assert_eq!(err.go_string(), "context canceled");
    }

    #[test]
    fn missing_program() {
        let ctx = TaskCtx::with_timeout(Duration::from_secs(60));
        let err = run(
            &ctx,
            Command::new("definitely-not-a-binary-xyz"),
            None,
            false,
        )
        .unwrap_err();
        assert_eq!(
            err.go_string(),
            "exec: \"definitely-not-a-binary-xyz\": executable file not found in $PATH"
        );
    }
}
