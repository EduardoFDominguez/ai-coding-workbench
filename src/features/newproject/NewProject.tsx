import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, errText, type Requirements, type Settings } from "../../api";
import { Card, ErrorBox, Modal, Spinner, type ModalSpec } from "../../components/ui";
import { isLocalUrl } from "../../lib/url";

const EMPTY: Requirements = {
  name: "", description: "", functional_requirements: "", language: "", target_platform: "",
  constraints: "", reference_files: [], draft_model: "", instructions: "",
};

export function NewProject({ onCreated }: { onCreated: (id: string, startError: string | null) => void }) {
  const [req, setReq] = useState<Requirements>(EMPTY);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [models, setModels] = useState<string[]>([]);
  const [modelsNote, setModelsNote] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [modal, setModal] = useState<ModalSpec | null>(null);

  useEffect(() => {
    api.getSettings().then(({ settings }) => {
      setSettings(settings);
      setReq((r) => ({ ...r, draft_model: r.draft_model || settings.omni_model }));
    });
  }, []);

  const set = (k: keyof Requirements) => (e: { target: { value: string } }) => setReq({ ...req, [k]: e.target.value });

  async function discover() {
    if (!settings) return;
    setModelsNote("Querying OmniRoute…");
    const r = await api.testConnection(settings);
    if (r.ok) { setModels(r.models ?? []); setModelsNote(`${r.models?.length ?? 0} models available`); }
    else setModelsNote(`Model discovery unavailable: ${r.message}. Enter the model name manually.`);
  }

  async function pickRefs() {
    const sel = await open({ multiple: true, directory: false, title: "Select reference files" });
    if (!sel) return;
    const list = Array.isArray(sel) ? sel : [sel];
    setReq((r) => ({ ...r, reference_files: Array.from(new Set([...r.reference_files, ...list])) }));
  }

  const valid = req.name.trim().length > 0 && req.description.trim().length >= 10 && req.draft_model.trim().length > 0;

  async function createAndGenerate(ack: boolean) {
    setBusy(true);
    setErr(null);
    try {
      const p = await api.createProject(req);
      let startError: string | null = null;
      try {
        await api.startGeneration(p.id, ack);
      } catch (e) {
        // Project is saved even if generation could not start; show it with the error.
        startError = `Project saved, but generation did not start: ${errText(e)}`;
      }
      onCreated(p.id, startError);
    } catch (e) {
      setErr(errText(e));
    } finally {
      setBusy(false);
    }
  }

  function submit() {
    if (!settings) return;
    if (!isLocalUrl(settings.omni_base_url)) {
      setModal({
        title: "Send project data to an external endpoint?",
        body: (
          <p>
            The OmniRoute endpoint <code>{settings.omni_base_url}</code> is not on this computer. Your requirements
            {req.reference_files.length > 0 && <> and <b>{req.reference_files.length} reference file(s)</b></>} will be sent to it,
            and possibly on to a third-party model provider.
          </p>
        ),
        ack: "I understand and want to send this data.",
        confirmLabel: "Send & Generate",
        onConfirm: () => createAndGenerate(true),
      });
    } else createAndGenerate(false);
  }

  return (
    <div className="page">
      <h1>New Project</h1>
      <p className="muted">Describe what you want to build. Leave technical choices empty to let the draft model propose defaults.</p>
      <ErrorBox error={err} onClose={() => setErr(null)} />
      <div className="grid2">
        <Card title="Project">
          <label className="field"><span>Project name *</span><input value={req.name} onChange={set("name")} placeholder="e.g. Markdown link checker" /></label>
          <label className="field"><span>Description and desired outcome * <em className="muted">(min. 10 chars)</em></span>
            <textarea rows={5} value={req.description} onChange={set("description")} placeholder="What should it do, who is it for, what does done look like?" /></label>
          <label className="field"><span>Functional requirements</span>
            <textarea rows={6} value={req.functional_requirements} onChange={set("functional_requirements")} placeholder="One per line" /></label>
        </Card>
        <Card title="Technical preferences (optional)">
          <label className="field"><span>Language / framework</span><input value={req.language} onChange={set("language")} placeholder="Unspecified: AI proposes" /></label>
          <label className="field"><span>Operating system / target platform</span><input value={req.target_platform} onChange={set("target_platform")} placeholder="e.g. Windows CLI, web, cross-platform" /></label>
          <label className="field"><span>Technical constraints</span><textarea rows={3} value={req.constraints} onChange={set("constraints")} /></label>
          <label className="field"><span>Generation instructions</span><textarea rows={3} value={req.instructions} onChange={set("instructions")} /></label>
        </Card>
        <Card title="Draft model">
          <label className="field"><span>Model for first-draft generation (via OmniRoute) *</span>
            <input list="model-list" value={req.draft_model} onChange={set("draft_model")} placeholder="e.g. provider/model-name" />
            <datalist id="model-list">{models.map((m) => <option key={m} value={m} />)}</datalist>
          </label>
          <div className="row"><button className="btn ghost sm" onClick={discover}>Discover models</button><span className="muted small">{modelsNote}</span></div>
          {settings && <p className="muted small">Endpoint: <code>{settings.omni_base_url}</code> {isLocalUrl(settings.omni_base_url) ? "(local)" : <b className="warn-text">(external)</b>}</p>}
        </Card>
        <Card title="Reference files" actions={<button className="btn ghost sm" onClick={pickRefs}>Add files…</button>}>
          {req.reference_files.length === 0 ? <p className="muted">None selected. Only files you pick here are shared with the models.</p> : (
            <ul className="list">
              {req.reference_files.map((f) => (
                <li key={f} className="row between">
                  <code className="small">{f}</code>
                  <button className="btn ghost sm" onClick={() => setReq({ ...req, reference_files: req.reference_files.filter((x) => x !== f) })}>Remove</button>
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>
      <div className="row end sticky-actions">
        <button className="btn primary lg" disabled={!valid || busy} onClick={submit} title={valid ? "" : "Name, description (10+ chars) and draft model are required"}>
          {busy && <Spinner />} Generate First Draft
        </button>
      </div>
      <Modal spec={modal} onClose={() => setModal(null)} />
    </div>
  );
}
