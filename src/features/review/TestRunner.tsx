import { useState } from "react";
import { api, errText, type ProjectView, type Version } from "../../api";
import { Card, ErrorBox, Modal, fmtTime, type ModalSpec } from "../../components/ui";

export function TestRunner({ view, version }: { view: ProjectView; version: Version }) {
  const p = view.project;
  const [cmd, setCmd] = useState("");
  const [modal, setModal] = useState<ModalSpec | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const suggestions: string[] = Array.from(new Set([
    ...(version.report?.test_commands ?? []),
    ...(version.report?.claude?.report?.tests_attempted ?? []).map((t: any) => t.command).filter(Boolean),
  ]));
  const canRun = p.state === "review_ready" && !view.busy;
  const tests = view.runs.filter((r) => r.kind === "test");

  function confirm(command: string) {
    setModal({
      title: "Run this command?",
      tone: "danger",
      body: (
        <div className="kv">
          <span>Command</span><code>{command}</code>
          <span>Working directory</span><code>{p.workspace}</code>
          <span>Purpose</span><span>Run tests/build on candidate v{version.seq}</span>
          <span>Side effects</span>
          <span>Runs via <code>cmd /C</code> with your Windows user rights. It is <b>not sandboxed</b>: it may install packages,
            access the network, or modify files. Any file change makes the candidate differ from what was reviewed, and you'll need
            to capture it as a new candidate before approving.</span>
        </div>
      ),
      ack: "I have read the command and want to run it.",
      confirmLabel: "Run",
      onConfirm: () => {
        setErr(null);
        // Runs in the background; progress arrives via project-updated events.
        api.runTest(p.id, command, true).catch((e) => setErr(errText(e)));
      },
    });
  }

  return (
    <div>
      <ErrorBox error={err} onClose={() => setErr(null)} />
      <Card title="Run tests on this candidate">
        {!canRun && <p className="muted">Tests can be run when a review candidate is awaiting approval and nothing else is running.</p>}
        {suggestions.length > 0 && (
          <div className="row wrap">
            <span className="muted small">Suggested:</span>
            {suggestions.map((s) => <button key={s} className="btn ghost sm" onClick={() => setCmd(s)} disabled={!canRun}><code>{s}</code></button>)}
          </div>
        )}
        <div className="row">
          <input className="grow" value={cmd} onChange={(e) => setCmd(e.target.value)} placeholder="e.g. npm test" disabled={!canRun} />
          <button className="btn primary" disabled={!canRun || !cmd.trim()} onClick={() => confirm(cmd.trim())}>Run…</button>
          {view.busy && <button className="btn danger" onClick={() => api.cancel(p.id)}>Stop</button>}
        </div>
      </Card>
      {tests.length === 0 ? <p className="muted">No test runs yet.</p> : tests.map((t) => (
        <details key={t.id} className="card" open={t === tests[0]}>
          <summary className="row between">
            <span><code>{t.detail?.command}</code> on v{t.detail?.version}</span>
            <span><span className={`pill ${t.status}`}>{t.status}</span> exit {String(t.detail?.exit_code ?? "—")} · {fmtTime(t.started_at)}</span>
          </summary>
          {t.detail?.spawn_error && <p className="error-text">{t.detail.spawn_error}</p>}
          {t.detail?.timed_out && <p className="error-text">Timed out and was stopped.</p>}
          {t.detail?.workspace_changed && (t.detail.workspace_changed.added.length + t.detail.workspace_changed.modified.length + t.detail.workspace_changed.removed.length) > 0 && (
            <p className="warn-text">This command changed files in the workspace.</p>
          )}
          <h4>stdout</h4><pre className="code small">{t.detail?.stdout || "(empty)"}</pre>
          <h4>stderr</h4><pre className="code small">{t.detail?.stderr || "(empty)"}</pre>
        </details>
      ))}
      <Modal spec={modal} onClose={() => setModal(null)} />
    </div>
  );
}
