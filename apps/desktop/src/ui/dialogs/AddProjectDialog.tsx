import { useState } from "react";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";

export function AddProjectDialog({ onClose }: { onClose: () => void }) {
  const addProject = useApp((s) => s.addProject);
  const projects = useApp((s) => s.projects);
  const chooseFolder = useApp((s) => s.chooseFolder);
  const [path, setPath] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    if (path.trim() === "" || busy) return;
    setBusy(true);
    setError(null);
    try {
      const project = await addProject(path.trim());
      if (projects.some((p) => p.id === project.id)) throw new Error(`${project.name} is already in Hearth.`);
      onClose();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
    }
  };
  const choose = async () => {
    try {
      const picked = await chooseFolder();
      if (picked) {
        setPath(picked);
        setError(null);
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };
  return (
    <Dialog
      title="Add project"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button type="button" className="btn accent" disabled={path.trim() === "" || busy} onClick={() => void submit()}>Add project</button>
        </>
      }
    >
      <p className="dlg-lead">Pick a project folder. Git repositories also get worktrees and Ship.</p>
      <form className="dlg-field" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
        <div className="dlg-row">
          <input aria-label="Project path" placeholder="~/path/to/folder" value={path} onChange={(e) => { setPath(e.target.value); setError(null); }} />
          <button type="button" className="btn" disabled={busy} onClick={() => void choose()}>Choose…</button>
        </div>
        {error ? <p role="alert" className="field-error">{error}</p> : null}
      </form>
    </Dialog>
  );
}
