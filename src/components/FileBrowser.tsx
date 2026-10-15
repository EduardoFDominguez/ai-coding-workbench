import { useEffect, useMemo, useState } from "react";
import { api, errText, type FileInfo, type Version } from "../api";
import { lineDiff } from "../lib/diff";

interface Props {
  projectId: string;
  versions: Version[];
  /** Version shown initially; null = live workspace. */
  initialVersionId: string | null;
  /** Bumped by the parent whenever the project changes, to reload. */
  refreshKey: string;
  /** Paths to mark in the tree. */
  marks?: { added?: string[]; modified?: string[]; removed?: string[] };
}

function fmtSize(n: number) {
  return n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;
}

export function FileBrowser({ projectId, versions, initialVersionId, refreshKey, marks }: Props) {
  const [versionId, setVersionId] = useState<string | null>(initialVersionId);
  const [compareTo, setCompareTo] = useState<string>("");
  const [files, setFiles] = useState<FileInfo[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [content, setContent] = useState<string>("");
  const [other, setOther] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => setVersionId(initialVersionId), [initialVersionId]);

  useEffect(() => {
    api.listFiles(projectId, versionId).then((f) => { setFiles(f); setErr(null); }).catch((e) => setErr(errText(e)));
  }, [projectId, versionId, refreshKey]);

  useEffect(() => {
    if (!selected) return;
    api.readFile(projectId, versionId, selected).then(setContent).catch((e) => setContent(`[${errText(e)}]`));
    if (compareTo) api.readFile(projectId, compareTo, selected).then(setOther).catch(() => setOther(""));
    else setOther(null);
  }, [projectId, versionId, selected, compareTo, refreshKey]);

  const kind = (p: string) =>
    marks?.added?.includes(p) ? "added" : marks?.modified?.includes(p) ? "modified" : "";
  const diff = useMemo(() => (other !== null ? lineDiff(other, content) : null), [other, content]);

  return (
    <div className="filebrowser">
      <div className="fb-bar row">
        <label>
          View{" "}
          <select value={versionId ?? ""} onChange={(e) => setVersionId(e.target.value || null)}>
            <option value="">Live workspace</option>
            {versions.map((v) => <option key={v.id} value={v.id}>v{v.seq} · {v.kind}</option>)}
          </select>
        </label>
        <label>
          Compare with{" "}
          <select value={compareTo} onChange={(e) => setCompareTo(e.target.value)}>
            <option value="">(none)</option>
            {versions.map((v) => <option key={v.id} value={v.id}>v{v.seq} · {v.kind}</option>)}
          </select>
        </label>
        <span className="muted">{files.length} files</span>
      </div>
      {err && <p className="error-text">{err}</p>}
      <div className="fb-main">
        <ul className="fb-tree">
          {files.length === 0 && <li className="muted">No files</li>}
          {files.map((f) => (
            <li key={f.path}>
              <button className={`fb-item ${selected === f.path ? "sel" : ""} ${kind(f.path)}`} onClick={() => setSelected(f.path)} title={f.path}>
                <span>{f.path}</span>
                <span className="muted">{fmtSize(f.size)}</span>
              </button>
            </li>
          ))}
          {marks?.removed?.map((p) => <li key={p} className="fb-item removed" title="removed">{p}</li>)}
        </ul>
        <div className="fb-preview">
          {!selected ? (
            <p className="muted pad">Select a file to preview.</p>
          ) : diff ? (
            <pre className="code">
              {diff.map((l, i) => <div key={i} className={`dl d${l.t === "+" ? "add" : l.t === "-" ? "del" : ""}`}>{l.t} {l.s}</div>)}
            </pre>
          ) : (
            <pre className="code">{other !== null && diff === null ? "[file too large to diff]\n\n" : ""}{content}</pre>
          )}
        </div>
      </div>
    </div>
  );
}
