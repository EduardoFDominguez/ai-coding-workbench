// Typed wrappers over the Rust backend commands. All workflow enforcement lives in
// the backend; the UI only reflects state and requests actions.
import { invoke } from "@tauri-apps/api/core";

export type WorkflowState =
  | "draft" | "generating" | "draft_ready" | "draft_approved" | "reviewing" | "review_ready"
  | "final_approved" | "completed" | "revision_requested" | "rejected" | "failed" | "cancelled";

export interface Requirements {
  name: string;
  description: string;
  functional_requirements: string;
  language: string;
  target_platform: string;
  constraints: string;
  reference_files: string[];
  draft_model: string;
  instructions: string;
}

export interface Project {
  id: string;
  name: string;
  requirements: Requirements;
  workspace: string;
  state: WorkflowState;
  draft_model: string;
  provider: string;
  current_version_id: string | null;
  last_error: string | null;
  created_at: string;
  updated_at: string;
}

export interface Diff { added: string[]; modified: string[]; removed: string[] }

export interface Version {
  id: string;
  seq: number;
  kind: "draft" | "candidate";
  hash: string;
  snapshot_path: string;
  report: any;
  git_commit: string | null;
  created_at: string;
}

export interface Approval {
  id: string;
  version_id: string;
  gate: "draft" | "final";
  decision: "approved" | "rejected" | "revision_requested";
  hash: string;
  note: string | null;
  valid: boolean;
  created_at: string;
}

export interface Run {
  id: string;
  kind: "generation" | "review" | "test";
  status: string;
  started_at: string;
  finished_at: string | null;
  detail: any;
}

export interface LogEvent { id: number; level: string; message: string; created_at: string }
export interface FileInfo { path: string; size: number }

export interface ProjectView {
  project: Project;
  versions: Version[];
  approvals: Approval[];
  runs: Run[];
  events: LogEvent[];
  files: FileInfo[];
  workspace_hash: string | null;
  integrity: string | null;
  git_log: string[];
  busy: boolean;
}

export interface Settings {
  projects_root: string;
  omni_base_url: string;
  omni_model: string;
  connect_timeout_secs: number;
  request_timeout_secs: number;
  max_retries: number;
  temperature: number | null;
  max_tokens: number | null;
  claude_path: string;
  review_model: string;
  review_permission_mode: string;
  review_allowed_tools: string;
  review_timeout_secs: number;
  review_max_budget_usd: number | null;
  test_timeout_secs: number;
}

export interface ClaudeInfo {
  found: boolean;
  path: string | null;
  version: string | null;
  logged_in: boolean | null;
  auth_method: string | null;
  api_provider: string | null;
  error: string | null;
}

export interface ConnectionResult {
  ok: boolean;
  models?: string[];
  error?: { kind: string; message: string };
  message?: string;
  latency_ms: number;
  local: boolean;
  has_key: boolean;
}

export const api = {
  getSettings: () => invoke<{ settings: Settings; data_dir: string; git: boolean }>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  setApiKey: (key: string) => invoke<void>("set_api_key", { key }),
  hasApiKey: () => invoke<boolean>("has_api_key"),
  testConnection: (settings: Settings) => invoke<ConnectionResult>("omni_test_connection", { settings }),
  claudeDetect: (path: string | null) => invoke<ClaudeInfo>("claude_detect", { path }),

  createProject: (req: Requirements) => invoke<Project>("create_project", { req }),
  listProjects: () => invoke<Project[]>("list_projects"),
  getProject: (id: string) => invoke<ProjectView>("get_project", { id }),
  updateDraftModel: (id: string, model: string) => invoke<void>("update_draft_model", { id, model }),

  startGeneration: (id: string, ackExternal: boolean) => invoke<void>("start_generation", { id, ackExternal }),
  approveDraft: (id: string, versionId: string, hash: string) => invoke<void>("approve_draft", { id, versionId, hash }),
  requestDraftRevision: (id: string, note: string, ackExternal: boolean) =>
    invoke<void>("request_draft_revision", { id, note, ackExternal }),
  rejectDraft: (id: string, note: string | null) => invoke<void>("reject_draft", { id, note }),
  resumeRevision: (id: string, ackExternal: boolean) => invoke<void>("resume_revision", { id, ackExternal }),
  startReview: (id: string) => invoke<void>("start_review", { id }),
  approveFinal: (id: string, versionId: string, hash: string) => invoke<void>("approve_final", { id, versionId, hash }),
  completeProject: (id: string) => invoke<void>("complete_project", { id }),
  requestImprovements: (id: string, note: string) => invoke<void>("request_improvements", { id, note }),
  rejectFinal: (id: string, note: string | null) => invoke<void>("reject_final", { id, note }),
  restoreVersion: (id: string, versionId: string) => invoke<void>("restore_version", { id, versionId }),
  recaptureCandidate: (id: string) => invoke<void>("recapture_candidate", { id }),
  cancel: (id: string) => invoke<void>("cancel", { id }),
  runTest: (id: string, command: string, confirmed: boolean) => invoke<Run>("run_test", { id, command, confirmed }),

  listFiles: (id: string, versionId: string | null) => invoke<FileInfo[]>("list_files", { id, versionId }),
  readFile: (id: string, versionId: string | null, path: string) => invoke<string>("read_file", { id, versionId, path }),
  versionDiff: (id: string, from: string, to: string) => invoke<Diff>("version_diff", { id, from, to }),
};

export function errText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : JSON.stringify(e);
}
