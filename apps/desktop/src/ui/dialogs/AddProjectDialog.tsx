import { useState } from "react";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";

export function AddProjectDialog({ onClose }: { onClose: () => void }) {
  const addProject = useApp((s) => s.addProject);
  const [path, setPath] = useState("");
  const submit = () => {
    if (path.trim() === "") return;
    void addProject(path.trim());
    onClose();
  };
  return (
    <Dialog
      title="Add project"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button type="button" className="btn accent" disabled={path.trim() === ""} onClick={submit}>Add project</button>
        </>
      }
    >
      <p className="dlg-lead">Pick a local git repository. Hearth only reads inside project folders you add.</p>
      <form className="dlg-field" onSubmit={(e) => { e.preventDefault(); submit(); }}>
        <input aria-label="Project path" placeholder="/path/to/repo" value={path} onChange={(e) => setPath(e.target.value)} />
      </form>
    </Dialog>
  );
}
