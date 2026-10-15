import type { Version } from "../../api";
import { Card, List, fmtTime } from "../../components/ui";

export function DraftGate({ version }: { version: Version }) {
  const r = version.report ?? {};
  return (
    <div className="gate gate-draft">
      <div className="gate-tag draft">Initial draft · v{version.seq}</div>
      <Card title={r.project?.name ?? "Draft"}>
        <p>{r.project?.summary || <span className="muted">No summary provided.</span>}</p>
        {r.project?.architecture && (<><h4>Intended architecture</h4><p className="pre">{r.project.architecture}</p></>)}
        <div className="kv">
          <span>Approving exactly</span><code data-testid="approve-hash">v{version.seq} · {version.hash}</code>
          <span>Generated</span><span>{fmtTime(version.created_at)} by <code>{r.model}</code></span>
          <span>Files</span><span>{r.files?.length ?? 0}</span>
          {r.revision_note && (<><span>Revision of</span><span>"{r.revision_note}"</span></>)}
        </div>
      </Card>
      {r.warnings?.length > 0 && <Card title="Warnings" className="warn"><List items={r.warnings} /></Card>}
      <div className="grid2">
        <Card title="Dependencies"><List items={r.dependencies} /></Card>
        <Card title="Setup requirements"><List items={r.setup_instructions} /></Card>
        <Card title="Test instructions"><List items={[...(r.test_instructions ?? []), ...(r.test_commands ?? []).map((c: string) => `$ ${c}`)]} /></Card>
        <Card title="Assumptions"><List items={r.assumptions} /></Card>
        <Card title="Known limitations"><List items={r.known_limitations} /></Card>
        <Card title="Validation"><p className="ok-text">Manifest passed path, size and completeness validation. No commands were executed.</p></Card>
      </div>
    </div>
  );
}
