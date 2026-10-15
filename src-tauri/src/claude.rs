//! Claude Code CLI adapter: discovery, harmless diagnostics, and controlled
//! non-interactive review runs. Never passes permission-bypass flags.

use crate::process::{self, ProcOutcome};
use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Debug, Clone, Serialize, Default)]
pub struct ClaudeInfo {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub logged_in: Option<bool>,
    pub auth_method: Option<String>,
    pub api_provider: Option<String>,
    pub error: Option<String>,
}

pub fn locate(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured.map(str::trim).filter(|p| !p.is_empty()) {
        return Path::new(p).is_file().then(|| PathBuf::from(p));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(o) = std::process::Command::new("where.exe").arg("claude").creation_flags(0x0800_0000).output() {
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            // Prefer a real executable over a shell shim.
            lines.sort_by_key(|l| !l.to_ascii_lowercase().ends_with(".exe"));
            if let Some(l) = lines.iter().find(|l| {
                let l = l.to_ascii_lowercase();
                l.ends_with(".exe") || l.ends_with(".cmd")
            }) {
                return Some(PathBuf::from(l));
            }
        }
        let home = std::env::var("USERPROFILE").ok()?;
        let p = PathBuf::from(home).join(".local").join("bin").join("claude.exe");
        p.is_file().then_some(p)
    }
    #[cfg(not(windows))]
    {
        let o = std::process::Command::new("which").arg("claude").output().ok()?;
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

/// Harmless availability check: `--version` and `auth status` only (no model call).
/// Only non-identifying auth fields are kept (no email/org).
pub async fn detect(configured: Option<&str>) -> ClaudeInfo {
    let Some(exe) = locate(configured) else {
        return ClaudeInfo {
            error: Some(match configured.filter(|c| !c.trim().is_empty()) {
                Some(c) => format!("Configured Claude Code path does not exist: {c}"),
                None => "Claude Code CLI not found on PATH. Install it (https://docs.claude.com/claude-code), \
                         run `claude` once to sign in, or set the executable path in Settings."
                    .into(),
            }),
            ..Default::default()
        };
    };
    let mut info = ClaudeInfo { found: true, path: Some(exe.display().to_string()), ..Default::default() };
    let cwd = std::env::temp_dir();
    let v = process::run(&exe, &["--version".into()], &cwd, None, Duration::from_secs(20), None).await;
    if v.success() {
        info.version = Some(v.stdout.trim().to_string());
    } else {
        info.error = Some(format!(
            "`claude --version` failed: {}",
            v.spawn_error.clone().unwrap_or_else(|| process::tail(&(v.stderr.clone() + &v.stdout), 400))
        ));
        return info;
    }
    let a = process::run(&exe, &["auth".into(), "status".into()], &cwd, None, Duration::from_secs(20), None).await;
    if let Ok(j) = serde_json::from_str::<Value>(a.stdout.trim()) {
        info.logged_in = j.get("loggedIn").and_then(Value::as_bool);
        info.auth_method = j.get("authMethod").and_then(Value::as_str).map(String::from);
        info.api_provider = j.get("apiProvider").and_then(Value::as_str).map(String::from);
    } else {
        info.error = Some("Could not determine authentication status (`claude auth status` gave no JSON). \
                           Run `claude` in a terminal to sign in.".into());
    }
    info
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewConfig {
    pub exe: PathBuf,
    pub model: Option<String>,
    pub permission_mode: String,
    /// Comma-separated Claude Code tool rules, e.g. "Read,Edit,Write,Glob,Grep,Bash(npm test:*)".
    pub allowed_tools: String,
    pub add_dirs: Vec<String>,
    pub timeout_secs: u64,
    pub max_budget_usd: Option<f64>,
}

const SAFE_MODES: &[&str] = &["acceptEdits", "default", "manual", "plan", "dontAsk"];

/// Build CLI arguments. The prompt goes over stdin (avoids Windows command-line limits).
pub fn review_args(cfg: &ReviewConfig, system_file: &Path) -> Result<Vec<String>> {
    if !SAFE_MODES.contains(&cfg.permission_mode.as_str()) {
        bail!("permission mode '{}' is not allowed (bypass modes are refused)", cfg.permission_mode);
    }
    let mut a: Vec<String> = vec![
        "-p".into(),
        "--output-format".into(),
        "json".into(),
        "--permission-mode".into(),
        cfg.permission_mode.clone(),
        // Nobody can answer prompts in a headless run: anything that would prompt is denied.
        "--permission-prompts".into(),
        "none".into(),
        "--no-session-persistence".into(),
        // Reviewer rules come from a file so no newlines/quotes travel through argv.
        "--append-system-prompt-file".into(),
        system_file.display().to_string(),
    ];
    if let Some(m) = cfg.model.as_ref().filter(|m| !m.trim().is_empty()) {
        a.extend(["--model".into(), m.trim().into()]);
    }
    if let Some(b) = cfg.max_budget_usd {
        a.extend(["--max-budget-usd".into(), b.to_string()]);
    }
    let tools: Vec<&str> = cfg.allowed_tools.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    if !tools.is_empty() {
        a.extend(["--allowed-tools".into(), tools.join(",")]);
    }
    for d in &cfg.add_dirs {
        a.extend(["--add-dir".into(), d.clone()]);
    }
    debug_assert!(!a.iter().any(|x| x.contains("dangerously")));
    Ok(a)
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewOutcome {
    pub process: ProcOutcome,
    pub result_text: Option<String>,
    pub is_error: bool,
    pub cost_usd: Option<f64>,
    pub num_turns: Option<i64>,
    /// Structured report Claude was asked to emit (its claims; not verified by the app).
    pub report: Option<Value>,
}

/// Parse `--output-format json` stdout. Tolerates non-JSON output (kept raw).
pub fn parse_output(stdout: &str) -> (Option<String>, bool, Option<f64>, Option<i64>, Option<Value>) {
    let line = stdout.lines().rev().find(|l| l.trim_start().starts_with('{')).unwrap_or("");
    let Ok(j) = serde_json::from_str::<Value>(line.trim()) else {
        return (None, true, None, None, None);
    };
    let text = j.get("result").and_then(Value::as_str).map(String::from);
    let is_error = j.get("is_error").and_then(Value::as_bool).unwrap_or(false)
        || j.get("subtype").and_then(Value::as_str).is_some_and(|s| s != "success");
    let report = j
        .get("structured_output")
        .cloned()
        .or_else(|| text.as_deref().and_then(extract_report));
    (text, is_error, j.get("total_cost_usd").and_then(Value::as_f64), j.get("num_turns").and_then(Value::as_i64), report)
}

/// Last ```json fenced block in Claude's final message.
fn extract_report(text: &str) -> Option<Value> {
    let start = text.rfind("```json")?;
    let rest = &text[start + 7..];
    let end = rest.find("```")?;
    serde_json::from_str(rest[..end].trim()).ok()
}

pub async fn run_review(
    cfg: &ReviewConfig,
    workspace: &Path,
    prompt: &str,
    system_file: &Path,
    cancel: Arc<Notify>,
) -> Result<ReviewOutcome> {
    let args = review_args(cfg, system_file)?;
    let p = process::run(&cfg.exe, &args, workspace, Some(prompt), Duration::from_secs(cfg.timeout_secs), Some(cancel)).await;
    let (result_text, is_error, cost_usd, num_turns, report) = parse_output(&p.stdout);
    Ok(ReviewOutcome { is_error: is_error || !p.success(), process: p, result_text, cost_usd, num_turns, report })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(mode: &str) -> ReviewConfig {
        ReviewConfig {
            exe: "claude".into(),
            model: Some("sonnet".into()),
            permission_mode: mode.into(),
            allowed_tools: "Read, Edit,Bash(npm test:*)".into(),
            add_dirs: vec!["C:/refs".into()],
            timeout_secs: 60,
            max_budget_usd: None,
        }
    }

    #[test]
    fn args_never_bypass_permissions() {
        let a = review_args(&cfg("acceptEdits"), Path::new("sys.txt")).unwrap();
        assert!(!a.iter().any(|x| x.contains("dangerously") || x == "bypassPermissions"));
        assert!(a.windows(2).any(|w| w[0] == "--allowed-tools" && w[1] == "Read,Edit,Bash(npm test:*)"));
        assert!(a.windows(2).any(|w| w[0] == "--add-dir" && w[1] == "C:/refs"));
        assert!(a.windows(2).any(|w| w[0] == "--permission-prompts" && w[1] == "none"));
        assert!(review_args(&cfg("bypassPermissions"), Path::new("s")).is_err());
        assert!(review_args(&cfg("auto"), Path::new("s")).is_err());
    }

    #[test]
    fn parses_result_json() {
        let out = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.\n```json\n{\"summary\":\"ok\",\"tests_attempted\":[]}\n```","total_cost_usd":0.12,"num_turns":4}"#;
        let (text, err, cost, turns, report) = parse_output(out);
        assert!(text.unwrap().starts_with("Done."));
        assert!(!err);
        assert_eq!(cost, Some(0.12));
        assert_eq!(turns, Some(4));
        assert_eq!(report.unwrap()["summary"], "ok");
        let (_, err, ..) = parse_output("not json at all");
        assert!(err);
        let (_, err, ..) = parse_output(r#"{"type":"result","subtype":"error_max_turns","is_error":false}"#);
        assert!(err);
    }

    #[tokio::test]
    async fn missing_install_is_actionable() {
        let info = detect(Some("C:/nope/claude.exe")).await;
        assert!(!info.found);
        assert!(info.error.unwrap().contains("does not exist"));
    }
}
