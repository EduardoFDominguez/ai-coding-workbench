import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errText, type ClaudeInfo, type ConnectionResult, type Settings } from "../../api";
import { Card, ErrorBox, Spinner } from "../../components/ui";
import { isLocalUrl } from "../../lib/url";

function num(v: string): number | null {
  return v.trim() === "" || Number.isNaN(Number(v)) ? null : Number(v);
}

export function SettingsPage() {
  const [s, setS] = useState<Settings | null>(null);
  const [meta, setMeta] = useState<{ data_dir: string; git: boolean } | null>(null);
  const [hasKey, setHasKey] = useState(false);
  const [keyInput, setKeyInput] = useState("");
  const [conn, setConn] = useState<ConnectionResult | null>(null);
  const [claude, setClaude] = useState<ClaudeInfo | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    api.getSettings().then(({ settings, data_dir, git }) => { setS(settings); setMeta({ data_dir, git }); });
    api.hasApiKey().then(setHasKey);
  }, []);
  if (!s) return <div className="page"><Spinner /></div>;

  const set = <K extends keyof Settings>(k: K, v: Settings[K]) => setS({ ...s, [k]: v });
  const text = (k: keyof Settings) => ({ value: (s[k] ?? "") as string | number, onChange: (e: { target: { value: string } }) => set(k, e.target.value as never) });
  const numeric = (k: keyof Settings, required = true) => ({
    type: "number", value: s[k] === null ? "" : (s[k] as number),
    onChange: (e: { target: { value: string } }) => set(k, (required ? Number(e.target.value) : num(e.target.value)) as never),
  });

  async function run(label: string, f: () => Promise<void>) {
    setBusy(label); setErr(null); setMsg(null);
    try { await f(); } catch (e) { setErr(errText(e)); } finally { setBusy(null); }
  }

  return (
    <div className="page">
      <h1>Settings</h1>
      <ErrorBox error={err} onClose={() => setErr(null)} />
      {msg && <div className="ok-box">{msg}</div>}
      <div className="grid2">
        <Card title="OmniRoute (draft generation)">
          <label className="field"><span>Base URL</span><input {...text("omni_base_url")} /></label>
          {!isLocalUrl(s.omni_base_url) && <p className="warn-text small">External endpoint: project data will leave this computer. You'll be asked to confirm each time.</p>}
          <label className="field"><span>Default draft model</span><input list="omni-models" {...text("omni_model")} placeholder="Enter manually or test connection to discover" />
            <datalist id="omni-models">{conn?.models?.map((m) => <option key={m} value={m} />)}</datalist></label>
          <div className="grid3">
            <label className="field"><span>Connect timeout (s)</span><input {...numeric("connect_timeout_secs")} /></label>
            <label className="field"><span>Request timeout (s)</span><input {...numeric("request_timeout_secs")} /></label>
            <label className="field"><span>Max retries (≤5)</span><input {...numeric("max_retries")} /></label>
            <label className="field"><span>Temperature</span><input {...numeric("temperature", false)} placeholder="model default" /></label>
            <label className="field"><span>Max tokens</span><input {...numeric("max_tokens", false)} placeholder="model default" /></label>
          </div>
          <label className="field"><span>API key {hasKey ? <span className="ok-text">(stored in Windows Credential Manager)</span> : <span className="muted">(not set)</span>}</span>
            <div className="row">
              <input className="grow" type="password" value={keyInput} onChange={(e) => setKeyInput(e.target.value)} placeholder={hasKey ? "•••••••• (enter to replace)" : "Paste key"} autoComplete="off" />
              <button className="btn ghost" disabled={!keyInput.trim() || !!busy} onClick={() => run("key", async () => { await api.setApiKey(keyInput); setKeyInput(""); setHasKey(true); setMsg("API key saved to Credential Manager."); })}>Save key</button>
              {hasKey && <button className="btn ghost" disabled={!!busy} onClick={() => run("key", async () => { await api.setApiKey(""); setHasKey(false); setMsg("API key removed."); })}>Remove</button>}
            </div>
          </label>
          <div className="row">
            <button className="btn" disabled={!!busy} onClick={() => run("conn", async () => setConn(await api.testConnection(s)))}>{busy === "conn" && <Spinner />} Test Connection</button>
            {conn && (conn.ok
              ? <span className="ok-text">Connected in {conn.latency_ms} ms · {conn.models?.length ?? 0} models</span>
              : <span className="error-text">[{conn.error?.kind}] {conn.message}</span>)}
          </div>
        </Card>

        <Card title="Claude Code (review)">
          <label className="field"><span>Executable path (blank = auto-detect)</span>
            <div className="row">
              <input className="grow" {...text("claude_path")} placeholder="auto-detect from PATH" />
              <button className="btn ghost" onClick={async () => { const f = await open({ multiple: false, directory: false, title: "Select claude executable" }); if (typeof f === "string") set("claude_path", f); }}>Browse…</button>
            </div>
          </label>
          <div className="row">
            <button className="btn" disabled={!!busy} onClick={() => run("claude", async () => setClaude(await api.claudeDetect(s.claude_path || null)))}>{busy === "claude" && <Spinner />} Run availability check</button>
            <span className="muted small">Runs <code>claude --version</code> and <code>claude auth status</code> only; no model call.</span>
          </div>
          {claude && (
            <div className="kv">
              <span>Detected</span><span className={claude.found ? "ok-text" : "error-text"}>{claude.found ? "yes" : "no"}</span>
              <span>Location</span><code>{claude.path ?? "—"}</code>
              <span>Version</span><span>{claude.version ?? "—"}</span>
              <span>Authenticated</span><span className={claude.logged_in ? "ok-text" : "warn-text"}>{claude.logged_in == null ? "unknown" : claude.logged_in ? `yes (${claude.auth_method ?? "?"}, ${claude.api_provider ?? "?"})` : "no: run `claude` in a terminal to sign in"}</span>
              {claude.error && (<><span>Problem</span><span className="error-text">{claude.error}</span></>)}
            </div>
          )}
          <label className="field"><span>Review model (separate from draft model; blank = Claude Code default)</span><input {...text("review_model")} placeholder="e.g. sonnet, opus" /></label>
          <label className="field"><span>Permission mode</span>
            <select value={s.review_permission_mode} onChange={(e) => set("review_permission_mode", e.target.value)}>
              <option value="acceptEdits">acceptEdits: edit files in the workspace; other actions need an allow rule</option>
              <option value="default">default: only allow-listed tools</option>
              <option value="plan">plan: read-only analysis, no edits</option>
            </select>
          </label>
          <label className="field"><span>Allowed tools (comma-separated Claude Code rules)</span><input {...text("review_allowed_tools")} />
            <em className="muted small">Add e.g. <code>Bash(npm test:*)</code> or <code>Bash(cargo test:*)</code> to let Claude Code run tests. Anything that would prompt is denied in headless runs. Permission bypass is never used.</em></label>
          <div className="grid3">
            <label className="field"><span>Review timeout (s)</span><input {...numeric("review_timeout_secs")} /></label>
            <label className="field"><span>Max budget USD</span><input {...numeric("review_max_budget_usd", false)} placeholder="none" /></label>
            <label className="field"><span>Test timeout (s)</span><input {...numeric("test_timeout_secs")} /></label>
          </div>
        </Card>

        <Card title="Storage">
          <label className="field"><span>Generated projects root</span>
            <div className="row">
              <input className="grow" {...text("projects_root")} />
              <button className="btn ghost" onClick={async () => { const d = await open({ directory: true, multiple: false }); if (typeof d === "string") set("projects_root", d); }}>Browse…</button>
            </div>
          </label>
          <p className="small muted">App data (database, immutable snapshots, logs): <code>{meta?.data_dir}</code></p>
          <p className="small muted">Git checkpoints: {meta?.git ? "available" : "git not found; snapshot versioning only"}</p>
        </Card>
      </div>
      <div className="row end sticky-actions">
        <button className="btn primary" disabled={!!busy} onClick={() => run("save", async () => { await api.saveSettings(s); setMsg("Settings saved."); })}>Save Settings</button>
      </div>
    </div>
  );
}
