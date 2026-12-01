import { useEffect, useState } from "react";
import type { ProjectRemovalSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";

/** Confirms removing a project's records from Hearth; the folder and worktrees stay on disk. */
export function RemoveProjectDialog({ projectId, onClose }: { projectId: string; onClose: () => void }) {
  const summaryOf = useApp((s) => s.projectRemovalSummary);
  const removeProject = useApp((s) => s.removeProject);
  const [summary, setSummary] = useState<ProjectRemovalSummary | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let current = true;
    void summaryOf(projectId).then((value) => { if (current) setSummary(value); }, (e: unknown) => { if (current) setError(String(e)); });
    return () => { current = false; };
  }, [summaryOf, projectId]);
  const confirm = async () => {
    setBusy(true);
    setError("");
    try {
      await removeProject(projectId);
      onClose();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };
  return (
    <Dialog
      title={summary ? `Remove ${summary.name} from Hearth?` : "Remove project from Hearth?"}
      onClose={onClose}
      footer={(
        <>
          <button type="button" className="btn" disabled={busy} onClick={onClose}>Cancel</button>
          <button type="button" className="btn danger" disabled={busy || summary === null} onClick={() => void confirm()}>Remove from Hearth</button>
        </>
      )}
    >
      {summary === null ? (
        error ? null : <p className="dlg-lead">Loading…</p>
      ) : (
        <>
          <p className="dlg-lead">
            Its {summary.threadCount} {summary.threadCount === 1 ? "thread" : "threads"} and their transcripts are deleted from Hearth.
            The folder and any worktrees stay on disk; delete them yourself if you no longer need them.
          </p>
          <ul className="dlg-list">
            <li>{summary.path}</li>
            {summary.worktrees.map((w) => <li key={w}>{w}</li>)}
          </ul>
        </>
      )}
      {error ? <p role="alert" className="dlg-err">{error}</p> : null}
    </Dialog>
  );
}
