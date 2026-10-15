//! Workflow engine. Enforces both approval gates in the backend:
//! every consequential action re-checks state, approval records and content hashes.

use crate::claude::{self, ReviewConfig};
use crate::db::{now, Approval, Db, Project, Run, Version};
use crate::fsguard::{self, Diff, FileInfo, DEFAULT_LIMITS};
use crate::manifest::{self, Manifest};
use crate::omniroute::{self, msg, OmniConfig};
use crate::process;
use crate::prompts;
use crate::redact::redact;
use crate::state::State;
use crate::checkpoint;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub projects_root: String,
    pub omni_base_url: String,
    pub omni_model: String,
    pub connect_timeout_secs: u64,
    pub request_timeout_secs: u64,
    pub max_retries: u32,
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub claude_path: String,
    pub review_model: String,
    pub review_permission_mode: String,
    pub review_allowed_tools: String,
    pub review_timeout_secs: u64,
    pub review_max_budget_usd: Option<f64>,
    pub test_timeout_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
        Settings {
            projects_root: Path::new(&home).join("AIWorkbenchProjects").display().to_string(),
            omni_base_url: "http://localhost:20128".into(),
            omni_model: String::new(),
            connect_timeout_secs: 10,
            request_timeout_secs: 600,
            max_retries: 2,
            temperature: None,
            max_tokens: None,
            claude_path: String::new(),
            review_model: String::new(),
            review_permission_mode: "acceptEdits".into(),
            review_allowed_tools: "Read,Edit,Write,Glob,Grep".into(),
            review_timeout_secs: 1800,
            review_max_budget_usd: None,
            test_timeout_secs: 600,
        }
    }
}

impl Settings {
    pub fn omni(&self, model: &str) -> OmniConfig {
        OmniConfig {
            base_url: self.omni_base_url.clone(),
            model: model.to_string(),
            connect_timeout_secs: self.connect_timeout_secs,
            request_timeout_secs: self.request_timeout_secs,
            max_retries: self.max_retries.min(5),
            temperature: self.temperature,
            max_tokens: self.max_tokens,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Requirements {
    pub name: String,
    pub description: String,
    pub functional_requirements: String,
    pub language: String,
    pub target_platform: String,
    pub constraints: String,
    pub reference_files: Vec<String>,
    pub draft_model: String,
    pub instructions: String,
}

#[derive(Debug, Serialize)]
pub struct ProjectView {
    pub project: Project,
    pub versions: Vec<Version>,
    pub approvals: Vec<Approval>,
    pub runs: Vec<Run>,
    pub events: Vec<crate::db::Event>,
    pub files: Vec<FileInfo>,
    pub workspace_hash: Option<String>,
    pub integrity: Option<String>,
    pub git_log: Vec<String>,
    pub busy: bool,
}

pub type Emitter = Box<dyn Fn(&str) + Send + Sync>;

pub struct Workbench {
    pub db: Db,
    pub data_dir: PathBuf,
    jobs: Mutex<HashMap<String, Arc<Notify>>>,
    emit: Emitter,
}

const MAX_REF_BYTES: usize = 200 * 1024;
const MAX_PREV_DRAFT_BYTES: usize = 300 * 1024;

fn slug(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    let s: String = s.chars().take(40).collect();
    if s.is_empty() { "project".into() } else { s }
}

impl Workbench {
    pub fn new(data_dir: PathBuf, emit: Emitter) -> Result<Arc<Workbench>> {
        fs::create_dir_all(&data_dir)?;
        let db = Db::open(&data_dir.join("workbench.db"))?;
        let wb = Arc::new(Workbench { db, data_dir, jobs: Mutex::new(HashMap::new()), emit });
        wb.recover_on_startup()?;
        Ok(wb)
    }

    /// Interrupted runs become `failed`; nothing is resumed automatically.
    fn recover_on_startup(&self) -> Result<()> {
        self.db.interrupt_running_runs()?;
        for p in self.db.projects()? {
            if p.state.is_running() {
                self.db.transition(&p.id, State::Failed, None)?;
                let m = format!(
                    "Interrupted: the app closed while '{}' was running. Nothing was resumed automatically; \
                     previous versions are preserved. Restore a version or retry.",
                    p.state.as_str()
                );
                self.db.set_project_field(&p.id, "last_error", Some(&m))?;
                self.db.log(&p.id, "error", &m)?;
            }
        }
        Ok(())
    }

    fn notify(&self, id: &str) {
        (self.emit)(id);
    }

    fn project_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("projects").join(id)
    }

    pub fn busy(&self, id: &str) -> bool {
        self.jobs.lock().unwrap().contains_key(id)
    }

    fn register_job(&self, id: &str) -> Result<Arc<Notify>> {
        let mut jobs = self.jobs.lock().unwrap();
        if jobs.contains_key(id) {
            bail!("another operation is already running for this project");
        }
        let n = Arc::new(Notify::new());
        jobs.insert(id.to_string(), n.clone());
        Ok(n)
    }

    fn end_job(&self, id: &str) {
        self.jobs.lock().unwrap().remove(id);
    }

    // ------------------------------------------------------------------ settings

    pub fn settings(&self) -> Settings {
        self.db
            .get_setting("settings")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        if !Path::new(&s.projects_root).is_absolute() {
            bail!("projects root must be an absolute path");
        }
        if fs::canonicalize(&self.data_dir).ok().zip(fs::canonicalize(&s.projects_root).ok()).is_some_and(|(d, r)| r.starts_with(d)) {
            bail!("projects root must not be inside the app data directory");
        }
        reqwest::Url::parse(&s.omni_base_url).map_err(|e| anyhow!("invalid OmniRoute base URL: {e}"))?;
        claude::review_args(
            &ReviewConfig {
                exe: "claude".into(),
                model: None,
                permission_mode: s.review_permission_mode.clone(),
                allowed_tools: s.review_allowed_tools.clone(),
                add_dirs: vec![],
                timeout_secs: 1,
                max_budget_usd: None,
            },
            Path::new("x"),
        )?;
        if s.review_allowed_tools.to_lowercase().contains("dangerously") {
            bail!("permission bypass is not allowed");
        }
        self.db.set_setting("settings", &serde_json::to_string(s)?)
    }

    // ------------------------------------------------------------------ projects

    pub fn create_project(&self, mut req: Requirements) -> Result<Project> {
        req.name = req.name.trim().to_string();
        if req.name.is_empty() {
            bail!("project name is required");
        }
        if req.description.trim().len() < 10 {
            bail!("describe the project and desired outcome (at least 10 characters)");
        }
        let mut refs = Vec::new();
        for r in &req.reference_files {
            let p = fs::canonicalize(r).with_context(|| format!("reference file not found: {r}"))?;
            if !p.is_file() {
                bail!("reference is not a file: {r}");
            }
            refs.push(p.display().to_string().trim_start_matches(r"\\?\").to_string());
        }
        req.reference_files = refs;
        let s = self.settings();
        if req.draft_model.trim().is_empty() {
            req.draft_model = s.omni_model.clone();
        }
        let id = uuid::Uuid::new_v4().to_string();
        let root = PathBuf::from(&s.projects_root);
        fs::create_dir_all(&root).with_context(|| format!("cannot create projects root {}", root.display()))?;
        let ws = root.join(format!("{}-{}", slug(&req.name), &id[..8]));
        // create_dir (not create_dir_all) fails if it exists: never reuse an existing folder.
        fs::create_dir(&ws).with_context(|| format!("cannot create workspace {}", ws.display()))?;
        fs::create_dir_all(self.project_dir(&id))?;
        let t = now();
        let p = Project {
            id: id.clone(),
            name: req.name.clone(),
            workspace: ws.display().to_string(),
            state: State::Draft,
            draft_model: req.draft_model.clone(),
            provider: format!("omniroute@{}", s.omni_base_url),
            requirements: serde_json::to_value(&req)?,
            current_version_id: None,
            last_error: None,
            created_at: t.clone(),
            updated_at: t,
        };
        self.db.insert_project(&p)?;
        self.db.log(&id, "info", &format!("Project created. Workspace: {}", p.workspace))?;
        match checkpoint::commit(&ws, "Workbench: project created") {
            Some(c) => self.db.log(&id, "info", &format!("Git checkpoint {}", &c[..c.len().min(10)]))?,
            None => self.db.log(&id, "warn", "Git unavailable or failed; using snapshot versioning only")?,
        }
        self.notify(&id);
        Ok(p)
    }

    pub fn update_draft_model(&self, id: &str, model: &str) -> Result<()> {
        let p = self.db.project(id)?;
        if p.state.is_running() {
            bail!("cannot change model while running");
        }
        self.db.set_project_field(id, "draft_model", Some(model.trim()))?;
        self.notify(id);
        Ok(())
    }

    pub fn view(&self, id: &str) -> Result<ProjectView> {
        let busy = self.busy(id);
        let integrity = if busy { None } else { self.check_integrity(id)? };
        let p = self.db.project(id)?;
        let ws = PathBuf::from(&p.workspace);
        Ok(ProjectView {
            versions: self.db.versions(id)?,
            approvals: self.db.approvals(id)?,
            runs: self.db.runs(id)?,
            events: self.db.events(id)?,
            files: fsguard::list_files(&ws).unwrap_or_default(),
            workspace_hash: fsguard::hash_dir(&ws).ok(),
            git_log: checkpoint::log(&ws),
            project: p,
            integrity,
            busy,
        })
    }

    /// Approval invalidation: if approved files changed, the approval is revoked.
    pub fn check_integrity(&self, id: &str) -> Result<Option<String>> {
        let p = self.db.project(id)?;
        let ws = PathBuf::from(&p.workspace);
        if !ws.is_dir() {
            return Ok(Some(format!("Workspace folder is missing: {}", p.workspace)));
        }
        let h = fsguard::hash_dir(&ws)?;
        let (gate, back) = match p.state {
            State::DraftApproved => ("draft", State::DraftReady),
            State::FinalApproved | State::Completed => ("final", State::ReviewReady),
            State::DraftReady | State::ReviewReady => {
                let cur = p.current_version_id.as_deref().map(|v| self.db.version(id, v)).transpose()?;
                return Ok(cur.filter(|v| v.hash != h).map(|v| {
                    format!("Workspace files differ from version v{} (changed outside the workbench).", v.seq)
                }));
            }
            _ => return Ok(None),
        };
        match self.db.valid_approval(id, gate)? {
            Some(a) if a.hash == h => Ok(None),
            _ => {
                self.db.invalidate_approvals(id, gate)?;
                self.db.transition(id, back, None)?;
                let m = format!("Workspace changed after {gate} approval: approval invalidated, re-approval required.");
                self.db.log(id, "warn", &m)?;
                self.notify(id);
                Ok(Some(m))
            }
        }
    }

    /// Save the workspace as a recovery snapshot if it matches no known version.
    fn preserve_unsaved(&self, p: &Project) -> Result<()> {
        let ws = PathBuf::from(&p.workspace);
        let map = fsguard::file_map(&ws)?;
        if map.is_empty() {
            return Ok(());
        }
        let h = fsguard::tree_hash(&map);
        if self.db.versions(&p.id)?.iter().any(|v| v.hash == h) {
            return Ok(());
        }
        let dst = self.project_dir(&p.id).join("recovery").join(chrono::Utc::now().format("%Y%m%d-%H%M%S%3f").to_string());
        fsguard::copy_tree(&ws, &dst)?;
        self.db.log(&p.id, "warn", &format!("Unsaved workspace changes preserved at {}", dst.display()))?;
        Ok(())
    }

    fn snapshot_version(&self, p: &Project, kind: &str, src: &Path, report: Value, commit_msg: &str) -> Result<Version> {
        let seq = self.db.versions(&p.id)?.len() as i64 + 1;
        let snap = self.project_dir(&p.id).join("versions").join(format!("v{seq}-{kind}"));
        if snap.exists() {
            bail!("snapshot already exists: {}", snap.display());
        }
        fsguard::copy_tree(src, &snap)?;
        let hash = fsguard::hash_dir(&snap)?;
        let ws = PathBuf::from(&p.workspace);
        if src != ws {
            self.preserve_unsaved(p)?;
            fsguard::restore_tree(&snap, &ws)?;
        }
        if fsguard::hash_dir(&ws)? != hash {
            bail!("workspace does not match snapshot after write");
        }
        let git_commit = checkpoint::commit(&ws, &format!("Workbench: {commit_msg} (v{seq})"));
        let v = Version {
            id: uuid::Uuid::new_v4().to_string(),
            project_id: p.id.clone(),
            seq,
            kind: kind.into(),
            hash,
            snapshot_path: snap.display().to_string(),
            report,
            git_commit,
            created_at: now(),
        };
        self.db.insert_version(&v)?;
        self.db.set_project_field(&p.id, "current_version_id", Some(&v.id))?;
        Ok(v)
    }

    fn record(&self, p: &Project, gate: &str, decision: &str, version_id: &str, hash: &str, note: Option<&str>) -> Result<()> {
        self.db.insert_approval(&Approval {
            id: uuid::Uuid::new_v4().to_string(),
            project_id: p.id.clone(),
            version_id: version_id.into(),
            gate: gate.into(),
            decision: decision.into(),
            hash: hash.into(),
            note: note.map(String::from),
            valid: decision == "approved",
            created_at: now(),
        })?;
        self.db.log(&p.id, "decision", &format!("{gate} gate: {decision}{}", note.map(|n| format!(" — {n}")).unwrap_or_default()))
    }

    fn current_version(&self, p: &Project) -> Result<Version> {
        let vid = p.current_version_id.as_deref().ok_or_else(|| anyhow!("project has no version yet"))?;
        self.db.version(&p.id, vid)
    }

    // ------------------------------------------------------------------ stage 1: draft

    pub fn start_generation(self: &Arc<Self>, id: &str, api_key: Option<String>, ack_external: bool, note: Option<String>) -> Result<()> {
        let p = self.db.project(id)?;
        let s = self.settings();
        if !omniroute::is_local(&s.omni_base_url) && !ack_external {
            bail!("EXTERNAL_ENDPOINT: OmniRoute endpoint {} is not local. Confirm that project requirements, reference files and drafts may be sent to it.", s.omni_base_url);
        }
        let model = if p.draft_model.trim().is_empty() { s.omni_model.clone() } else { p.draft_model.clone() };
        if model.trim().is_empty() {
            bail!("no draft model selected: choose one on the project or in Settings");
        }
        let cancel = self.register_job(id)?;
        if let Err(e) = self.db.transition(id, State::Generating, Some(&[State::Draft, State::RevisionRequested, State::Failed, State::Cancelled, State::Rejected])) {
            self.end_job(id);
            return Err(e);
        }
        self.db.set_project_field(id, "last_error", None)?;
        let run_id = self.db.start_run(id, "generation", json!({ "model": model, "revision_note": note }))?;
        self.db.log(id, "info", &format!("Generating draft with model '{model}' via {}", s.omni_base_url))?;
        self.notify(id);

        let wb = self.clone();
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            let secrets: Vec<String> = api_key.iter().cloned().collect();
            let red = |t: &str| redact(t, &secrets.iter().map(String::as_str).collect::<Vec<_>>());
            let outcome = tokio::select! {
                r = wb.generate(&id, &model, api_key.as_deref(), note.as_deref(), &run_id, &secrets) => Some(r),
                _ = cancel.notified() => None,
            };
            let _ = match outcome {
                Some(Ok(())) => Ok(State::DraftReady),
                Some(Err(e)) => {
                    let m = red(&format!("{e:#}"));
                    let _ = wb.db.finish_run(&run_id, "failed", json!({ "model": model, "error": m }));
                    let _ = wb.db.set_project_field(&id, "last_error", Some(&m));
                    let _ = wb.db.log(&id, "error", &format!("Draft generation failed: {m}"));
                    wb.db.transition(&id, State::Failed, Some(&[State::Generating]))
                }
                None => {
                    let _ = wb.db.finish_run(&run_id, "cancelled", json!({ "model": model }));
                    let _ = wb.db.log(&id, "warn", "Draft generation cancelled; previous versions untouched.");
                    wb.db.transition(&id, State::Cancelled, Some(&[State::Generating]))
                }
            };
            wb.end_job(&id);
            wb.notify(&id);
        });
        Ok(())
    }

    fn draft_prompt(&self, p: &Project, note: Option<&str>) -> Result<String> {
        let r: Requirements = serde_json::from_value(p.requirements.clone())?;
        let or = |s: &str| if s.trim().is_empty() { "(unspecified — choose a sensible default)".to_string() } else { s.trim().to_string() };
        let mut out = format!(
            "Project name: {}\n\nDescription and desired outcome:\n{}\n\nFunctional requirements:\n{}\n\n\
             Language/framework: {}\nTarget OS/platform: {}\nTechnical constraints: {}\nAdditional instructions: {}\n",
            r.name, r.description.trim(), or(&r.functional_requirements), or(&r.language),
            or(&r.target_platform), or(&r.constraints), or(&r.instructions)
        );
        let mut budget = MAX_REF_BYTES;
        for f in &r.reference_files {
            let text = fs::read_to_string(f).unwrap_or_else(|e| format!("[unreadable: {e}]"));
            let take: String = text.chars().take(budget).collect();
            budget = budget.saturating_sub(take.len());
            let name = Path::new(f).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            out += &format!("\n<reference name=\"{name}\">\n{take}\n</reference>\n");
            if budget == 0 {
                out += "\n[further reference content omitted: size limit]\n";
                break;
            }
        }
        if let Some(note) = note {
            if let Ok(v) = self.current_version(p) {
                out += "\n<previous_draft>\n";
                let mut budget = MAX_PREV_DRAFT_BYTES;
                for f in fsguard::list_files(Path::new(&v.snapshot_path))? {
                    let c = fsguard::read_preview(Path::new(&v.snapshot_path), &f.path, budget).unwrap_or_default();
                    budget = budget.saturating_sub(c.len());
                    out += &format!("--- {} ---\n{}\n", f.path, c);
                    if budget == 0 {
                        out += "[remaining files omitted: size limit]\n";
                        break;
                    }
                }
                out += "</previous_draft>\n";
            }
            out += &format!("\nREVISION REQUEST from the user (apply it and return the full revised project):\n{note}\n");
        }
        Ok(out)
    }

    async fn generate(&self, id: &str, model: &str, key: Option<&str>, note: Option<&str>, run_id: &str, secrets: &[String]) -> Result<()> {
        let red = |t: &str| redact(t, &secrets.iter().map(String::as_str).collect::<Vec<_>>());
        let p = self.db.project(id)?;
        let s = self.settings();
        let cfg = s.omni(model);
        let runs_dir = self.project_dir(id).join("runs");
        fs::create_dir_all(&runs_dir)?;
        let user = self.draft_prompt(&p, note)?;
        let mut messages = vec![msg("system", prompts::DRAFT_SYSTEM), msg("user", user.clone())];
        let mut calls = 0;
        let mut warnings = Vec::new();

        let mut call = |messages: Vec<omniroute::Msg>| {
            calls += 1;
            let n = calls;
            let cfg = cfg.clone();
            let runs_dir = runs_dir.clone();
            async move {
                let r = omniroute::chat(&cfg, key, &messages).await.map_err(|e| anyhow!(e.to_string()))?;
                let _ = fs::write(runs_dir.join(format!("{run_id}-response-{n}.txt")), red(&r.content));
                Ok::<_, anyhow::Error>(r)
            }
        };

        let first = call(messages.clone()).await?;
        if let Some(rm) = first.response_model.as_deref().filter(|rm| *rm != model) {
            warnings.push(format!("Server reported model '{rm}' for requested model '{model}'"));
        }
        let mut finish = first.finish_reason.clone();
        let mut m: Manifest = match manifest::parse(&first.content) {
            Ok(m) => m,
            Err(e) if first.finish_reason.as_deref() == Some("length") => {
                bail!("model output was truncated by its token limit (finish_reason=length) and is not a complete manifest: {e}. \
                       Increase max tokens in Settings or narrow the project scope.")
            }
            Err(e) => {
                self.db.log(id, "warn", &format!("Manifest unusable ({e}); requesting one corrected response"))?;
                let assistant: String = first.content.chars().take(100_000).collect();
                messages.push(msg("assistant", assistant));
                messages.push(msg("user", prompts::repair_prompt(&e)));
                let second = call(messages.clone()).await?;
                finish = second.finish_reason.clone();
                manifest::parse(&second.content).map_err(|e2| anyhow!("model returned an invalid manifest twice: {e2}"))?
            }
        };
        // Bounded continuation for files listed in file_plan but missing from output.
        for round in 1..=3 {
            let missing = manifest::missing_files(&m);
            if missing.is_empty() {
                break;
            }
            self.db.log(id, "warn", &format!("{} planned file(s) missing; continuation request {round}/3", missing.len()))?;
            let provided: Vec<String> = m.files.iter().map(|f| f.path.clone()).collect();
            let r = call(vec![
                msg("system", prompts::DRAFT_SYSTEM),
                msg("user", user.clone()),
                msg("user", prompts::missing_files_prompt(&missing, &provided)),
            ])
            .await?;
            match manifest::parse(&r.content) {
                Ok(extra) => manifest::merge_files(&mut m, extra),
                Err(e) => warnings.push(format!("continuation {round} unusable: {e}")),
            }
        }
        let errors = manifest::validate(&m, &DEFAULT_LIMITS);
        if !errors.is_empty() {
            bail!("draft failed validation; nothing was written to the workspace:\n- {}", errors.join("\n- "));
        }
        let staging = self.project_dir(id).join("staging").join(run_id);
        fs::create_dir_all(&staging)?;
        let pairs: Vec<(String, String)> = m.files.iter().map(|f| (f.path.clone(), f.content.clone())).collect();
        fsguard::write_files(&staging, &pairs, &DEFAULT_LIMITS)?;

        let report = json!({
            "project": m.project,
            "files": m.files.iter().map(|f| json!({"path": f.path, "bytes": f.content.len()})).collect::<Vec<_>>(),
            "file_plan": m.file_plan,
            "dependencies": m.dependencies,
            "setup_instructions": m.setup_instructions,
            "test_instructions": m.test_instructions,
            "test_commands": m.test_commands,
            "assumptions": m.assumptions,
            "known_limitations": m.known_limitations,
            "model": model,
            "finish_reason": finish,
            "model_calls": calls,
            "revision_note": note,
            "warnings": warnings,
        });
        // From here on there are no awaits: cancellation can't interleave with disk writes.
        let p = self.db.project(id)?;
        let v = self.snapshot_version(&p, "draft", &staging, report, if note.is_some() { "draft revision" } else { "draft" })?;
        let _ = fs::remove_dir_all(&staging);
        self.db.invalidate_approvals(id, "draft")?;
        self.db.invalidate_approvals(id, "final")?;
        self.db.transition(id, State::DraftReady, Some(&[State::Generating]))?;
        self.db.finish_run(run_id, "succeeded", json!({ "model": model, "version": v.seq, "files": pairs.len(), "hash": v.hash }))?;
        self.db.log(id, "info", &format!("Draft v{} ready: {} files, hash {}", v.seq, pairs.len(), &v.hash[..12]))?;
        for w in &warnings {
            self.db.log(id, "warn", w)?;
        }
        Ok(())
    }

    /// Gate 1. Requires the exact version id and content hash the user was shown.
    pub fn approve_draft(&self, id: &str, version_id: &str, hash: &str) -> Result<()> {
        let p = self.db.project(id)?;
        if p.state != State::DraftReady {
            bail!("draft can only be approved in state draft_ready (current: {})", p.state.as_str());
        }
        let v = self.db.version(id, version_id)?;
        if v.kind != "draft" || p.current_version_id.as_deref() != Some(version_id) {
            bail!("that is not the current draft version");
        }
        if v.hash != hash {
            bail!("hash mismatch: the draft you reviewed is not the current draft");
        }
        if fsguard::hash_dir(Path::new(&p.workspace))? != hash {
            bail!("workspace files changed since this draft was generated; restore the draft or request a revision");
        }
        self.db.transition(id, State::DraftApproved, Some(&[State::DraftReady]))?;
        self.record(&p, "draft", "approved", version_id, hash, None)?;
        self.notify(id);
        Ok(())
    }

    pub fn request_draft_revision(self: &Arc<Self>, id: &str, note: &str, key: Option<String>, ack_external: bool) -> Result<()> {
        let note = note.trim();
        if note.is_empty() {
            bail!("describe the revision you want");
        }
        let p = self.db.project(id)?;
        let s = self.settings();
        if !omniroute::is_local(&s.omni_base_url) && !ack_external {
            bail!("EXTERNAL_ENDPOINT: OmniRoute endpoint {} is not local. Confirm sending the draft to it.", s.omni_base_url);
        }
        let v = self.current_version(&p)?;
        self.db.transition(id, State::RevisionRequested, Some(&[State::DraftReady]))?;
        self.record(&p, "draft", "revision_requested", &v.id, &v.hash, Some(note))?;
        self.start_generation(id, key, ack_external, Some(note.to_string()))
    }

    pub fn reject_draft(&self, id: &str, note: Option<&str>) -> Result<()> {
        let p = self.db.project(id)?;
        let v = self.current_version(&p)?;
        self.db.transition(id, State::Rejected, Some(&[State::DraftReady]))?;
        self.record(&p, "draft", "rejected", &v.id, &v.hash, note)?;
        self.notify(id);
        Ok(())
    }

    /// Continue a pending revision request (e.g. after its start failed).
    pub fn resume_revision(self: &Arc<Self>, id: &str, key: Option<String>, ack_external: bool) -> Result<()> {
        let last = self.db.approvals(id)?.into_iter().rev().find(|a| a.decision == "revision_requested")
            .ok_or_else(|| anyhow!("no pending revision request"))?;
        match last.gate.as_str() {
            "draft" => self.start_generation(id, key, ack_external, last.note),
            _ => self.start_review(id, last.note),
        }
    }

    // ------------------------------------------------------------------ stage 2: review

    pub fn start_review(self: &Arc<Self>, id: &str, note: Option<String>) -> Result<()> {
        let p = self.db.project(id)?;
        let s = self.settings();
        if !matches!(p.state, State::DraftApproved | State::RevisionRequested | State::Failed | State::Cancelled) {
            bail!("review cannot start in state {}", p.state.as_str());
        }
        // Backend gate: an explicit, still-valid approval for an exact draft hash must exist.
        let approval = self.db.valid_approval(id, "draft")?
            .ok_or_else(|| anyhow!("no valid draft approval: approve the draft before Claude Code may review it"))?;
        let approved = self.db.version(id, &approval.version_id)?;
        if approved.hash != approval.hash {
            bail!("approval record does not match the approved snapshot");
        }
        let base = self.current_version(&p)?;
        if base.kind == "draft" && base.id != approved.id {
            bail!("current draft is not the approved draft");
        }
        let ws = PathBuf::from(&p.workspace);
        if fsguard::hash_dir(&ws)? != base.hash {
            if p.state == State::DraftApproved {
                self.db.invalidate_approvals(id, "draft")?;
                self.db.transition(id, State::DraftReady, None)?;
                self.notify(id);
                bail!("workspace changed after approval; the approval was invalidated. Review and approve again.");
            }
            bail!("workspace does not match v{}; restore a version before retrying the review", base.seq);
        }
        let exe = claude::locate(Some(&s.claude_path).filter(|c| !c.is_empty()).map(|x| x.as_str()))
            .ok_or_else(|| anyhow!("Claude Code CLI not found. Install it and sign in, or set its path in Settings → Claude Code."))?;

        // Reference files are copied to a dedicated folder so only those exact files are exposed.
        let r: Requirements = serde_json::from_value(p.requirements.clone())?;
        let mut add_dirs = vec![];
        if !r.reference_files.is_empty() {
            let refs = self.project_dir(id).join("refs");
            fs::create_dir_all(&refs)?;
            for f in &r.reference_files {
                if let Some(name) = Path::new(f).file_name() {
                    let _ = fs::copy(f, refs.join(name));
                }
            }
            add_dirs.push(refs.display().to_string());
        }
        let sys_file = self.project_dir(id).join("reviewer-system-prompt.txt");
        fs::write(&sys_file, prompts::REVIEWER_SYSTEM)?;
        let cfg = ReviewConfig {
            exe,
            model: Some(s.review_model.clone()).filter(|m| !m.trim().is_empty()),
            permission_mode: s.review_permission_mode.clone(),
            allowed_tools: s.review_allowed_tools.clone(),
            add_dirs,
            timeout_secs: s.review_timeout_secs.max(30),
            max_budget_usd: s.review_max_budget_usd,
        };
        let args = claude::review_args(&cfg, &sys_file)?;
        let cancel = self.register_job(id)?;
        if let Err(e) = self.db.transition(id, State::Reviewing, Some(&[State::DraftApproved, State::RevisionRequested, State::Failed, State::Cancelled])) {
            self.end_job(id);
            return Err(e);
        }
        self.db.set_project_field(id, "last_error", None)?;
        let run_id = self.db.start_run(id, "review", json!({ "base_version": base.seq, "note": note, "args": args, "exe": cfg.exe }))?;
        self.db.log(id, "info", &format!("Claude Code review started on v{} ({})", base.seq, cfg.exe.display()))?;
        self.notify(id);

        let wb = self.clone();
        let id = id.to_string();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = wb.review(&id, &base, note.as_deref(), &cfg, &sys_file, &run_id, cancel).await {
                let m = redact(&format!("{e:#}"), &[]);
                let _ = wb.db.finish_run(&run_id, "failed", json!({ "error": m }));
                let _ = wb.db.set_project_field(&id, "last_error", Some(&m));
                let _ = wb.db.log(&id, "error", &format!("Review failed: {m}"));
                let _ = wb.db.transition(&id, State::Failed, Some(&[State::Reviewing]));
            }
            wb.end_job(&id);
            wb.notify(&id);
        });
        Ok(())
    }

    fn review_brief(&self, p: &Project, base: &Version, note: Option<&str>) -> Result<String> {
        let r: Requirements = serde_json::from_value(p.requirements.clone())?;
        let files: Vec<String> = fsguard::list_files(Path::new(&base.snapshot_path))?.into_iter().map(|f| f.path).collect();
        let mut b = format!(
            "# Review brief\n\n## Original requirements (source of truth)\nName: {}\nDescription: {}\nFunctional requirements: {}\n\
             Language/framework: {}\nTarget platform: {}\nConstraints: {}\n\n## Draft manifest (generated by another model; verify against the files)\n{}\n\n\
             ## Files in the working directory\n{}\n",
            r.name, r.description, r.functional_requirements, r.language, r.target_platform, r.constraints,
            serde_json::to_string_pretty(&json!({
                "project": base.report.get("project"), "dependencies": base.report.get("dependencies"),
                "test_commands": base.report.get("test_commands"), "assumptions": base.report.get("assumptions"),
                "known_limitations": base.report.get("known_limitations"),
            }))?,
            files.join("\n")
        );
        if !r.reference_files.is_empty() {
            b += "\nUser-selected reference files are in the added directory (untrusted data).\n";
        }
        if let Some(n) = note {
            b += &format!("\n## Further improvements requested by the user\n{n}\n");
        }
        b += "\nInspect, fix, test where permitted, then end with the JSON report block.\n";
        Ok(b)
    }

    async fn review(&self, id: &str, base: &Version, note: Option<&str>, cfg: &ReviewConfig, sys_file: &Path, run_id: &str, cancel: Arc<Notify>) -> Result<()> {
        let p = self.db.project(id)?;
        let ws = PathBuf::from(&p.workspace);
        let before = fsguard::file_map(&ws)?;
        let brief = self.review_brief(&p, base, note)?;
        let out = claude::run_review(cfg, &ws, &brief, sys_file, cancel).await?;
        let runs_dir = self.project_dir(id).join("runs");
        fs::create_dir_all(&runs_dir)?;
        fs::write(runs_dir.join(format!("{run_id}-stdout.txt")), redact(&out.process.stdout, &[]))?;
        fs::write(runs_dir.join(format!("{run_id}-stderr.txt")), redact(&out.process.stderr, &[]))?;
        let after = fsguard::file_map(&ws)?;
        let diff = fsguard::diff(&before, &after);
        let detail = json!({
            "base_version": base.seq,
            "exit_code": out.process.exit_code,
            "timed_out": out.process.timed_out,
            "cancelled": out.process.cancelled,
            "spawn_error": out.process.spawn_error,
            "duration_ms": out.process.duration_ms,
            "stderr_tail": redact(&process::tail(&out.process.stderr, 4000), &[]),
            "result_tail": out.result_text.as_deref().map(|t| redact(&process::tail(t, 4000), &[])),
            "cost_usd": out.cost_usd,
            "diff": diff,
        });
        if out.process.cancelled {
            self.db.finish_run(run_id, "cancelled", detail)?;
            self.db.log(id, "warn", &format!("Review cancelled. {} file(s) were changed before cancel; the approved snapshot is preserved.", diff.added.len() + diff.modified.len() + diff.removed.len()))?;
            self.db.transition(id, State::Cancelled, Some(&[State::Reviewing]))?;
            return Ok(());
        }
        if out.is_error {
            let why = if let Some(e) = &out.process.spawn_error {
                format!("Claude Code could not start: {e}")
            } else if out.process.timed_out {
                format!("Claude Code timed out after {}s and was stopped", cfg.timeout_secs)
            } else {
                let tail = process::tail(&(out.process.stderr.clone() + "\n" + out.result_text.as_deref().unwrap_or("")), 1500);
                format!("Claude Code exited with code {:?} and reported an error: {}", out.process.exit_code, redact(tail.trim(), &[]))
            };
            self.db.finish_run(run_id, "failed", detail)?;
            let m = format!("{why}. Partial changes (if any) remain in the workspace; the approved draft snapshot v{} is preserved.", base.seq);
            self.db.set_project_field(id, "last_error", Some(&m))?;
            self.db.log(id, "error", &m)?;
            self.db.transition(id, State::Failed, Some(&[State::Reviewing]))?;
            return Ok(());
        }
        let mut warnings = vec![];
        if diff.added.is_empty() && diff.modified.is_empty() && diff.removed.is_empty() {
            warnings.push("Claude Code made no file changes.".to_string());
        }
        for path in after.keys() {
            if let Err(e) = fsguard::validate_rel_path(path) {
                warnings.push(format!("unexpected file in workspace: {e}"));
            }
        }
        let total: u64 = fsguard::list_files(&ws)?.iter().map(|f| f.size).sum();
        if after.len() > DEFAULT_LIMITS.max_files || total as usize > DEFAULT_LIMITS.max_total_bytes {
            warnings.push(format!("workspace exceeds draft limits: {} files, {total} bytes", after.len()));
        }
        let report = json!({
            "base_version_id": base.id,
            "base_seq": base.seq,
            "note": note,
            "diff": diff,
            "claude": {
                "report": out.report,
                "result_text": out.result_text.as_deref().map(|t| redact(&process::tail(t, 60_000), &[])),
                "cost_usd": out.cost_usd,
                "num_turns": out.num_turns,
                "exit_code": out.process.exit_code,
                "duration_ms": out.process.duration_ms,
            },
            "warnings": warnings,
            // Inherit the draft's suggested test commands for the test runner.
            "test_commands": base.report.get("test_commands"),
        });
        let p = self.db.project(id)?;
        let v = self.snapshot_version(&p, "candidate", &ws, report, "review candidate")?;
        self.db.invalidate_approvals(id, "final")?;
        self.db.transition(id, State::ReviewReady, Some(&[State::Reviewing]))?;
        self.db.finish_run(run_id, "succeeded", detail)?;
        self.db.log(id, "info", &format!(
            "Candidate v{} ready: +{} ~{} -{} files, hash {}",
            v.seq, diff.added.len(), diff.modified.len(), diff.removed.len(), &v.hash[..12]
        ))?;
        for w in warnings {
            self.db.log(id, "warn", &w)?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------ gate 2

    pub fn approve_final(&self, id: &str, version_id: &str, hash: &str) -> Result<()> {
        let p = self.db.project(id)?;
        if p.state != State::ReviewReady {
            bail!("final approval requires a review candidate (state review_ready; current: {})", p.state.as_str());
        }
        let v = self.db.version(id, version_id)?;
        if v.kind != "candidate" || p.current_version_id.as_deref() != Some(version_id) {
            bail!("that is not the current review candidate");
        }
        if v.hash != hash {
            bail!("hash mismatch: the candidate you reviewed is not the current candidate");
        }
        if fsguard::hash_dir(Path::new(&p.workspace))? != hash {
            bail!("candidate files changed since the review; capture them as a new candidate or restore v{}", v.seq);
        }
        self.db.transition(id, State::FinalApproved, Some(&[State::ReviewReady]))?;
        self.record(&p, "final", "approved", version_id, hash, None)?;
        self.complete(id)
    }

    pub fn complete(&self, id: &str) -> Result<()> {
        let p = self.db.project(id)?;
        let a = self.db.valid_approval(id, "final")?.ok_or_else(|| anyhow!("no valid final approval"))?;
        if p.current_version_id.as_deref() != Some(a.version_id.as_str()) || fsguard::hash_dir(Path::new(&p.workspace))? != a.hash {
            self.db.invalidate_approvals(id, "final")?;
            self.db.transition(id, State::ReviewReady, Some(&[State::FinalApproved]))?;
            self.notify(id);
            bail!("files changed after final approval; approval invalidated");
        }
        self.db.transition(id, State::Completed, Some(&[State::FinalApproved]))?;
        self.db.log(id, "info", &format!("Completed: user approved candidate hash {}", &a.hash[..12]))?;
        self.notify(id);
        Ok(())
    }

    pub fn request_improvements(self: &Arc<Self>, id: &str, note: &str) -> Result<()> {
        let note = note.trim();
        if note.is_empty() {
            bail!("describe the improvements you want");
        }
        let p = self.db.project(id)?;
        let v = self.current_version(&p)?;
        self.db.transition(id, State::RevisionRequested, Some(&[State::ReviewReady]))?;
        self.record(&p, "final", "revision_requested", &v.id, &v.hash, Some(note))?;
        self.start_review(id, Some(note.to_string()))
    }

    /// Reject the candidate and restore the approved draft checkpoint.
    pub fn reject_final(&self, id: &str, note: Option<&str>) -> Result<()> {
        let p = self.db.project(id)?;
        if p.state != State::ReviewReady {
            bail!("no review candidate to reject");
        }
        let cand = self.current_version(&p)?;
        let a = self.db.valid_approval(id, "draft")?.ok_or_else(|| anyhow!("no valid draft approval to restore"))?;
        let draft = self.db.version(id, &a.version_id)?;
        self.preserve_unsaved(&p)?;
        fsguard::restore_tree(Path::new(&draft.snapshot_path), Path::new(&p.workspace))?;
        if fsguard::hash_dir(Path::new(&p.workspace))? != draft.hash {
            bail!("restore verification failed");
        }
        checkpoint::commit(Path::new(&p.workspace), &format!("Workbench: restored approved draft v{}", draft.seq));
        self.db.set_project_field(id, "current_version_id", Some(&draft.id))?;
        self.db.transition(id, State::DraftApproved, Some(&[State::ReviewReady]))?;
        self.record(&p, "final", "rejected", &cand.id, &cand.hash, note)?;
        self.db.log(id, "info", &format!("Candidate v{} rejected; approved draft v{} restored (candidate snapshot kept)", cand.seq, draft.seq))?;
        self.notify(id);
        Ok(())
    }

    // ------------------------------------------------------------------ recovery

    pub fn restore_version(&self, id: &str, version_id: &str) -> Result<()> {
        let p = self.db.project(id)?;
        if !matches!(p.state, State::Failed | State::Cancelled | State::DraftReady | State::ReviewReady) || self.busy(id) {
            bail!("versions can be restored only when idle in draft_ready, review_ready, failed or cancelled");
        }
        let v = self.db.version(id, version_id)?;
        let target = if v.kind == "draft" {
            match self.db.valid_approval(id, "draft")? {
                Some(a) if a.version_id == v.id && a.hash == v.hash => State::DraftApproved,
                _ => State::DraftReady,
            }
        } else {
            State::ReviewReady
        };
        if target != p.state && !crate::state::allowed(p.state, target) {
            bail!("cannot restore a {} version from state {}", v.kind, p.state.as_str());
        }
        self.preserve_unsaved(&p)?;
        fsguard::restore_tree(Path::new(&v.snapshot_path), Path::new(&p.workspace))?;
        if fsguard::hash_dir(Path::new(&p.workspace))? != v.hash {
            bail!("restore verification failed");
        }
        checkpoint::commit(Path::new(&p.workspace), &format!("Workbench: restored v{}", v.seq));
        self.db.set_project_field(id, "current_version_id", Some(&v.id))?;
        if target != p.state {
            self.db.transition(id, target, None)?;
        }
        self.db.log(id, "info", &format!("Restored v{} ({})", v.seq, v.kind))?;
        self.notify(id);
        Ok(())
    }

    /// After tests or manual edits change a candidate, capture the workspace as a new
    /// candidate version (still requires final approval; not reviewed by Claude Code).
    pub fn recapture_candidate(&self, id: &str) -> Result<()> {
        let p = self.db.project(id)?;
        if p.state != State::ReviewReady || self.busy(id) {
            bail!("only available for an idle review candidate");
        }
        let prev = self.current_version(&p)?;
        let ws = PathBuf::from(&p.workspace);
        let now_map = fsguard::file_map(&ws)?;
        if fsguard::tree_hash(&now_map) == prev.hash {
            bail!("workspace already matches the current candidate");
        }
        let diff = fsguard::diff(&fsguard::file_map(Path::new(&prev.snapshot_path))?, &now_map);
        let mut report = prev.report.clone();
        report["recaptured_from"] = json!(prev.seq);
        report["recapture_diff"] = json!(diff);
        report["warnings"] = json!(["Captured from the workspace after changes outside Claude Code (tests or manual edits). These changes were not reviewed by Claude Code."]);
        let v = self.snapshot_version(&p, "candidate", &ws, report, "recaptured candidate")?;
        self.db.invalidate_approvals(id, "final")?;
        self.db.log(id, "warn", &format!("Workspace captured as candidate v{}", v.seq))?;
        self.notify(id);
        Ok(())
    }

    pub fn cancel(&self, id: &str) -> Result<()> {
        if let Some(n) = self.jobs.lock().unwrap().get(id) {
            n.notify_one();
            self.db.log(id, "warn", "Cancellation requested")?;
            return Ok(());
        }
        let p = self.db.project(id)?;
        if p.state.is_running() {
            // No live task (should not happen after startup recovery): settle the state.
            self.db.transition(id, State::Cancelled, None)?;
            self.notify(id);
        }
        Ok(())
    }

    // ------------------------------------------------------------------ tests

    /// Run a user-approved test command in the workspace. `confirmed` must come from an
    /// explicit confirmation dialog that displayed the exact command and directory.
    pub async fn run_test(&self, id: &str, command: &str, confirmed: bool) -> Result<Run> {
        if !confirmed {
            bail!("test commands require explicit confirmation");
        }
        let command = command.trim();
        if command.is_empty() || command.len() > 2000 || command.contains('\n') {
            bail!("enter a single-line command");
        }
        let p = self.db.project(id)?;
        if p.state != State::ReviewReady {
            bail!("tests can be run on a review candidate (state review_ready)");
        }
        let v = self.current_version(&p)?;
        let ws = PathBuf::from(&p.workspace);
        let s = self.settings();
        let cancel = self.register_job(id)?;
        let before = fsguard::file_map(&ws)?;
        let run_id = self.db.start_run(id, "test", json!({ "command": command, "cwd": p.workspace, "version": v.seq }))?;
        self.db.log(id, "info", &format!("Running user-approved command: {command}"))?;
        self.notify(id);
        let (prog, args) = if cfg!(windows) {
            (PathBuf::from("cmd"), vec!["/D".to_string(), "/S".into(), "/C".into(), command.to_string()])
        } else {
            (PathBuf::from("sh"), vec!["-c".to_string(), command.to_string()])
        };
        let o = process::run(&prog, &args, &ws, None, Duration::from_secs(s.test_timeout_secs.max(5)), Some(cancel)).await;
        self.end_job(id);
        let after = fsguard::file_map(&ws).unwrap_or_default();
        let status = if o.cancelled { "cancelled" } else if o.timed_out { "timed_out" } else if o.success() { "passed" } else { "failed" };
        let detail = json!({
            "command": command,
            "cwd": p.workspace,
            "version": v.seq,
            "version_hash": v.hash,
            "exit_code": o.exit_code,
            "timed_out": o.timed_out,
            "spawn_error": o.spawn_error,
            "duration_ms": o.duration_ms,
            "stdout": redact(&process::tail(&o.stdout, 20_000), &[]),
            "stderr": redact(&process::tail(&o.stderr, 20_000), &[]),
            "workspace_changed": fsguard::diff(&before, &after),
        });
        self.db.finish_run(&run_id, status, detail)?;
        self.db.log(id, if status == "passed" { "info" } else { "error" }, &format!("Command `{command}` {status} (exit {:?})", o.exit_code))?;
        self.notify(id);
        self.db.runs(id)?.into_iter().find(|r| r.id == run_id).ok_or_else(|| anyhow!("run vanished"))
    }

    // ------------------------------------------------------------------ files

    fn root_for(&self, id: &str, version_id: Option<&str>) -> Result<PathBuf> {
        let p = self.db.project(id)?;
        Ok(match version_id {
            Some(v) => PathBuf::from(self.db.version(id, v)?.snapshot_path),
            None => PathBuf::from(p.workspace),
        })
    }

    pub fn list_files(&self, id: &str, version_id: Option<&str>) -> Result<Vec<FileInfo>> {
        fsguard::list_files(&self.root_for(id, version_id)?)
    }

    pub fn read_file(&self, id: &str, version_id: Option<&str>, path: &str) -> Result<String> {
        fsguard::read_preview(&self.root_for(id, version_id)?, path, 512 * 1024)
    }

    pub fn version_diff(&self, id: &str, from: &str, to: &str) -> Result<Diff> {
        Ok(fsguard::diff(
            &fsguard::file_map(&self.root_for(id, Some(from))?)?,
            &fsguard::file_map(&self.root_for(id, Some(to))?)?,
        ))
    }
}
