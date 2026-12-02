import { useEffect, useState } from "react";
import type { CleanupState, ThreadSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit";

type Danger =
  | { kind: "files"; files: string[]; more: number; hidden: number }
  | { kind: "commits"; count: number; tip: string };

type Load = { kind: "loading" } | { kind: "none" } | { kind: "error"; message: string } | ({ kind: "ready" } & CleanupState);

/**
 * Removes an archived thread's worktree or deletes its branch after a second click. If that would
 * lose uncommitted files or unmerged commits, the engine says so and a third, danger click is the
 * only thing that sends `discard`.
 */
export function CleanupDialog({ thread, onClose }: { thread: ThreadSummary; onClose: () => void }) {
  const cleanupState = useApp((s) => s.cleanupState);
  const removeThreadWorktree = useApp((s) => s.removeThreadWorktree);
  const deleteThreadBranch = useApp((s) => s.deleteThreadBranch);
  const [load, setLoad] = useState<Load>({ kind: "loading" });
  const [confirm, setConfirm] = useState<"remove" | "branch" | null>(null);
  const [danger, setDanger] = useState<Danger | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);

  const [reload, setReload] = useState(0);

  useEffect(() => {
    let live = true;
    cleanupState(thread.id).then(
      (state) => live && setLoad(state ? { kind: "ready", ...state } : { kind: "none" }),
      (e: unknown) => live && setLoad({ kind: "error", message: String(e) }),
    );
    return () => {
      live = false;
    };
  }, [cleanupState, thread.id, reload]);

  const run = async (discard: boolean) => {
    if (!confirm) return;
    const action = confirm;
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      if (action === "remove") {
        const outcome = await removeThreadWorktree(thread.id, discard);
        if (outcome.kind === "needsConfirm") {
          setDanger({ kind: "files", files: outcome.files, more: outcome.more, hidden: outcome.hidden });
          return;
        }
        setMessage("Worktree removed. The branch was kept.");
      } else {
        const outcome = await deleteThreadBranch(thread.id, discard);
        if (outcome.kind === "needsConfirm") {
          setDanger({ kind: "commits", count: outcome.unmergedCommits, tip: outcome.tip });
          return;
        }
        setMessage(
          discard
            ? `Deleted. To get it back: git branch ${thread.branch ?? ""} ${outcome.tip}`
            : "Branch deleted.",
        );
      }
      setDanger(null);
      setConfirm(null);
      setReload((n) => n + 1);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const back = () => {
    setDanger(null);
    setConfirm(null);
  };

  if (load.kind === "ready" && confirm && danger) {
    return (
      <Dialog
        title="Discard work?"
        onClose={onClose}
        footer={
          <>
            <button type="button" className="btn" disabled={busy} onClick={back}>Back</button>
            <button type="button" className="btn danger" disabled={busy} onClick={() => void run(true)}>
              {danger.kind === "files" ? "Remove and discard changes" : "Delete anyway"}
            </button>
          </>
        }
      >
        {danger.kind === "files" ? (
          <>
            <p className="lead">
              This worktree has {danger.files.length + danger.more} uncommitted or ignored files. Removing it deletes them.
            </p>
            {danger.files.length > 0 ? (
              <ul className="mono">
                {danger.files.map((file) => <li key={file}>{file}</li>)}
              </ul>
            ) : null}
            {danger.more > 0 ? <p>+ {danger.more} more</p> : null}
            {danger.hidden > 0 ? <p>{danger.hidden} files hidden from Git status</p> : null}
          </>
        ) : (
          <p className="lead">
            This branch has {danger.count} commits not merged into the source checkout branch. Deleting it drops them from the branch.
          </p>
        )}
        {error ? <p role="alert" className="field-error">{error}</p> : null}
      </Dialog>
    );
  }

  if (load.kind === "ready" && confirm) {
    return (
      <Dialog
        title="Are you sure?"
        onClose={onClose}
        footer={
          <>
            <button type="button" className="btn" disabled={busy} onClick={back}>Back</button>
            <button type="button" className="btn strong" disabled={busy} onClick={() => void run(false)}>
              Confirm {confirm === "remove" ? "removal" : "branch deletion"}
            </button>
          </>
        }
      >
        <p className="lead">{confirm === "remove" ? `Remove the worktree at ${load.path}? Its branch is kept.` : `Delete branch ${thread.branch ?? ""}?`}</p>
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
              {load.worktreeRemoved ? (
                <span className="d">Removed</span>
              ) : (
                <button type="button" className="btn danger sm" aria-label="Remove worktree" onClick={() => { setError(null); setMessage(null); setConfirm("remove"); }}>Remove…</button>
              )}
            </div>
            <div className="cleanup-opt">
              <span>
                <b>Delete branch</b>
                <span className="d">Removes {thread.branch} from the repository.</span>
                {!load.worktreeRemoved ? <span className="d">Remove the worktree first.</span> : null}
              </span>
              {load.branchDeleted ? (
                <span className="d">Deleted</span>
              ) : (
                <button type="button" className="btn danger sm" aria-label="Delete branch" disabled={!load.worktreeRemoved} onClick={() => { setError(null); setMessage(null); setConfirm("branch"); }}>Delete…</button>
              )}
            </div>
          </div>
          {message ? <p role="status">{message}</p> : null}
          {error ? <p role="alert" className="field-error">{error}</p> : null}
        </>
      ) : null}
    </Dialog>
  );
}
