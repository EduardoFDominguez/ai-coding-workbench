//! End-to-end workflow tests against a mocked OmniRoute (wiremock) and fake
//! Claude Code executables (.cmd scripts). No network or paid API calls.
//! These prove the workflow logic; they are NOT evidence that live integrations work.

use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use workbench_lib::db::Project;
use workbench_lib::state::State;
use workbench_lib::workflow::{Requirements, Settings, Workbench};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "sk-test-SECRET-0123456789";

struct Env {
    _tmp: TempDir,
    data: PathBuf,
    root: PathBuf,
    bin: PathBuf,
    wb: Arc<Workbench>,
}

fn manifest_reply(files: serde_json::Value) -> ResponseTemplate {
    let m = json!({
        "project": {"name": "demo", "summary": "A demo", "architecture": "single script"},
        "file_plan": files.as_array().unwrap().iter().map(|f| f["path"].clone()).collect::<Vec<_>>(),
        "files": files,
        "dependencies": ["python"], "test_commands": ["python -m unittest"],
        "assumptions": ["CLI"], "known_limitations": ["none"]
    });
    let content = format!("```json\n{}\n```", m);
    ResponseTemplate::new(200).set_body_json(json!({
        "model": "mock-model",
        "choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": "stop"}]
    }))
}

fn good_files() -> serde_json::Value {
    json!([{"path": "app.py", "content": "print('hi')\n"}, {"path": "README.md", "content": "# demo\n"}])
}

fn write_fake(bin: &Path, name: &str, body: &str) -> String {
    let p = bin.join(name);
    std::fs::write(&p, format!("@echo off\r\nmore >NUL\r\n{body}\r\n")).unwrap();
    p.display().to_string()
}

async fn env(base_url: &str) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let root = tmp.path().join("projects");
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ok = write_fake(
        &bin,
        "claude-ok.cmd",
        "echo # reviewed>> app.py\r\necho {\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"Reviewed.\",\"total_cost_usd\":0,\"num_turns\":1}",
    );
    let wb = Workbench::new(data.clone(), Box::new(|_| {})).unwrap();
    wb.save_settings(&Settings {
        projects_root: root.display().to_string(),
        omni_base_url: base_url.into(),
        omni_model: "mock-model".into(),
        connect_timeout_secs: 2,
        request_timeout_secs: 20,
        max_retries: 0,
        claude_path: ok,
        review_allowed_tools: "Read,Edit".into(),
        review_timeout_secs: 60,
        test_timeout_secs: 30,
        ..Settings::default()
    })
    .unwrap();
    Env { _tmp: tmp, data, root, bin, wb }
}

fn set_claude(e: &Env, path: &str) {
    let mut s = e.wb.settings();
    s.claude_path = path.into();
    e.wb.save_settings(&s).unwrap();
}

fn req() -> Requirements {
    Requirements { name: "Demo App".into(), description: "A small demo command line app".into(), ..Default::default() }
}

async fn settle(wb: &Workbench, id: &str, want: &[State]) -> Project {
    for _ in 0..400 {
        let p = wb.db.project(id).unwrap();
        if want.contains(&p.state) && !wb.busy(id) {
            return p;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timeout waiting for {want:?}; state = {:?}, error = {:?}", wb.db.project(id).unwrap().state, wb.db.project(id).unwrap().last_error);
}

async fn to_draft_ready(e: &Env) -> Project {
    let p = e.wb.create_project(req()).unwrap();
    e.wb.start_generation(&p.id, Some(KEY.into()), false, None).unwrap();
    settle(&e.wb, &p.id, &[State::DraftReady]).await
}

fn current(e: &Env, p: &Project) -> workbench_lib::db::Version {
    let p = e.wb.db.project(&p.id).unwrap();
    e.wb.db.version(&p.id, p.current_version_id.as_deref().unwrap()).unwrap()
}

async fn mock_ok() -> MockServer {
    let s = MockServer::start().await;
    Mock::given(method("POST")).and(path("/v1/chat/completions")).and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(manifest_reply(good_files())).mount(&s).await;
    s
}

// Scenarios 1, 2, 3, 17
#[tokio::test]
async fn draft_generates_stops_at_gate_and_keeps_secrets_out() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = to_draft_ready(&e).await;
    let v = current(&e, &p);
    assert_eq!(v.kind, "draft");
    let ws = PathBuf::from(&p.workspace);
    assert_eq!(std::fs::read_to_string(ws.join("app.py")).unwrap(), "print('hi')\n");
    tokio::time::sleep(Duration::from_millis(500)).await;
    // Stopped at the gate: still draft_ready, no review run, fake Claude never touched app.py.
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::DraftReady);
    assert!(e.wb.db.runs(&p.id).unwrap().iter().all(|r| r.kind != "review"));
    assert!(!std::fs::read_to_string(ws.join("app.py")).unwrap().contains("reviewed"));
    // The key was sent to OmniRoute (header matcher) but never persisted anywhere.
    for dir in [&e.data, &e.root] {
        for f in walk(dir) {
            let bytes = std::fs::read(&f).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(KEY), "secret leaked into {}", f.display());
        }
    }
}

fn walk(d: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(d).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

// Scenarios 4, 12
#[tokio::test]
async fn rejected_draft_cannot_be_reviewed_or_finalised() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = to_draft_ready(&e).await;
    let v = current(&e, &p);
    assert!(e.wb.approve_final(&p.id, &v.id, &v.hash).is_err(), "no final approval before a candidate");
    assert!(e.wb.start_review(&p.id, None).is_err(), "no review before approval");
    e.wb.reject_draft(&p.id, Some("not what I want")).unwrap();
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::Rejected);
    assert!(e.wb.start_review(&p.id, None).is_err());
    assert!(e.wb.approve_draft(&p.id, &v.id, &v.hash).is_err());
    assert!(PathBuf::from(&v.snapshot_path).join("app.py").exists(), "history preserved");
}

// Scenarios 5, 11, 12, 13, 18 (backend side)
#[tokio::test]
async fn full_pipeline_with_exact_hash_approvals_and_invalidation() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = to_draft_ready(&e).await;
    let v = current(&e, &p);
    assert!(e.wb.approve_draft(&p.id, &v.id, "wrong-hash").is_err());
    e.wb.approve_draft(&p.id, &v.id, &v.hash).unwrap();
    let p2 = e.wb.db.project(&p.id).unwrap();
    assert!(e.wb.approve_final(&p.id, &v.id, &v.hash).is_err(), "draft_approved is not a candidate");
    e.wb.start_review(&p2.id, None).unwrap();
    settle(&e.wb, &p.id, &[State::ReviewReady]).await;
    let c = current(&e, &p);
    assert_eq!(c.kind, "candidate");
    assert_eq!(c.report["diff"]["modified"], json!(["app.py"]));

    // Failing test commands are recorded as failures.
    let r = e.wb.run_test(&p.id, "exit /b 3", true).await.unwrap();
    assert_eq!(r.status, "failed");
    assert_eq!(r.detail["exit_code"], 3);
    assert!(e.wb.run_test(&p.id, "echo hi", false).await.is_err(), "unconfirmed commands refused");
    assert_eq!(e.wb.run_test(&p.id, "echo ok", true).await.unwrap().status, "passed");

    // Changing a candidate file blocks approval of the old hash.
    let ws = PathBuf::from(&p.workspace);
    std::fs::write(ws.join("app.py"), "tampered").unwrap();
    assert!(e.wb.approve_final(&p.id, &c.id, &c.hash).is_err());
    e.wb.restore_version(&p.id, &c.id).unwrap();
    e.wb.approve_final(&p.id, &c.id, &c.hash).unwrap();
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::Completed);

    // Post-completion change invalidates the final approval.
    std::fs::write(ws.join("app.py"), "changed after approval").unwrap();
    let view = e.wb.view(&p.id).unwrap();
    assert!(view.integrity.is_some());
    assert_eq!(view.project.state, State::ReviewReady);
    assert!(e.wb.db.valid_approval(&p.id, "final").unwrap().is_none());
}

// Scenario 6
#[tokio::test]
async fn malformed_manifest_fails_safely() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"content": "Sure! Here is your project: {not json"}, "finish_reason": "stop"}]
    }))).expect(2).mount(&s).await; // original + one bounded repair attempt
    let e = env(&s.uri()).await;
    let p = e.wb.create_project(req()).unwrap();
    e.wb.start_generation(&p.id, None, false, None).unwrap();
    let p = settle(&e.wb, &p.id, &[State::Failed]).await;
    assert!(p.last_error.unwrap().contains("invalid manifest twice"));
    assert!(walk(Path::new(&p.workspace)).iter().all(|f| f.components().any(|c| c.as_os_str() == ".git")), "nothing written");
}

// Scenario 7
#[tokio::test]
async fn path_traversal_is_blocked() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(manifest_reply(json!([
        {"path": "ok.txt", "content": "fine"}, {"path": "../../evil.txt", "content": "pwned"}
    ]))).mount(&s).await;
    let e = env(&s.uri()).await;
    let p = e.wb.create_project(req()).unwrap();
    e.wb.start_generation(&p.id, None, false, None).unwrap();
    let p = settle(&e.wb, &p.id, &[State::Failed]).await;
    assert!(p.last_error.unwrap().contains("traversal"));
    assert!(walk(e._tmp.path()).iter().all(|f| f.file_name().unwrap() != "evil.txt"));
    assert!(!Path::new(&p.workspace).join("ok.txt").exists(), "all-or-nothing");
}

// Scenario 8
#[tokio::test]
async fn connection_failure_is_reported_accurately() {
    let e = env("http://127.0.0.1:9").await;
    let p = e.wb.create_project(req()).unwrap();
    e.wb.start_generation(&p.id, None, false, None).unwrap();
    let p = settle(&e.wb, &p.id, &[State::Failed]).await;
    let err = p.last_error.unwrap();
    assert!(err.contains("Cannot reach OmniRoute") || err.contains("timed out"), "{err}");
    let run = &e.wb.db.runs(&p.id).unwrap()[0];
    assert_eq!(run.status, "failed");
}

// External endpoint requires explicit acknowledgement.
#[tokio::test]
async fn external_endpoint_needs_ack() {
    let e = env("https://omniroute.example.com").await;
    let p = e.wb.create_project(req()).unwrap();
    let err = e.wb.start_generation(&p.id, None, false, None).unwrap_err().to_string();
    assert!(err.contains("EXTERNAL_ENDPOINT"));
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::Draft);
}

// Scenario 9
#[tokio::test]
async fn missing_claude_is_actionable_and_keeps_approval() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = to_draft_ready(&e).await;
    let v = current(&e, &p);
    e.wb.approve_draft(&p.id, &v.id, &v.hash).unwrap();
    set_claude(&e, &e.bin.join("does-not-exist.exe").display().to_string());
    let err = e.wb.start_review(&p.id, None).unwrap_err().to_string();
    assert!(err.contains("Claude Code CLI not found"), "{err}");
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::DraftApproved);
}

// Scenario 10
#[tokio::test]
async fn claude_failure_preserves_approved_draft() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = to_draft_ready(&e).await;
    let v = current(&e, &p);
    e.wb.approve_draft(&p.id, &v.id, &v.hash).unwrap();
    let bad = write_fake(&e.bin, "claude-bad.cmd", "echo partial>> app.py\r\necho Authentication failed 1>&2\r\nexit /b 1");
    set_claude(&e, &bad);
    e.wb.start_review(&p.id, None).unwrap();
    let p2 = settle(&e.wb, &p.id, &[State::Failed]).await;
    let err = p2.last_error.unwrap();
    assert!(err.contains("Authentication failed") && err.contains("preserved"), "{err}");
    assert_eq!(workbench_lib::fsguard::hash_dir(Path::new(&v.snapshot_path)).unwrap(), v.hash);
    // Recover: restoring the approved draft returns to draft_approved (approval still valid).
    e.wb.restore_version(&p.id, &v.id).unwrap();
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::DraftApproved);
    assert!(e.wb.db.project(&p.id).unwrap().workspace == p.workspace);
    assert!(walk(&e.data).iter().any(|f| f.to_string_lossy().contains("recovery")), "partial edits preserved");
}

// Scenario 14 + reject final restores checkpoint
#[tokio::test]
async fn revision_and_final_rejection_preserve_history() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = to_draft_ready(&e).await;
    let v1 = current(&e, &p);
    e.wb.request_draft_revision(&p.id, "add a CLI flag", Some(KEY.into()), false).unwrap();
    settle(&e.wb, &p.id, &[State::DraftReady]).await;
    let v2 = current(&e, &p);
    assert_eq!(v2.seq, 2);
    assert_eq!(workbench_lib::fsguard::hash_dir(Path::new(&v1.snapshot_path)).unwrap(), v1.hash, "v1 intact");
    assert!(e.wb.db.approvals(&p.id).unwrap().iter().any(|a| a.decision == "revision_requested"));

    e.wb.approve_draft(&p.id, &v2.id, &v2.hash).unwrap();
    e.wb.start_review(&p.id, None).unwrap();
    settle(&e.wb, &p.id, &[State::ReviewReady]).await;
    let cand = current(&e, &p);
    e.wb.reject_final(&p.id, Some("too risky")).unwrap();
    assert_eq!(e.wb.db.project(&p.id).unwrap().state, State::DraftApproved);
    assert_eq!(workbench_lib::fsguard::hash_dir(Path::new(&p.workspace)).unwrap(), v2.hash);
    assert!(PathBuf::from(&cand.snapshot_path).exists());
}

// Scenario 15
#[tokio::test]
async fn restart_recovers_without_resuming() {
    let s = mock_ok().await;
    let e = env(&s.uri()).await;
    let p = e.wb.create_project(req()).unwrap();
    // Simulate a crash mid-generation: state persisted as generating, run left open.
    e.wb.db.transition(&p.id, State::Generating, None).unwrap();
    e.wb.db.start_run(&p.id, "generation", json!({})).unwrap();
    let data = e.data.clone();
    let wb2 = Workbench::new(data, Box::new(|_| {})).unwrap();
    let p2 = wb2.db.project(&p.id).unwrap();
    assert_eq!(p2.state, State::Failed);
    assert!(p2.last_error.unwrap().contains("Interrupted"));
    assert_eq!(wb2.db.runs(&p.id).unwrap()[0].status, "interrupted");
    assert!(wb2.db.valid_approval(&p.id, "draft").unwrap().is_none());
}

// Scenario 16
#[tokio::test]
async fn cancellation_stops_generation_and_review() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(manifest_reply(good_files()).set_delay(Duration::from_secs(10))).mount(&s).await;
    let e = env(&s.uri()).await;
    let p = e.wb.create_project(req()).unwrap();
    e.wb.start_generation(&p.id, None, false, None).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    e.wb.cancel(&p.id).unwrap();
    let p2 = settle(&e.wb, &p.id, &[State::Cancelled]).await;
    assert!(p2.current_version_id.is_none());

    // Review cancellation kills the Claude process tree.
    let s2 = mock_ok().await;
    let e2 = env(&s2.uri()).await;
    let p = to_draft_ready(&e2).await;
    let v = current(&e2, &p);
    e2.wb.approve_draft(&p.id, &v.id, &v.hash).unwrap();
    let slow = write_fake(&e2.bin, "claude-slow.cmd", "ping -n 60 127.0.0.1 >NUL");
    set_claude(&e2, &slow);
    e2.wb.start_review(&p.id, None).unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let t = std::time::Instant::now();
    e2.wb.cancel(&p.id).unwrap();
    settle(&e2.wb, &p.id, &[State::Cancelled]).await;
    assert!(t.elapsed() < Duration::from_secs(15));
    assert_eq!(workbench_lib::fsguard::hash_dir(Path::new(&v.snapshot_path)).unwrap(), v.hash);
}

// Live check of the real Claude Code CLI (OmniRoute still mocked). Opt-in:
//   cargo test --test workflow -- --ignored live_claude_review --nocapture
#[tokio::test]
#[ignore = "live: invokes the installed, signed-in Claude Code CLI and consumes usage"]
async fn live_claude_review() {
    let s = MockServer::start().await;
    Mock::given(method("POST")).respond_with(manifest_reply(json!([
        {"path": "calc.py", "content": "def add(a, b):\n    \"\"\"Return the sum of a and b.\"\"\"\n    return a - b\n"},
        {"path": "README.md", "content": "# calc\n`add(a, b)` returns the sum.\n"}
    ]))).mount(&s).await;
    let e = env(&s.uri()).await;
    let mut st = e.wb.settings();
    st.claude_path = String::new(); // auto-detect the real install
    st.review_model = std::env::var("LIVE_REVIEW_MODEL").unwrap_or_else(|_| "haiku".into());
    st.review_timeout_secs = 900;
    e.wb.save_settings(&st).unwrap();
    let p = e.wb.create_project(req()).unwrap();
    e.wb.start_generation(&p.id, None, false, None).unwrap();
    let p = settle(&e.wb, &p.id, &[State::DraftReady]).await;
    let v = current(&e, &p);
    e.wb.approve_draft(&p.id, &v.id, &v.hash).unwrap();
    e.wb.start_review(&p.id, None).unwrap();
    let mut state = State::Reviewing;
    for _ in 0..1800 {
        state = e.wb.db.project(&p.id).unwrap().state;
        if !state.is_running() && !e.wb.busy(&p.id) { break; }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let p2 = e.wb.db.project(&p.id).unwrap();
    let run = e.wb.db.runs(&p.id).unwrap().into_iter().find(|r| r.kind == "review").unwrap();
    println!("state: {state:?}\nerror: {:?}\nrun: {}", p2.last_error, serde_json::to_string_pretty(&run.detail).unwrap());
    assert_eq!(state, State::ReviewReady, "live review did not produce a candidate");
    let c = current(&e, &p);
    println!("candidate report: {}", serde_json::to_string_pretty(&c.report).unwrap());
    let fixed = std::fs::read_to_string(Path::new(&p.workspace).join("calc.py")).unwrap();
    println!("calc.py after review:\n{fixed}");
}
