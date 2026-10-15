//! Subprocess runner with timeout, cancellation and bounded output capture.
//! NOTE: ordinary Windows subprocesses are not sandboxed; they run with the user's rights.

use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

const MAX_CAPTURE: usize = 2 * 1024 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Default)]
pub struct ProcOutcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
    pub spawn_error: Option<String>,
    pub duration_ms: u128,
}

impl ProcOutcome {
    pub fn success(&self) -> bool {
        self.spawn_error.is_none() && !self.timed_out && !self.cancelled && self.exit_code == Some(0)
    }
}

pub fn command(program: &Path) -> tokio::process::Command {
    #[allow(unused_mut)]
    let mut c = tokio::process::Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut r: R) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    while let Ok(n) = r.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        if buf.len() < MAX_CAPTURE {
            buf.extend_from_slice(&chunk[..n.min(MAX_CAPTURE - buf.len())]);
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
        #[cfg(not(windows))]
        let _ = std::process::Command::new("kill").args(["-9", &pid.to_string()]).output();
    }
}

pub async fn run(
    program: &Path,
    args: &[String],
    cwd: &Path,
    stdin_text: Option<&str>,
    timeout: Duration,
    cancel: Option<Arc<Notify>>,
) -> ProcOutcome {
    let start = Instant::now();
    let mut cmd = command(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(if stdin_text.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return ProcOutcome {
                spawn_error: Some(format!("failed to start {}: {e}", program.display())),
                ..Default::default()
            }
        }
    };
    let pid = child.id();
    if let (Some(text), Some(mut sin)) = (stdin_text, child.stdin.take()) {
        let text = text.to_string();
        tokio::spawn(async move {
            let _ = sin.write_all(text.as_bytes()).await;
            let _ = sin.shutdown().await;
        });
    }
    let out = tokio::spawn(read_capped(child.stdout.take().unwrap()));
    let err = tokio::spawn(read_capped(child.stderr.take().unwrap()));
    let cancel = cancel.unwrap_or_else(|| Arc::new(Notify::new()));

    let mut o = ProcOutcome::default();
    tokio::select! {
        status = child.wait() => { o.exit_code = status.ok().and_then(|s| s.code()); }
        _ = tokio::time::sleep(timeout) => { o.timed_out = true; kill_tree(pid); let _ = child.kill().await; }
        _ = cancel.notified() => { o.cancelled = true; kill_tree(pid); let _ = child.kill().await; }
    }
    o.stdout = out.await.unwrap_or_default();
    o.stderr = err.await.unwrap_or_default();
    o.duration_ms = start.elapsed().as_millis();
    o
}

/// Last `n` characters, for compact storage in the DB.
pub fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        s.to_string()
    } else {
        format!("…{}", s.chars().skip(count - n).collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd_exe() -> std::path::PathBuf {
        std::path::PathBuf::from(if cfg!(windows) { "cmd" } else { "sh" })
    }
    fn script(s: &str) -> Vec<String> {
        if cfg!(windows) { vec!["/C".into(), s.into()] } else { vec!["-c".into(), s.into()] }
    }

    #[tokio::test]
    async fn captures_exit_and_output() {
        let o = run(&cmd_exe(), &script("echo hello && exit 3"), Path::new("."), None, Duration::from_secs(10), None).await;
        assert_eq!(o.exit_code, Some(3));
        assert!(o.stdout.contains("hello"));
        assert!(!o.success());
    }

    #[tokio::test]
    async fn timeout_kills() {
        let s = if cfg!(windows) { "ping -n 30 127.0.0.1 >NUL" } else { "sleep 30" };
        let o = run(&cmd_exe(), &script(s), Path::new("."), None, Duration::from_millis(500), None).await;
        assert!(o.timed_out);
        assert!(o.duration_ms < 10_000);
    }

    #[tokio::test]
    async fn cancel_stops() {
        let n = Arc::new(Notify::new());
        n.notify_one(); // permit stored: cancels immediately once waiting
        let s = if cfg!(windows) { "ping -n 30 127.0.0.1 >NUL" } else { "sleep 30" };
        let o = run(&cmd_exe(), &script(s), Path::new("."), None, Duration::from_secs(60), Some(n)).await;
        assert!(o.cancelled);
    }

    #[tokio::test]
    async fn missing_program_reports_spawn_error() {
        let o = run(Path::new("definitely-not-a-real-binary-xyz"), &[], Path::new("."), None, Duration::from_secs(5), None).await;
        assert!(o.spawn_error.is_some());
    }
}
