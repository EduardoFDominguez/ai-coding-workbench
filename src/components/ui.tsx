import { useEffect, useState, type ReactNode } from "react";
import type { WorkflowState } from "../api";
import { STATE_LABEL } from "../features/workflow/actions";

export function StateBadge({ state }: { state: WorkflowState }) {
  return <span className={`badge st-${state}`} data-testid="state-badge">{STATE_LABEL[state]}</span>;
}

export function Spinner() {
  return <span className="spinner" aria-label="working" />;
}

export function ErrorBox({ error, onClose }: { error: string | null; onClose?: () => void }) {
  if (!error) return null;
  return (
    <div className="error-box" role="alert">
      <pre>{error}</pre>
      {onClose && <button className="btn ghost sm" onClick={onClose}>Dismiss</button>}
    </div>
  );
}

export function Empty({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="empty">
      <h3>{title}</h3>
      {children}
    </div>
  );
}

export function Card({ title, actions, children, className }: { title?: ReactNode; actions?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <section className={`card ${className ?? ""}`}>
      {(title || actions) && (
        <header className="card-h">
          <h3>{title}</h3>
          <div className="row">{actions}</div>
        </header>
      )}
      {children}
    </section>
  );
}

export function List({ items, empty = "None" }: { items?: string[] | null; empty?: string }) {
  if (!items || items.length === 0) return <p className="muted">{empty}</p>;
  return <ul className="list">{items.map((x, i) => <li key={i}>{x}</li>)}</ul>;
}

export function shortHash(h?: string | null) {
  return h ? h.slice(0, 12) : "—";
}

export function fmtTime(t?: string | null) {
  return t ? new Date(t).toLocaleString() : "—";
}

export interface ModalSpec {
  title: string;
  body: ReactNode;
  confirmLabel: string;
  tone?: "primary" | "danger";
  /** When set, a textarea is shown and its value is passed to onConfirm. */
  input?: { label: string; required: boolean; placeholder?: string };
  /** Checkbox the user must tick before confirming. */
  ack?: string;
  onConfirm: (text: string) => Promise<void> | void;
}

export function Modal({ spec, onClose }: { spec: ModalSpec | null; onClose: () => void }) {
  const [text, setText] = useState("");
  const [ack, setAck] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => { setText(""); setAck(false); setErr(null); setBusy(false); }, [spec]);
  if (!spec) return null;
  const blocked = busy || (spec.input?.required && !text.trim()) || (spec.ack !== undefined && !ack);
  return (
    <div className="modal-bg" onMouseDown={(e) => e.target === e.currentTarget && !busy && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" aria-label={spec.title}>
        <h2>{spec.title}</h2>
        <div className="modal-body">{spec.body}</div>
        {spec.input && (
          <label className="field">
            <span>{spec.input.label}</span>
            <textarea rows={5} value={text} placeholder={spec.input.placeholder} onChange={(e) => setText(e.target.value)} autoFocus />
          </label>
        )}
        {spec.ack !== undefined && (
          <label className="check">
            <input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} /> {spec.ack}
          </label>
        )}
        <ErrorBox error={err} />
        <div className="row end">
          <button className="btn ghost" onClick={onClose} disabled={busy}>Cancel</button>
          <button
            className={`btn ${spec.tone === "danger" ? "danger" : "primary"}`}
            disabled={!!blocked}
            onClick={async () => {
              setBusy(true);
              setErr(null);
              try { await spec.onConfirm(text.trim()); onClose(); }
              catch (e) { setErr(typeof e === "string" ? e : String(e)); setBusy(false); }
            }}
          >
            {busy ? <Spinner /> : null} {spec.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
