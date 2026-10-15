import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errText, type Project, type WorkflowState } from "../../api";
import { Empty, ErrorBox, StateBadge, fmtTime } from "../../components/ui";

export function useProjects() {
  const [projects, setProjects] = useState<Project[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    const load = () => api.listProjects().then(setProjects).catch((e) => setErr(errText(e)));
    load();
    const un = listen("project-updated", load);
    return () => { un.then((f) => f()); };
  }, []);
  return { projects, err };
}

export function Projects({ onOpen, filter, title, emptyText }: {
  onOpen: (id: string) => void;
  filter?: (s: WorkflowState) => boolean;
  title: string;
  emptyText: string;
}) {
  const { projects, err } = useProjects();
  const list = (projects ?? []).filter((p) => !filter || filter(p.state));
  return (
    <div className="page">
      <h1>{title}</h1>
      <ErrorBox error={err} />
      {projects && list.length === 0 && <Empty title="Nothing here yet"><p className="muted">{emptyText}</p></Empty>}
      {list.length > 0 && (
        <table className="tbl hover">
          <thead><tr><th>Project</th><th>State</th><th>Draft model</th><th>Updated</th><th>Workspace</th></tr></thead>
          <tbody>
            {list.map((p) => (
              <tr key={p.id} onClick={() => onOpen(p.id)} tabIndex={0} onKeyDown={(e) => e.key === "Enter" && onOpen(p.id)}>
                <td><b>{p.name}</b></td>
                <td><StateBadge state={p.state} /></td>
                <td><code>{p.draft_model || "—"}</code></td>
                <td>{fmtTime(p.updated_at)}</td>
                <td className="small muted ellipsis" title={p.workspace}>{p.workspace}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
