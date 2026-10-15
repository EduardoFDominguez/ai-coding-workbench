import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errText, type ProjectView, type Version } from "../../api";
import { Card, Empty, ErrorBox, Modal, Spinner, StateBadge, fmtTime, shortHash, type ModalSpec } from "../../components/ui";
import { FileBrowser } from "../../components/FileBrowser";
import { isLocalUrl } from "../../lib/url";
import { actionsFor, type ActionKey } from "./actions";
import { DraftGate } from "./DraftGate";
import { ReviewReport } from "../review/ReviewReport";
import { TestRunner } from "../review/TestRunner";

type Tab = "gate" | "files" | "tests" | "versions" | "activity" | "requirements";

const STAGES = ["Describe", "Draft", "Draft approval", "Claude review", "Final approval", "Complete"];
function stageIndex(s: string): number {
  return ({ draft: 0, generating: 1, revision_requested: 1, draft_ready: 2, draft_approved: 3, reviewing: 3, review_ready: 4, final_approved: 5, completed: 5 } as Record<string, number>)[s] ?? -1;
}

export function ProjectDetail({ id, initialError, onOpenSettings }: { id: string; initialError?: string | null; onOpenSettings: () => void }) {
  const [view, setView] = useState<ProjectView | null>(null);
  const [tab, setTab] = useState<Tab>("gate");
  const [err, setErr] = useState<string | null>(initialError ?? null);
  const [modal, setModal] = useState<ModalSpec | null>(null);
  const [external, setExternal] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  const load = useCallback(() => api.getProject(id).then(setView).catch((e) => setErr(errText(e))), [id]);

  useEffect(() => { load(); }, [load]);
  useEffect(() => {
    const un = listen<string>("project-updated", (e) => { if (e.payload === id) load(); });
    return () => { un.then((f) => f()); };
  }, [id, load]);
  // Fallback refresh while something runs, in case an event is missed.
  useEffect(() => {
    if (!view?.busy && !["generating", "reviewing"].includes(view?.project.state ?? "")) return;
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, [view?.busy, view?.project.state, load]);
  useEffect(() => {
    api.getSettings().then(({ settings }) => setExternal(isLocalUrl(settings.omni_base_url) ? null : settings.omni_base_url));
  }, []);

  if (!view) return <div className="page"><ErrorBox error={err} />{!err && <Spinner />}</div>;
  const p = view.project;
  const current: Version | undefined = view.versions.find((v) => v.id === p.current_version_id);
  const lastDraft = [...view.versions].reverse().find((v) => v.kind === "draft");
  const lastCand = [...view.versions].reverse().find((v) => v.kind === "candidate");
  const running = view.busy || p.state === "generating" || p.state === "reviewing";

  async function act(f: () => Promise<unknown>) {
    setPending(true);
    setErr(null);
    try { await f(); } catch (e) { setErr(errText(e)); } finally { setPending(false); load(); }
  }

  const extAck = external ? `I understand project data will be sent to ${external}.` : undefined;

  function onAction(k: ActionKey) {
    switch (k) {
      case "generate":
      case "retry_generation":
        if (external) setModal({ title: "Send to external endpoint?", body: <p>Requirements and reference files go to <code>{external}</code>.</p>, ack: extAck, confirmLabel: "Generate", onConfirm: () => api.startGeneration(id, true) });
        else act(() => api.startGeneration(id, false));
        return;
      case "cancel":
        act(() => api.cancel(id));
        return;
      case "approve_draft":
        if (!current) return;
        setModal({
          title: "Approve this draft and send it to Claude Code?",
          body: (
            <div className="kv">
              <span>Draft</span><code>v{current.seq} · {current.hash}</code>
              <span>Then</span><span>Claude Code runs in <code>{p.workspace}</code> with your configured permissions (Settings → Claude Code).</span>
            </div>
          ),
          ack: `I reviewed draft v${current.seq} and approve exactly this version.`,
          confirmLabel: "Approve & Start Review",
          onConfirm: async () => {
            await api.approveDraft(id, current.id, current.hash);
            // Approval is recorded even if the review cannot start; the error is then shown.
            await api.startReview(id).catch((e) => { setErr(`Draft approved, but the review did not start: ${errText(e)}`); });
            load();
          },
        });
        return;
      case "revise_draft":
        setModal({
          title: "Request a draft revision",
          body: <p>The current draft (v{current?.seq}) is preserved. A new draft version will be generated through OmniRoute.</p>,
          input: { label: "What should change?", required: true },
          ack: extAck,
          confirmLabel: "Request Revision",
          onConfirm: (note) => api.requestDraftRevision(id, note, !!external),
        });
        return;
      case "reject_draft":
        setModal({ title: "Reject this draft?", tone: "danger", body: <p>The pipeline stops. The project and all versions are kept.</p>, input: { label: "Reason (optional)", required: false }, confirmLabel: "Reject Draft", onConfirm: (n) => api.rejectDraft(id, n || null) });
        return;
      case "resume_revision":
        act(() => api.resumeRevision(id, !!external));
        return;
      case "start_review":
      case "retry_review":
        act(() => api.startReview(id));
        return;
      case "approve_final":
        if (!current) return;
        setModal({
          title: "Approve the final version?",
          body: (
            <div className="kv">
              <span>Candidate</span><code>v{current.seq} · {current.hash}</code>
              <span>Means</span><span>You accept this candidate. It does not guarantee the software is free of defects.</span>
            </div>
          ),
          ack: `I reviewed candidate v${current.seq} and approve exactly this version.`,
          confirmLabel: "Approve Final Version",
          onConfirm: () => api.approveFinal(id, current.id, current.hash),
        });
        return;
      case "request_improvements":
        setModal({ title: "Request further improvements", body: <p>Claude Code will review candidate v{current?.seq} again with your instructions. The current candidate is preserved.</p>, input: { label: "What should be improved?", required: true }, confirmLabel: "Send to Claude Code", onConfirm: (n) => api.requestImprovements(id, n) });
        return;
      case "reject_final":
        setModal({ title: "Reject candidate and restore the approved draft?", tone: "danger", body: <p>The workspace is restored to the approved draft. Candidate v{current?.seq} stays in version history.</p>, input: { label: "Reason (optional)", required: false }, confirmLabel: "Reject & Restore", onConfirm: (n) => api.rejectFinal(id, n || null) });
        return;
      case "recapture":
        setModal({ title: "Capture workspace as a new candidate?", body: <p>Files changed after the review (e.g. by tests or manual edits). The new candidate is <b>not</b> reviewed by Claude Code and still needs your final approval.</p>, confirmLabel: "Capture", onConfirm: () => api.recaptureCandidate(id) });
        return;
      case "complete":
        act(() => api.completeProject(id));
        return;
    }
  }

  const actions = actionsFor(view);
  const si = stageIndex(p.state);

  return (
    <div className="page">
      <header className="detail-h">
        <div>
          <h1>{p.name}</h1>
          <div className="row wrap small muted">
            <StateBadge state={p.state} />
            <span>Draft model <code>{p.draft_model || "—"}</code></span>
            <span>Draft {fmtTime(lastDraft?.created_at)}</span>
            <span>Review {fmtTime(lastCand?.created_at)}</span>
          </div>
          <div className="small muted">Workspace <code>{p.workspace}</code></div>
        </div>
      </header>

      <ol className="stages">
        {STAGES.map((s, i) => <li key={s} className={i < si ? "done" : i === si ? "now" : ""}>{s}</li>)}
      </ol>

      <ErrorBox error={err} onClose={() => setErr(null)} />
      {p.last_error && ["failed", "cancelled", "draft_approved"].includes(p.state) && (
        <div className="error-box" role="alert">
          <pre>{p.last_error}</pre>
          {/claude code/i.test(p.last_error) && <button className="btn ghost sm" onClick={onOpenSettings}>Open Claude Code settings</button>}
        </div>
      )}
      {view.integrity && <div className="warn-box">{view.integrity}</div>}

      <div className="actions row wrap">
        {running && <span className="row"><Spinner /> {p.state === "reviewing" ? "Claude Code is reviewing…" : p.state === "generating" ? "Generating draft via OmniRoute…" : "Running…"}</span>}
        {actions.map((a) => (
          <button key={a.key} className={`btn ${a.tone}`} disabled={pending || (view.busy && a.key !== "cancel")} onClick={() => onAction(a.key)}>{a.label}</button>
        ))}
        {actions.length === 0 && p.state === "completed" && <span className="ok-text">Completed: you approved candidate {shortHash(current?.hash)}.</span>}
      </div>

      <nav className="tabs">
        {(["gate", "files", "tests", "versions", "activity", "requirements"] as Tab[]).map((t) => (
          <button key={t} className={tab === t ? "on" : ""} onClick={() => setTab(t)}>
            {{ gate: current?.kind === "candidate" ? "Review report" : "Draft", files: "Files", tests: "Tests", versions: `Versions (${view.versions.length})`, activity: "Activity", requirements: "Requirements" }[t]}
          </button>
        ))}
      </nav>

      {tab === "gate" && (!current ? (
        <Empty title={running ? "Working…" : "No draft yet"}>{running ? <Spinner /> : <p className="muted">Generate a first draft to begin.</p>}</Empty>
      ) : current.kind === "draft" ? <DraftGate version={current} /> : <ReviewReport version={current} runs={view.runs} />)}

      {tab === "files" && (
        <FileBrowser
          projectId={id}
          versions={view.versions}
          initialVersionId={null}
          refreshKey={p.updated_at}
          marks={current?.kind === "candidate" ? current.report?.diff : undefined}
        />
      )}

      {tab === "tests" && (current?.kind === "candidate" ? <TestRunner view={view} version={current} /> : <Empty title="No candidate yet"><p className="muted">Tests run on Claude Code review candidates.</p></Empty>)}

      {tab === "versions" && (
        <Card title="Version history (immutable snapshots)">
          <table className="tbl">
            <thead><tr><th>Version</th><th>Kind</th><th>Hash</th><th>Git</th><th>Created</th><th>Approvals</th><th /></tr></thead>
            <tbody>
              {[...view.versions].reverse().map((v) => {
                const appr = view.approvals.filter((a) => a.version_id === v.id);
                const canRestore = ["failed", "cancelled", "draft_ready", "review_ready"].includes(p.state) && !view.busy && (v.id !== p.current_version_id || !!view.integrity);
                return (
                  <tr key={v.id} className={v.id === p.current_version_id ? "cur" : ""}>
                    <td>v{v.seq}{v.id === p.current_version_id && " (current)"}</td>
                    <td><span className={`gate-tag sm ${v.kind}`}>{v.kind}</span></td>
                    <td><code title={v.hash}>{shortHash(v.hash)}</code></td>
                    <td><code>{v.git_commit?.slice(0, 8) ?? "—"}</code></td>
                    <td>{fmtTime(v.created_at)}</td>
                    <td className="small">{appr.map((a) => <div key={a.id}>{a.gate}: {a.decision}{a.decision === "approved" && !a.valid ? " (invalidated)" : ""}</div>)}</td>
                    <td>{canRestore && <button className="btn ghost sm" onClick={() => setModal({ title: `Restore v${v.seq}?`, body: <p>The workspace is replaced with this snapshot. Unsaved workspace changes are first preserved as a recovery copy.</p>, confirmLabel: "Restore", onConfirm: () => api.restoreVersion(id, v.id) })}>Restore</button>}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {view.git_log.length > 0 && (<><h4>Git checkpoints</h4><pre className="code small">{view.git_log.join("\n")}</pre></>)}
        </Card>
      )}

      {tab === "activity" && (
        <div className="grid2">
          <Card title="Runs">
            {view.runs.length === 0 ? <p className="muted">No runs yet.</p> : view.runs.map((r) => (
              <details key={r.id} className="run">
                <summary className="row between"><span>{r.kind}</span><span><span className={`pill ${r.status}`}>{r.status}</span> {fmtTime(r.started_at)}</span></summary>
                <pre className="code small">{JSON.stringify(r.detail, null, 2)}</pre>
              </details>
            ))}
          </Card>
          <Card title="Activity log">
            <ul className="log">
              {view.events.map((e) => <li key={e.id} className={`lv-${e.level}`}><span className="muted small">{fmtTime(e.created_at)}</span> {e.message}</li>)}
            </ul>
          </Card>
        </div>
      )}

      {tab === "requirements" && (
        <Card title="Original requirements">
          <div className="kv">
            <span>Description</span><p className="pre">{p.requirements.description}</p>
            <span>Functional requirements</span><p className="pre">{p.requirements.functional_requirements || "—"}</p>
            <span>Language / framework</span><span>{p.requirements.language || "—"}</span>
            <span>Target platform</span><span>{p.requirements.target_platform || "—"}</span>
            <span>Constraints</span><p className="pre">{p.requirements.constraints || "—"}</p>
            <span>Instructions</span><p className="pre">{p.requirements.instructions || "—"}</p>
            <span>Reference files</span><span>{p.requirements.reference_files.length ? p.requirements.reference_files.map((f) => <div key={f}><code className="small">{f}</code></div>) : "—"}</span>
            <span>Provider</span><code>{p.provider}</code>
          </div>
        </Card>
      )}

      <Modal spec={modal} onClose={() => { setModal(null); load(); }} />
    </div>
  );
}
