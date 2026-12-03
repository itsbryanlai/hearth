import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { ChangesFocus } from "./Changes";
import { StoreContext, useApp } from "../state/context";
import { threadStatus } from "../state/threadStatus";
import { Composer } from "./Composer";
import { CleanupDialog } from "./dialogs/CleanupDialog";
import { HandoffDialog } from "./dialogs/HandoffDialog";
import { ProfileSwitchDialog } from "./dialogs/ProfileSwitchDialog";
import { Icon, Menu, MenuItem } from "./kit";
import { ModelMenu } from "./panel/ModelMenu";
import { ReviewPanel, type PanelTab } from "./panel/ReviewPanel";
import { TranscriptView } from "./Transcript";

type Dialog = { kind: "handoff" | "cleanup" | "profile"; threadId: string };

export function ThreadView() {
  // Panel and dialog belong to the thread they were opened on; switching threads closes them.
  const [panelState, setPanelState] = useState<{ threadId: string; tab: PanelTab } | null>(null);
  const [dialogState, setDialogState] = useState<Dialog | null>(null);
  const [pending, setPending] = useState<ChangesFocus | null>(null);
  const threadId = useApp((s) => s.activeThreadId);
  const thread = useApp((s) =>
    Object.values(s.threads)
      .flat()
      .find((t) => t.id === s.activeThreadId),
  );
  const project = useApp((s) => s.projects.find((p) => p.id === thread?.projectId));
  const status = useApp((s) => (s.activeThreadId ? threadStatus(s.transcripts[s.activeThreadId]) : null));
  const running = status === "running" || status === "approval";
  const error = useApp((s) => s.error);
  const stat = useApp((s) => (s.activeThreadId ? s.diffStats[s.activeThreadId] : null));
  const archivePending = useApp((s) => threadId !== null && !!s.archivePending[threadId]);
  const setArchived = useApp((s) => s.setArchived);
  const store = useContext(StoreContext);
  const agents = useApp((s) => s.agents);
  const request = useApp((s) => s.changesRequest);
  const targets = useMemo(
    () => agents.filter((agent) => agent.status.kind === "ready" && agent.id !== thread?.agent),
    [agents, thread?.agent],
  );
  const supportsProfiles = useApp((s) => s.agents.some((agent) => agent.id === thread?.agent && agent.supportsProfiles));
  const remembersApprovals = useApp((s) => s.agents.some((agent) =>
    agent.id === thread?.agent && agent.remembersApprovals,
  ));

  const panel = panelState && panelState.threadId === threadId ? panelState.tab : null;
  const dialog = dialogState && dialogState.threadId === threadId ? dialogState.kind : null;
  const archived = thread?.archived ?? false;
  const locked = running || archived || archivePending;
  const togglePanel = (tab: PanelTab) => {
    if (threadId) setPanelState(panel === tab ? null : { threadId, tab });
  };
  const openDialog = (kind: Dialog["kind"]) => {
    if (threadId) setDialogState({ kind, threadId });
  };

  // Archiving a worktree thread offers cleanup, but only once the archive actually succeeded.
  const archiveThread = async (id: string, hasBranch: boolean) => {
    await setArchived(id, true);
    const now = store ? Object.values(store.getState().threads).flat().find((t) => t.id === id) : undefined;
    if (hasBranch && now?.archived) setDialogState({ kind: "cleanup", threadId: id });
  };

  // A file edit asked to be shown: open Changes and hand the request to it once.
  const lastSeq = useRef(request?.seq ?? 0);
  useEffect(() => {
    if (!request || request.threadId !== threadId || request.seq <= lastSeq.current) return;
    lastSeq.current = request.seq;
    setPending({ seq: request.seq, turnIndex: request.turnIndex, path: request.path });
    setPanelState({ threadId: request.threadId, tab: "changes" });
  }, [request, threadId]);
  const handled = useCallback((seq: number) => setPending((current) => (current?.seq === seq ? null : current)), []);

  const statusText = archived ? "Archived" : status === "approval" ? "Needs your approval" : status === "running" ? "Working…" : status === "idle" ? "Idle" : "";
  const removedProfile = thread?.profile?.removed === true;
  const changed = stat && (stat.added > 0 || stat.deleted > 0) ? stat : null;

  return (
    <main className="thread-view">
      <header className="th-head">
        <div className="th-id">
          <h1 className="th-title" title={thread?.title}>{thread?.title ?? "No thread selected"}</h1>
          {thread ? (
            <div className="th-meta">
              <span>{project?.name}</span>
              {thread.branch ? <span className="chip" title={thread.branch}><Icon name="branch" /> <span className="mono">{thread.branch}</span></span> : <span>working in repo</span>}
              {thread.profile ? (
                <span className={removedProfile ? "warn" : undefined} title="Login profile">
                  Profile: {thread.profile.label}
                </span>
              ) : null}
              {removedProfile && !archived ? <button type="button" className="btn sm" disabled={locked} onClick={() => openDialog("profile")}>Choose profile</button> : null}
              {statusText ? <span className={status === "approval" && !archived ? "warn" : undefined}>{statusText}</span> : null}
            </div>
          ) : null}
        </div>
        {thread ? (
          <div className="th-actions">
            <ModelMenu
              thread={thread}
              locked={locked}
              running={running}
              handoffTarget={targets[0]?.label}
              handoffDisabled={locked || targets.length === 0}
              onHandoff={() => openDialog("handoff")}
              onSwitchProfile={supportsProfiles ? () => openDialog("profile") : undefined}
            />
            <button type="button" className="btn" title="Changes" aria-pressed={panel === "changes"} onClick={() => togglePanel("changes")}>
              <Icon name="diff" />
              <span className="lbl">Changes</span>
              {changed ? <span className="stat"><span className="a">+{changed.added}</span> <span className="d">−{changed.deleted}</span></span> : null}
            </button>
            <button type="button" className="btn strong" title="Ship" aria-pressed={panel === "ship"} disabled={locked} onClick={() => togglePanel("ship")}>
              <Icon name="ship" />
              <span className="lbl">Ship</span>
            </button>
            <Menu align="end" className="btn icon" trigger={<><span title="More actions" style={{ display: "inline-flex" }}><Icon name="more" /></span><span className="sr">More actions</span></>}>
              <MenuItem disabled={locked || targets.length === 0} onSelect={() => openDialog("handoff")}><Icon name="swap" /> Hand off…</MenuItem>
              {supportsProfiles ? <MenuItem disabled={locked} onSelect={() => openDialog("profile")}><Icon name="swap" /> Switch profile…</MenuItem> : null}
              <MenuItem disabled={running || archivePending} onSelect={() => void (archived ? setArchived(thread.id, false) : archiveThread(thread.id, thread.branch != null))}>
                <Icon name="archive" /> {archived ? "Restore thread" : "Archive thread"}
              </MenuItem>
              {archived && thread.branch ? (
                <>
                  <hr />
                  <MenuItem onSelect={() => openDialog("cleanup")}><Icon name="trash" /> Worktree cleanup…</MenuItem>
                </>
              ) : null}
            </Menu>
          </div>
        ) : null}
      </header>
      <div className="th-body">
        <div className="conv">
          {archived ? (
            <div className="banner" role="status">
              <Icon name="archive" />
              <span>This thread is archived. Restore it to send a message.</span>
              <button type="button" className="btn sm" disabled={running || archivePending} onClick={() => thread && void setArchived(thread.id, false)}>Restore</button>
              {thread?.branch ? <button type="button" className="btn sm" onClick={() => openDialog("cleanup")}>Clean up worktree…</button> : null}
            </div>
          ) : null}
          {error ? (
            <div className="banner" role="alert">
              {error}
            </div>
          ) : null}
          {threadId ? <TranscriptView key={threadId} threadId={threadId} remembersApprovals={remembersApprovals} /> : (
            <div className="empty">
              <h2>Pick up where you left off</h2>
              <p>Select a thread, or start a new one. Each thread keeps its own transcript, branch and worktree.</p>
            </div>
          )}
          <Composer />
        </div>
        {threadId && thread && panel ? (
          <ReviewPanel
            key={threadId}
            threadId={threadId}
            tab={panel}
            worktree={thread.branch != null}
            shipDisabled={locked}
            request={pending}
            onRequestHandled={handled}
            onTab={(tab) => setPanelState({ threadId, tab })}
            onClose={() => setPanelState(null)}
          />
        ) : null}
      </div>
      {thread && !archived && dialog === "handoff" && targets.length > 0 ? (
        <HandoffDialog key={thread.id + thread.agent} thread={thread} targets={targets} onClose={() => setDialogState(null)} />
      ) : null}
      {thread && !archived && dialog === "profile" && supportsProfiles ? (
        <ProfileSwitchDialog key={thread.id + (thread.profile?.id ?? "")} thread={thread} onClose={() => setDialogState(null)} />
      ) : null}
      {thread && archived && dialog === "cleanup" && thread.branch ? <CleanupDialog key={thread.id} thread={thread} onClose={() => setDialogState(null)} /> : null}
    </main>
  );
}
