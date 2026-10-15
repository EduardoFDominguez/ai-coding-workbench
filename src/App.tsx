import { useState } from "react";
import { NewProject } from "./features/newproject/NewProject";
import { Projects, useProjects } from "./features/projects/Projects";
import { ProjectDetail } from "./features/workflow/ProjectDetail";
import { SettingsPage } from "./features/settings/SettingsPage";
import { Empty } from "./components/ui";
import type { WorkflowState } from "./api";

type Page = "new" | "projects" | "active" | "reports" | "settings";
const ACTIVE: WorkflowState[] = ["generating", "draft_ready", "draft_approved", "reviewing", "review_ready", "final_approved", "revision_requested", "failed", "cancelled", "draft"];

export function App() {
  const [page, setPage] = useState<Page>("projects");
  const [selected, setSelected] = useState<string | null>(null);
  const [startErr, setStartErr] = useState<string | null>(null);
  const { projects } = useProjects();

  const open = (id: string, err: string | null = null) => { setSelected(id); setStartErr(err); setPage("active"); };
  // Active Workflow: the selected project, else the most recently updated unfinished one.
  const activeId = selected ?? projects?.find((p) => ACTIVE.includes(p.state))?.id ?? null;

  const nav: [Page, string][] = [["new", "New Project"], ["projects", "Projects"], ["active", "Active Workflow"], ["reports", "Review Reports"], ["settings", "Settings"]];
  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">AI Coding<br /><b>Workbench</b></div>
        <nav>
          {nav.map(([k, label]) => (
            <button key={k} className={page === k ? "on" : ""} onClick={() => { setPage(k); if (k !== "active") setStartErr(null); }}>{label}</button>
          ))}
        </nav>
        <div className="sidebar-foot small muted">Describe → Draft → Approve → Review → Approve → Complete</div>
      </aside>
      <main className="main">
        {page === "new" && <NewProject onCreated={open} />}
        {page === "projects" && <Projects title="Projects" onOpen={open} emptyText="Create a project from New Project." />}
        {page === "active" && (activeId
          ? <ProjectDetail key={activeId} id={activeId} initialError={startErr} onOpenSettings={() => setPage("settings")} />
          : <div className="page"><Empty title="No active workflow"><p className="muted">Start a new project or open one from Projects.</p></Empty></div>)}
        {page === "reports" && <Projects title="Review Reports" onOpen={open} filter={(s) => ["review_ready", "final_approved", "completed"].includes(s)} emptyText="Projects with a Claude Code review candidate appear here." />}
        {page === "settings" && <SettingsPage />}
      </main>
    </div>
  );
}
