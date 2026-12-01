import { useEffect, useState } from "react";
import type { ThreadSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit";

type Load = { kind: "loading" } | { kind: "none" } | { kind: "error"; message: string } | { kind: "ready"; path: string };

/** Removes an archived thread's clean worktree or deletes its branch, each after a second click. */
export function CleanupDialog({ thread, onClose }: { thread: ThreadSummary; onClose: () => void }) {
  const cleanupPath = useApp((s) => s.cleanupPath);
  const removeThreadWorktree = useApp((s) => s.removeThreadWorktree);
  const deleteThreadBranch = useApp((s) => s.deleteThreadBranch);
  const [load, setLoad] = useState<Load>({ kind: "loading" });
  const [confirm, setConfirm] = useState<"remove" | "branch" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    cleanupPath(thread.id).then(
      (path) => live && setLoad(path ? { kind: "ready", path } : { kind: "none" }),
      (e: unknown) => live && setLoad({ kind: "error", message: String(e) }),
    );
    return () => {
      live = false;
    };
  }, [cleanupPath, thread.id]);

  const run = async () => {
    if (!confirm) return;
    const action = confirm;
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      await (action === "remove" ? removeThreadWorktree(thread.id) : deleteThreadBranch(thread.id));
      setMessage(action === "remove" ? "Worktree removed. The branch was kept." : "Branch deleted.");
      setConfirm(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (load.kind === "ready" && confirm) {
    return (
      <Dialog
        title="Are you sure?"
        onClose={onClose}
        footer={
          <>
            <button type="button" className="btn" disabled={busy} onClick={() => setConfirm(null)}>Back</button>
            <button type="button" className="btn strong" disabled={busy} onClick={() => void run()}>
              Confirm {confirm === "remove" ? "removal" : "branch deletion"}
            </button>
          </>
        }
      >
        <p className="lead">{confirm === "remove" ? `Remove the clean worktree at ${load.path}?` : `Delete branch ${thread.branch ?? ""}?`}</p>
        {error ? <p role="alert" className="field-error">{error}</p> : null}
      </Dialog>
    );
  }

  return (
    <Dialog title="Worktree cleanup" onClose={onClose} footer={<button type="button" className="btn" onClick={onClose}>Done</button>}>
      {load.kind === "loading" ? <p className="lead">Loading…</p> : null}
      {load.kind === "none" ? <p role="alert" className="field-error">This thread has no worktree.</p> : null}
      {load.kind === "error" ? <p role="alert" className="field-error">{load.message}</p> : null}
      {load.kind === "ready" ? (
        <>
          <p className="lead mono">Worktree: {load.path}</p>
          <div className="cleanup-opts">
            <div className="cleanup-opt">
              <span><b>Remove worktree</b><span className="d">Deletes the folder. The branch stays.</span></span>
              <button type="button" className="btn danger sm" aria-label="Remove worktree" onClick={() => { setError(null); setMessage(null); setConfirm("remove"); }}>Remove…</button>
            </div>
            <div className="cleanup-opt">
              <span><b>Delete branch</b><span className="d">Removes {thread.branch} from the repository.</span></span>
              <button type="button" className="btn danger sm" aria-label="Delete branch" onClick={() => { setError(null); setMessage(null); setConfirm("branch"); }}>Delete…</button>
            </div>
          </div>
          {message ? <p role="status">{message}</p> : null}
          {error ? <p role="alert" className="field-error">{error}</p> : null}
        </>
      ) : null}
    </Dialog>
  );
}
