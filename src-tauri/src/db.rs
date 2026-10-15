//! SQLite persistence. Source files live on disk (workspace + snapshots); the DB
//! holds workflow records, approvals, hashes and run metadata only.

use crate::state::{self, State};
use anyhow::{anyhow, bail, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

pub struct Db(Mutex<Connection>);

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub requirements: serde_json::Value,
    pub workspace: String,
    pub state: State,
    pub draft_model: String,
    pub provider: String,
    pub current_version_id: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub seq: i64,
    pub kind: String, // "draft" | "candidate"
    pub hash: String,
    pub snapshot_path: String,
    pub report: serde_json::Value,
    pub git_commit: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Approval {
    pub id: String,
    pub project_id: String,
    pub version_id: String,
    pub gate: String,     // "draft" | "final"
    pub decision: String, // "approved" | "rejected" | "revision_requested"
    pub hash: String,
    pub note: Option<String>,
    pub valid: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Run {
    pub id: String,
    pub project_id: String,
    pub kind: String, // "generation" | "review" | "test"
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub detail: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub id: i64,
    pub level: String,
    pub message: String,
    pub created_at: String,
}

fn json(s: String) -> serde_json::Value {
    serde_json::from_str(&s).unwrap_or(serde_json::Value::Null)
}

fn project_row(r: &rusqlite::Row) -> rusqlite::Result<Project> {
    let st: String = r.get(4)?;
    Ok(Project {
        id: r.get(0)?,
        name: r.get(1)?,
        requirements: json(r.get(2)?),
        workspace: r.get(3)?,
        state: State::parse(&st).unwrap_or(State::Failed),
        draft_model: r.get(5)?,
        provider: r.get(6)?,
        current_version_id: r.get(7)?,
        last_error: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

const PROJECT_COLS: &str =
    "id,name,requirements,workspace,state,draft_model,provider,current_version_id,last_error,created_at,updated_at";

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS projects(
                id TEXT PRIMARY KEY, name TEXT NOT NULL, requirements TEXT NOT NULL, workspace TEXT NOT NULL,
                state TEXT NOT NULL, draft_model TEXT NOT NULL, provider TEXT NOT NULL,
                current_version_id TEXT, last_error TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS versions(
                id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), seq INTEGER NOT NULL,
                kind TEXT NOT NULL, hash TEXT NOT NULL, snapshot_path TEXT NOT NULL, report TEXT NOT NULL,
                git_commit TEXT, created_at TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS approvals(
                id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), version_id TEXT NOT NULL,
                gate TEXT NOT NULL, decision TEXT NOT NULL, hash TEXT NOT NULL, note TEXT,
                valid INTEGER NOT NULL, created_at TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS runs(
                id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), kind TEXT NOT NULL,
                status TEXT NOT NULL, started_at TEXT NOT NULL, finished_at TEXT, detail TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS events(
                id INTEGER PRIMARY KEY AUTOINCREMENT, project_id TEXT NOT NULL, level TEXT NOT NULL,
                message TEXT NOT NULL, created_at TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )?;
        Ok(Db(Mutex::new(conn)))
    }

    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- settings ----
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.c().query_row("SELECT value FROM settings WHERE key=?", [key], |r| r.get(0)).optional()?)
    }
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---- projects ----
    pub fn insert_project(&self, p: &Project) -> Result<()> {
        self.c().execute(
            &format!("INSERT INTO projects({PROJECT_COLS}) VALUES(?,?,?,?,?,?,?,?,?,?,?)"),
            params![
                p.id, p.name, p.requirements.to_string(), p.workspace, p.state.as_str(), p.draft_model,
                p.provider, p.current_version_id, p.last_error, p.created_at, p.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn project(&self, id: &str) -> Result<Project> {
        self.c()
            .query_row(&format!("SELECT {PROJECT_COLS} FROM projects WHERE id=?"), [id], project_row)
            .optional()?
            .ok_or_else(|| anyhow!("project not found: {id}"))
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let c = self.c();
        let mut st = c.prepare(&format!("SELECT {PROJECT_COLS} FROM projects ORDER BY updated_at DESC"))?;
        let rows = st.query_map([], project_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn set_project_field(&self, id: &str, field: &str, value: Option<&str>) -> Result<()> {
        // Field names are compile-time constants from this crate, never user input.
        assert!(matches!(field, "current_version_id" | "last_error" | "draft_model" | "provider"));
        self.c().execute(
            &format!("UPDATE projects SET {field}=?, updated_at=? WHERE id=?"),
            params![value, now(), id],
        )?;
        Ok(())
    }

    /// The only way state changes. Atomically checks the current state equals one of
    /// `expected_from` (when given) and that the edge is in the transition table.
    pub fn transition(&self, id: &str, to: State, expected_from: Option<&[State]>) -> Result<State> {
        let mut c = self.c();
        let tx = c.transaction()?;
        let cur: String = tx
            .query_row("SELECT state FROM projects WHERE id=?", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| anyhow!("project not found: {id}"))?;
        let from = State::parse(&cur).ok_or_else(|| anyhow!("corrupt state {cur}"))?;
        if let Some(exp) = expected_from {
            if !exp.contains(&from) {
                bail!("action not available in state '{}'", from.as_str());
            }
        }
        if !state::allowed(from, to) {
            bail!("transition {} -> {} is not allowed", from.as_str(), to.as_str());
        }
        tx.execute("UPDATE projects SET state=?, updated_at=? WHERE id=?", params![to.as_str(), now(), id])?;
        tx.execute(
            "INSERT INTO events(project_id,level,message,created_at) VALUES(?,?,?,?)",
            params![id, "state", format!("{} → {}", from.as_str(), to.as_str()), now()],
        )?;
        tx.commit()?;
        Ok(from)
    }

    // ---- versions ----
    pub fn insert_version(&self, v: &Version) -> Result<()> {
        self.c().execute(
            "INSERT INTO versions(id,project_id,seq,kind,hash,snapshot_path,report,git_commit,created_at) VALUES(?,?,?,?,?,?,?,?,?)",
            params![v.id, v.project_id, v.seq, v.kind, v.hash, v.snapshot_path, v.report.to_string(), v.git_commit, v.created_at],
        )?;
        Ok(())
    }

    pub fn versions(&self, project_id: &str) -> Result<Vec<Version>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id,project_id,seq,kind,hash,snapshot_path,report,git_commit,created_at FROM versions WHERE project_id=? ORDER BY seq",
        )?;
        let rows = st
            .query_map([project_id], |r| {
                Ok(Version {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    seq: r.get(2)?,
                    kind: r.get(3)?,
                    hash: r.get(4)?,
                    snapshot_path: r.get(5)?,
                    report: json(r.get(6)?),
                    git_commit: r.get(7)?,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn version(&self, project_id: &str, id: &str) -> Result<Version> {
        self.versions(project_id)?
            .into_iter()
            .find(|v| v.id == id)
            .ok_or_else(|| anyhow!("version not found: {id}"))
    }

    // ---- approvals ----
    pub fn insert_approval(&self, a: &Approval) -> Result<()> {
        self.c().execute(
            "INSERT INTO approvals(id,project_id,version_id,gate,decision,hash,note,valid,created_at) VALUES(?,?,?,?,?,?,?,?,?)",
            params![a.id, a.project_id, a.version_id, a.gate, a.decision, a.hash, a.note, a.valid as i64, a.created_at],
        )?;
        Ok(())
    }

    pub fn approvals(&self, project_id: &str) -> Result<Vec<Approval>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id,project_id,version_id,gate,decision,hash,note,valid,created_at FROM approvals WHERE project_id=? ORDER BY created_at",
        )?;
        let rows = st
            .query_map([project_id], |r| {
                Ok(Approval {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    version_id: r.get(2)?,
                    gate: r.get(3)?,
                    decision: r.get(4)?,
                    hash: r.get(5)?,
                    note: r.get(6)?,
                    valid: r.get::<_, i64>(7)? != 0,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Latest still-valid approval for a gate.
    pub fn valid_approval(&self, project_id: &str, gate: &str) -> Result<Option<Approval>> {
        Ok(self
            .approvals(project_id)?
            .into_iter()
            .rev()
            .find(|a| a.gate == gate && a.decision == "approved" && a.valid))
    }

    pub fn invalidate_approvals(&self, project_id: &str, gate: &str) -> Result<usize> {
        Ok(self.c().execute(
            "UPDATE approvals SET valid=0 WHERE project_id=? AND gate=? AND decision='approved' AND valid=1",
            params![project_id, gate],
        )?)
    }

    // ---- runs ----
    pub fn start_run(&self, project_id: &str, kind: &str, detail: serde_json::Value) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.c().execute(
            "INSERT INTO runs(id,project_id,kind,status,started_at,detail) VALUES(?,?,?,?,?,?)",
            params![id, project_id, kind, "running", now(), detail.to_string()],
        )?;
        Ok(id)
    }

    pub fn finish_run(&self, run_id: &str, status: &str, detail: serde_json::Value) -> Result<()> {
        self.c().execute(
            "UPDATE runs SET status=?, finished_at=?, detail=? WHERE id=?",
            params![status, now(), detail.to_string(), run_id],
        )?;
        Ok(())
    }

    pub fn runs(&self, project_id: &str) -> Result<Vec<Run>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id,project_id,kind,status,started_at,finished_at,detail FROM runs WHERE project_id=? ORDER BY started_at DESC LIMIT 100",
        )?;
        let rows = st
            .query_map([project_id], |r| {
                Ok(Run {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    kind: r.get(2)?,
                    status: r.get(3)?,
                    started_at: r.get(4)?,
                    finished_at: r.get(5)?,
                    detail: json(r.get(6)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Mark runs left "running" by a crash as interrupted.
    pub fn interrupt_running_runs(&self) -> Result<usize> {
        Ok(self.c().execute(
            "UPDATE runs SET status='interrupted', finished_at=? WHERE status='running'",
            [now()],
        )?)
    }

    // ---- events ----
    pub fn log(&self, project_id: &str, level: &str, message: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO events(project_id,level,message,created_at) VALUES(?,?,?,?)",
            params![project_id, level, message, now()],
        )?;
        Ok(())
    }

    pub fn events(&self, project_id: &str) -> Result<Vec<Event>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id,level,message,created_at FROM events WHERE project_id=? ORDER BY id DESC LIMIT 300",
        )?;
        let rows = st
            .query_map([project_id], |r| {
                Ok(Event { id: r.get(0)?, level: r.get(1)?, message: r.get(2)?, created_at: r.get(3)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
