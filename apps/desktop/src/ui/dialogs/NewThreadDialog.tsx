import { useEffect, useRef, useState } from "react";
import type { AgentProfile, AgentStatus } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";
import { RadioGroup } from "../kit/RadioGroup";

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

export function NewThreadDialog({ projectId: initialProjectId, onClose }: { projectId: string | null; onClose: () => void }) {
  const projects = useApp((s) => s.projects);
  const addProject = useApp((s) => s.addProject);
  const chooseFolder = useApp((s) => s.chooseFolder);
  const [projectId, setProjectId] = useState<string | null>(initialProjectId);
  const [folderError, setFolderError] = useState("");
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
  const agentProfiles = useApp((s) => s.agentProfiles);
  const [profiles, setProfiles] = useState<{ agent: string; list: AgentProfile[] } | null>(null);
  // undefined = "Last used" (the engine picks); "" = default login; else a profile id.
  const [choice, setChoice] = useState<{ agent: string; id: string } | null>(null);
  const profileId = choice?.agent === agentId ? choice.id : undefined;
  const setProfileId = (id: string | undefined) => setChoice(id === undefined ? null : { agent: agentId, id });
  const [pending, setPending] = useState(false);
  const [createError, setCreateError] = useState("");
  const creating = useRef(false);
  const closed = useRef(false);

  useEffect(() => {
    closed.current = false;
    if (projectId === null) return;
    void worktreeInfo(projectId).then((result) => {
      if (closed.current) return;
      setInfo(result);
      setBase(result.base ?? "");
      setMode(result.base ? "worktree" : "repo");
    }).catch((error: unknown) => { if (!closed.current) setInfoError(String(error)); });
    return () => { closed.current = true; };
  }, [projectId, worktreeInfo]);

  const CHOOSE = "__choose_folder__";
  const selectProject = (id: string) => {
    if (id === projectId) return;
    setInfo(null);
    setInfoError("");
    setMode("repo");
    setBase("");
    setProjectId(id);
  };
  const onProjectChange = (value: string) => {
    if (value !== CHOOSE) { setFolderError(""); selectProject(value); return; }
    void chooseFolder().then(async (picked) => {
      if (!picked) return;
      const added = await addProject(picked);
      setFolderError("");
      selectProject(added.id);
    }).catch((error: unknown) => setFolderError(error instanceof Error ? error.message : String(error)));
  };

  const selectedAgent = agents.find((agent) => agent.id === agentId);
  const supportsProfiles = selectedAgent?.supportsProfiles === true;
  useEffect(() => {
    if (!supportsProfiles) return;
    let current = true;
    agentProfiles(agentId).then((saved) => { if (current) setProfiles({ agent: agentId, list: saved.profiles }); }, () => {});
    return () => { current = false; };
  }, [agentId, supportsProfiles, agentProfiles]);
  const profileList = supportsProfiles && profiles?.agent === agentId ? profiles.list : [];

  const baseMissing = mode === "worktree" && !base.trim();
  const submit = () => {
    const selected = agents.find((agent) => agent.id === agentId);
    if (creating.current || selected?.status.kind !== "ready" || info === null || projectId === null || baseMissing) return;
    creating.current = true;
    setPending(true);
    setCreateError("");
    void createThread(projectId, selected.id, mode === "worktree" ? base : null, mode === "worktree" ? parent.trim() || null : null, profileList.length > 0 ? profileId : undefined).then((error) => {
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
          <button type="button" className="btn accent" disabled={pending || !ready || info === null || projectId === null || baseMissing} onClick={submit}>Create thread</button>
        </>
      }
    >
      <label className="dlg-field">Project
        <select aria-label="Project" value={projectId ?? ""} onChange={(event) => onProjectChange(event.target.value)}>
          {projectId === null ? <option value="" disabled>Choose a project</option> : null}
          {projects.map((p) => <option key={p.id} value={p.id} title={p.path}>{p.name}</option>)}
          <option value={CHOOSE}>Choose a folder…</option>
        </select>
        {folderError ? <span role="alert" className="dlg-err">{folderError}</span> : null}
      </label>
      <div className="dlg-label" id="nt-agent">Agent</div>
      <RadioGroup label="Agent" className="dlg-opts">
        {agents.map((agent) => (
          <button key={agent.id} type="button" role="radio" aria-checked={agent.id === agentId} className="dlg-opt" disabled={agent.status.kind !== "ready"} onClick={() => setAgentId(agent.id)}>
            <b>{agent.label}</b>
            {agent.status.kind !== "ready" ? <span className="d">{availability(agent.status)}</span> : null}
          </button>
        ))}
        {!ready ? <p className="dlg-lead">No agent available</p> : null}
      </RadioGroup>
      {profileList.length > 0 ? (
        <>
          <div className="dlg-label">Login</div>
          <RadioGroup label="Login" className="dlg-opts">
            <button type="button" role="radio" aria-checked={profileId === undefined} className="dlg-opt" onClick={() => setProfileId(undefined)}>
              <b>Last used</b>
              <span className="d">The login this project used last, or your default.</span>
            </button>
            <button type="button" role="radio" aria-checked={profileId === ""} className="dlg-opt" onClick={() => setProfileId("")}>
              <b>Default login</b>
            </button>
            {profileList.map((p) => (
              <button key={p.id} type="button" role="radio" aria-checked={profileId === p.id} className="dlg-opt" onClick={() => setProfileId(p.id)}>
                <b>{p.label}</b>
              </button>
            ))}
          </RadioGroup>
        </>
      ) : null}
      {info ? (
        <>
          <div className="dlg-label">Where should it work?</div>
          <RadioGroup label="Working directory" className="dlg-opts">
            <button type="button" role="radio" aria-checked={mode === "worktree"} className="dlg-opt" disabled={!info.isGit} onClick={() => setMode("worktree")}>
              <b>New worktree (recommended)</b>
              <span className="d">Isolated checkout on its own branch.</span>
            </button>
            <button type="button" role="radio" aria-checked={mode === "repo"} className="dlg-opt" onClick={() => setMode("repo")}>
              <b>Work in repo</b>
              <span className="d">Edits the project folder directly.</span>
            </button>
          </RadioGroup>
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
      ) : projectId === null ? null : infoError ? <p role="alert" className="dlg-err">{infoError}</p> : <p className="dlg-lead">Checking project…</p>}
      {createError ? <p role="alert" className="dlg-err">{createError}</p> : null}
    </Dialog>
  );
}
