import type { Run, Version } from "../../api";
import { Card, List, fmtTime } from "../../components/ui";

/** Final-gate report. Separates what the app verified from what Claude Code claims. */
export function ReviewReport({ version, runs }: { version: Version; runs: Run[] }) {
  const r = version.report ?? {};
  const c = r.claude ?? {};
  const rep = c.report ?? null;
  const diff = r.recapture_diff ?? r.diff ?? { added: [], modified: [], removed: [] };
  const verified = runs.filter((x) => x.kind === "test" && x.detail?.version_hash === version.hash);
  return (
    <div className="gate gate-final">
      <div className="gate-tag candidate">Final candidate · v{version.seq}{r.recaptured_from ? ` (captured from v${r.recaptured_from})` : ""}</div>
      <Card title="Summary of improvements">
        <p className="pre">{rep?.summary ?? <span className="muted">Claude Code did not return a structured summary. See the raw output below.</span>}</p>
        <div className="kv">
          <span>Approving exactly</span><code data-testid="approve-hash">v{version.seq} · {version.hash}</code>
          <span>Based on</span><span>v{r.base_seq ?? "?"}{r.note ? ` · requested: "${r.note}"` : ""}</span>
          <span>Created</span><span>{fmtTime(version.created_at)}</span>
          <span>Claude Code run</span><span>exit {String(c.exit_code ?? "—")} · {c.duration_ms ? `${Math.round(c.duration_ms / 1000)}s` : "—"}{c.cost_usd != null ? ` · $${Number(c.cost_usd).toFixed(4)}` : ""}</span>
        </div>
      </Card>
      {r.warnings?.length > 0 && <Card title="Warnings" className="warn"><List items={r.warnings} /></Card>}

      <Card title="Files changed (measured by the app)">
        <div className="diff-cols">
          <div><h4 className="ok-text">Added ({diff.added.length})</h4><List items={diff.added} /></div>
          <div><h4 className="warn-text">Modified ({diff.modified.length})</h4><List items={diff.modified} /></div>
          <div><h4 className="error-text">Removed ({diff.removed.length})</h4><List items={diff.removed} /></div>
        </div>
      </Card>

      <Card title="Test runs executed by the workbench (verified)">
        {verified.length === 0 ? (
          <p className="warn-text">No tests have been run by the workbench on this exact candidate. Use the Tests tab to run them.</p>
        ) : (
          <table className="tbl">
            <thead><tr><th>Command</th><th>Result</th><th>Exit</th><th>When</th></tr></thead>
            <tbody>
              {verified.map((t) => (
                <tr key={t.id}><td><code>{t.detail.command}</code></td><td><span className={`pill ${t.status}`}>{t.status}</span></td><td>{String(t.detail.exit_code ?? "—")}</td><td>{fmtTime(t.started_at)}</td></tr>
              ))}
            </tbody>
          </table>
        )}
      </Card>

      <div className="grid2">
        <Card title="Bugs found and fixes attempted (Claude-reported)">
          {rep?.findings?.length ? (
            <ul className="list">
              {rep.findings.map((f: any, i: number) => (
                <li key={i}><span className={`pill sev-${f.severity}`}>{f.severity}</span> {f.description} {f.fixed ? <span className="ok-text">(fixed)</span> : <span className="warn-text">(not fixed)</span>}</li>
              ))}
            </ul>
          ) : <p className="muted">None reported.</p>}
        </Card>
        <Card title="Tests Claude Code says it ran (unverified claims)">
          {rep?.tests_attempted?.length ? (
            <ul className="list">
              {rep.tests_attempted.map((t: any, i: number) => (
                <li key={i}><code>{t.command}</code> — {t.ran ? (t.passed === true ? "reported passing" : t.passed === false ? "reported failing" : "ran, result unclear") : "not run"}</li>
              ))}
            </ul>
          ) : <p className="muted">None reported.</p>}
        </Card>
        <Card title="Tests not run"><List items={rep?.tests_not_run?.map((t: any) => `${t.command}: ${t.reason}`)} /></Card>
        <Card title="Known limitations & unresolved issues"><List items={rep?.remaining_risks} /></Card>
      </div>
      {c.result_text && (
        <details className="card">
          <summary>Raw Claude Code final message</summary>
          <pre className="code">{c.result_text}</pre>
        </details>
      )}
    </div>
  );
}
