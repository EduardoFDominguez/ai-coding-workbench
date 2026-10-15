//! Git checkpoints in the project workspace (history convenience).
//! The authoritative, restorable copies are the immutable version snapshots kept
//! in the app data directory (see workflow.rs); git being absent never blocks work.

use std::path::Path;
use std::process::Command;

fn git(ws: &Path, args: &[&str]) -> Option<String> {
    let mut c = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    // Workspace content is untrusted: never run hooks or fsmonitor helpers from it.
    let hooks = std::env::temp_dir().join("ai-workbench-no-hooks");
    let _ = std::fs::create_dir_all(&hooks);
    let o = c
        .arg("-c")
        .arg(format!("core.hooksPath={}", hooks.display()))
        .args(["-c", "core.fsmonitor=false", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(ws)
        .output()
        .ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

pub fn available() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

/// Commit everything in the workspace; returns the commit id, or None if git is
/// unavailable or failed (the caller logs that; snapshots still exist).
pub fn commit(ws: &Path, message: &str) -> Option<String> {
    if !available() {
        return None;
    }
    if !ws.join(".git").exists() {
        git(ws, &["init", "-q"])?;
    }
    git(ws, &["add", "-A"])?;
    git(
        ws,
        &["-c", "user.name=AI Coding Workbench", "-c", "user.email=workbench@localhost", "commit", "-q", "--allow-empty", "-m", message],
    )?;
    git(ws, &["rev-parse", "HEAD"])
}

pub fn log(ws: &Path) -> Vec<String> {
    if !ws.join(".git").exists() {
        return vec![];
    }
    git(ws, &["log", "--oneline", "-n", "15"])
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}
