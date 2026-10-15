pub mod checkpoint;
pub mod claude;
pub mod db;
pub mod fsguard;
pub mod manifest;
pub mod omniroute;
pub mod process;
pub mod prompts;
pub mod redact;
pub mod state;
pub mod workflow;

use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{Emitter, Manager, State as TState};
use workflow::{Requirements, Settings, Workbench};

type Wb<'a> = TState<'a, Arc<Workbench>>;
type R<T> = Result<T, String>;

fn e<E: std::fmt::Display>(err: E) -> String {
    format!("{err:#}")
}

// ---- credentials: Windows Credential Manager via keyring; never returned to the UI ----
const KEY_SERVICE: &str = "ai-coding-workbench";
const KEY_USER: &str = "omniroute-api-key";

fn api_key() -> Option<String> {
    keyring::Entry::new(KEY_SERVICE, KEY_USER).ok()?.get_password().ok().filter(|k| !k.is_empty())
}

#[tauri::command]
fn set_api_key(key: String) -> R<()> {
    let entry = keyring::Entry::new(KEY_SERVICE, KEY_USER).map_err(e)?;
    if key.trim().is_empty() {
        let _ = entry.delete_credential();
        Ok(())
    } else {
        entry.set_password(key.trim()).map_err(e)
    }
}

// async: keeps Credential Manager and git calls off the UI thread.
#[tauri::command]
async fn has_api_key() -> bool {
    api_key().is_some()
}

// ---- settings & diagnostics ----
#[tauri::command]
async fn get_settings(wb: Wb<'_>) -> R<Value> {
    Ok(json!({ "settings": wb.settings(), "data_dir": wb.data_dir, "git": checkpoint::available() }))
}

#[tauri::command]
fn save_settings(wb: Wb, settings: Settings) -> R<()> {
    wb.save_settings(&settings).map_err(e)
}

#[tauri::command]
async fn omni_test_connection(settings: Settings) -> Value {
    let key = api_key();
    let started = std::time::Instant::now();
    let r = omniroute::list_models(&settings.omni(&settings.omni_model), key.as_deref()).await;
    let ms = started.elapsed().as_millis();
    let local = omniroute::is_local(&settings.omni_base_url);
    match r {
        Ok(models) => json!({ "ok": true, "models": models, "latency_ms": ms, "local": local, "has_key": key.is_some() }),
        Err(err) => json!({
            "ok": false, "error": err, "message": redact::redact(&err.to_string(), &key.iter().map(String::as_str).collect::<Vec<_>>()),
            "latency_ms": ms, "local": local, "has_key": key.is_some()
        }),
    }
}

#[tauri::command]
async fn claude_detect(path: Option<String>) -> claude::ClaudeInfo {
    claude::detect(path.as_deref()).await
}

// ---- projects ----
#[tauri::command]
fn create_project(wb: Wb, req: Requirements) -> R<db::Project> {
    wb.create_project(req).map_err(e)
}

#[tauri::command]
fn list_projects(wb: Wb) -> R<Vec<db::Project>> {
    wb.db.projects().map_err(e)
}

#[tauri::command]
fn get_project(wb: Wb, id: String) -> R<workflow::ProjectView> {
    wb.view(&id).map_err(e)
}

#[tauri::command]
fn update_draft_model(wb: Wb, id: String, model: String) -> R<()> {
    wb.update_draft_model(&id, &model).map_err(e)
}

#[tauri::command]
fn start_generation(wb: Wb, id: String, ack_external: bool) -> R<()> {
    wb.start_generation(&id, api_key(), ack_external, None).map_err(e)
}

#[tauri::command]
fn approve_draft(wb: Wb, id: String, version_id: String, hash: String) -> R<()> {
    wb.approve_draft(&id, &version_id, &hash).map_err(e)
}

#[tauri::command]
fn request_draft_revision(wb: Wb, id: String, note: String, ack_external: bool) -> R<()> {
    wb.request_draft_revision(&id, &note, api_key(), ack_external).map_err(e)
}

#[tauri::command]
fn reject_draft(wb: Wb, id: String, note: Option<String>) -> R<()> {
    wb.reject_draft(&id, note.as_deref()).map_err(e)
}

#[tauri::command]
fn resume_revision(wb: Wb, id: String, ack_external: bool) -> R<()> {
    wb.resume_revision(&id, api_key(), ack_external).map_err(e)
}

#[tauri::command]
fn start_review(wb: Wb, id: String) -> R<()> {
    wb.start_review(&id, None).map_err(e)
}

#[tauri::command]
fn approve_final(wb: Wb, id: String, version_id: String, hash: String) -> R<()> {
    wb.approve_final(&id, &version_id, &hash).map_err(e)
}

#[tauri::command]
fn complete_project(wb: Wb, id: String) -> R<()> {
    wb.complete(&id).map_err(e)
}

#[tauri::command]
fn request_improvements(wb: Wb, id: String, note: String) -> R<()> {
    wb.request_improvements(&id, &note).map_err(e)
}

#[tauri::command]
fn reject_final(wb: Wb, id: String, note: Option<String>) -> R<()> {
    wb.reject_final(&id, note.as_deref()).map_err(e)
}

#[tauri::command]
fn restore_version(wb: Wb, id: String, version_id: String) -> R<()> {
    wb.restore_version(&id, &version_id).map_err(e)
}

#[tauri::command]
fn recapture_candidate(wb: Wb, id: String) -> R<()> {
    wb.recapture_candidate(&id).map_err(e)
}

#[tauri::command]
fn cancel(wb: Wb, id: String) -> R<()> {
    wb.cancel(&id).map_err(e)
}

#[tauri::command]
async fn run_test(wb: Wb<'_>, id: String, command: String, confirmed: bool) -> R<db::Run> {
    wb.run_test(&id, &command, confirmed).await.map_err(e)
}

#[tauri::command]
fn list_files(wb: Wb, id: String, version_id: Option<String>) -> R<Vec<fsguard::FileInfo>> {
    wb.list_files(&id, version_id.as_deref()).map_err(e)
}

#[tauri::command]
fn read_file(wb: Wb, id: String, version_id: Option<String>, path: String) -> R<String> {
    wb.read_file(&id, version_id.as_deref(), &path).map_err(e)
}

#[tauri::command]
fn version_diff(wb: Wb, id: String, from: String, to: String) -> R<fsguard::Diff> {
    wb.version_diff(&id, &from, &to).map_err(e)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let handle = app.handle().clone();
            let wb = Workbench::new(
                data_dir,
                Box::new(move |id| {
                    let _ = handle.emit("project-updated", id.to_string());
                }),
            )?;
            app.manage(wb);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_api_key, has_api_key, get_settings, save_settings, omni_test_connection, claude_detect,
            create_project, list_projects, get_project, update_draft_model, start_generation, approve_draft,
            request_draft_revision, reject_draft, resume_revision, start_review, approve_final, complete_project,
            request_improvements, reject_final, restore_version, recapture_candidate, cancel, run_test,
            list_files, read_file, version_diff
        ])
        .run(tauri::generate_context!())
        .expect("error while running AI Coding Workbench");
}
