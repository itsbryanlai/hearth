import { useEffect, useRef, useState } from "react";
import type { AgentStatus } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";

function availability(status: AgentStatus): string {
  switch (status.kind) {
    case "ready":
      return "";
    case "missing":
      return "not installed";
    case "unsupported":
      return `unsupported version ${status.version}`;
  }
}

export function NewThreadDialog({ projectId, onClose }: { projectId: string; onClose: () => void }) {
  const project = useApp((s) => s.projects.find((p) => p.id === projectId));
  const agents = useApp((s) => s.agents);
  const createThread = useApp((s) => s.createThread);
  const worktreeInfo = useApp((s) => s.worktreeInfo);
  const ready = agents.find((agent) => agent.status.kind === "ready");
  const [agentId, setAgentId] = useState(ready?.id ?? "");
  const [info, setInfo] = useState<{ isGit: boolean; base: string | null; reason: string | null } | null>(null);
  const [infoError, setInfoError] = useState("");
  const [mode, setMode] = useState<"repo" | "worktree">("repo");
  const [base, setBase] = useState("");
  const [parent, setParent] = useState("");
  const [pending, setPending] = useState(false);
  const [createError, setCreateError] = useState("");
  const creating = useRef(false);
  const closed = useRef(false);

  useEffect(() => {
    closed.current = false;
    void worktreeInfo(projectId).then((result) => {
      if (closed.current) return;
      setInfo(result);
      setBase(result.base ?? "");
      setMode(result.base ? "worktree" : "repo");
    }).catch((error: unknown) => { if (!closed.current) setInfoError(String(error)); });
    return () => { closed.current = true; };
  }, [projectId, worktreeInfo]);

  const baseMissing = mode === "worktree" && !base.trim();
  const submit = () => {
    const selected = agents.find((agent) => agent.id === agentId);
    if (creating.current || selected?.status.kind !== "ready" || info === null || baseMissing) return;
    creating.current = true;
    setPending(true);
    setCreateError("");
    void createThread(projectId, selected.id, mode === "worktree" ? base : null, mode === "worktree" ? parent.trim() || null : null).then((error) => {
      creating.current = false;
      setPending(false);
      if (error !== null) setCreateError(error);
      else { closed.current = true; onClose(); }
    });
  };

  return (
    <Dialog
      title="New thread"
      onClose={() => { if (!pending) onClose(); }}
      footer={
        <>
          <button type="button" className="btn" disabled={pending} onClick={onClose}>Cancel</button>
          <button type="button" className="btn accent" disabled={pending || !ready || info === null || baseMissing} onClick={submit}>Create thread</button>
        </>
      }
    >
      <p className="dlg-lead">in {project?.name ?? projectId}</p>
      <div className="dlg-label" id="nt-agent">Agent</div>
      <div className="dlg-opts" role="radiogroup" aria-label="Agent">
        {agents.map((agent) => (
          <button key={agent.id} type="button" role="radio" aria-checked={agent.id === agentId} className="dlg-opt" disabled={agent.status.kind !== "ready"} onClick={() => setAgentId(agent.id)}>
            <b>{agent.label}</b>
            {agent.status.kind !== "ready" ? <span className="d">{availability(agent.status)}</span> : null}
          </button>
        ))}
        {!ready ? <p className="dlg-lead">No agent available</p> : null}
      </div>
      {info ? (
        <>
          <div className="dlg-label">Where should it work?</div>
          <div className="dlg-opts" role="radiogroup" aria-label="Working directory">
            <button type="button" role="radio" aria-checked={mode === "worktree"} className="dlg-opt" disabled={!info.isGit} onClick={() => setMode("worktree")}>
              <b>New worktree (recommended)</b>
              <span className="d">Isolated checkout on its own branch.</span>
            </button>
            <button type="button" role="radio" aria-checked={mode === "repo"} className="dlg-opt" onClick={() => setMode("repo")}>
              <b>Work in repo</b>
              <span className="d">Edits the project folder directly.</span>
            </button>
          </div>
          {mode === "worktree" ? (
            <>
              <label className="dlg-field">Base branch
                <input aria-label="Base" value={base} onChange={(event) => setBase(event.target.value)} />
                {baseMissing ? <span className="dlg-err">Choose a base for the worktree.</span> : null}
              </label>
              <details className="dlg-adv">
                <summary>Advanced</summary>
                <label className="dlg-field">Worktree parent
                  <input aria-label="Worktree parent" placeholder="Default: sibling .hearth-worktrees" value={parent} onChange={(event) => setParent(event.target.value)} />
                </label>
              </details>
            </>
          ) : null}
          {info.reason ? <p className="dlg-lead">{info.reason}</p> : null}
          {info.isGit && !info.base ? <p className="dlg-lead">No usable current base commit. Choose a base for a worktree.</p> : null}
        </>
      ) : infoError ? <p role="alert" className="dlg-err">{infoError}</p> : <p className="dlg-lead">Checking project…</p>}
      {createError ? <p role="alert" className="dlg-err">{createError}</p> : null}
    </Dialog>
  );
}
