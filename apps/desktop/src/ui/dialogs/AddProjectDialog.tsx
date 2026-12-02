import { useState } from "react";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";

export function AddProjectDialog({ onClose }: { onClose: () => void }) {
  const addProject = useApp((s) => s.addProject);
  const [path, setPath] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    if (path.trim() === "" || busy) return;
    setBusy(true);
    setError(null);
    try {
      await addProject(path.trim());
      onClose();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setBusy(false);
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
      <p className="dlg-lead">Pick a local git repository. Hearth only reads inside project folders you add.</p>
      <form className="dlg-field" onSubmit={(e) => { e.preventDefault(); void submit(); }}>
        <input aria-label="Project path" placeholder="/path/to/repo" value={path} onChange={(e) => { setPath(e.target.value); setError(null); }} />
        {error ? <p role="alert" className="field-error">{error}</p> : null}
      </form>
    </Dialog>
  );
}
