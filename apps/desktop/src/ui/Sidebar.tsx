import { useState } from "react";
import type { ThreadSummary } from "../ipc/contract";
import { useApp } from "../state/context";
import { threadStatus } from "../state/threadStatus";
import { AddProjectDialog } from "./dialogs/AddProjectDialog";
import { NewThreadDialog } from "./dialogs/NewThreadDialog";
import { SettingsDialog } from "./dialogs/SettingsDialog";
import { UsageDialog } from "./dialogs/UsageDialog";
import { AgentGlyph } from "./kit/AgentGlyph";
import { RemoveProjectDialog } from "./dialogs/RemoveProjectDialog";
import { Icon } from "./kit/Icon";
import { Menu, MenuItem } from "./kit/Menu";

/** Each hand-off sub-thread goes right after its parent; others keep their order. */
function underParents(list: ThreadSummary[]): ThreadSummary[] {
  const ids = new Set(list.map((t) => t.id));
  const isChild = (t: ThreadSummary) => !!t.parentThreadId && ids.has(t.parentThreadId);
  return list
    .filter((t) => !isChild(t))
    .flatMap((t) => [t, ...list.filter((c) => isChild(c) && c.parentThreadId === t.id)]);
}

const STATUS_TEXT = { approval: "needs approval", running: "working", idle: "" } as const;

type DialogState = { kind: "new"; projectId: string } | { kind: "usage" } | { kind: "settings" } | { kind: "project" } | { kind: "remove"; projectId: string } | null;

export function Sidebar() {
  const projects = useApp((s) => s.projects);
  const agents = useApp((s) => s.agents);
  const threads = useApp((s) => s.threads);
  const transcripts = useApp((s) => s.transcripts);
  const active = useApp((s) => s.activeThreadId);
  const select = useApp((s) => s.selectThread);
  const [showArchived, setShowArchived] = useState(false);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [dialog, setDialog] = useState<DialogState>(null);

  const activeProject = projects.find((p) => (threads[p.id] ?? []).some((t) => t.id === active)) ?? projects[0];
  const toggle = (id: string) => setCollapsed((prev) => {
    const next = new Set(prev);
    if (!next.delete(id)) next.add(id);
    return next;
  });

  return (
    <nav className="sidebar" aria-label="Projects">
      <div className="sb-top"><span className="brand">Hearth</span></div>
      <div className="sb-actions">
        <button type="button" className="btn strong" disabled={!activeProject || agents.length === 0} onClick={() => activeProject && setDialog({ kind: "new", projectId: activeProject.id })}>
          <Icon name="plus" /> New thread
        </button>
      </div>
      <div className="sb-scroll">
        {projects.map((p) => {
          const open = !collapsed.has(p.id);
          const list = underParents((threads[p.id] ?? []).filter((t) => showArchived || !t.archived));
          return (
            <section key={p.id} className="project">
              <div className="proj-head">
                <button type="button" className="proj-toggle" aria-expanded={open} title={p.path} onClick={() => toggle(p.id)}>
                  <Icon name="chev" /><span className="proj-name">{p.name}</span>
                </button>
                <button type="button" className="btn ghost icon sm proj-add" aria-label={`New thread in ${p.name}`} title={`New thread in ${p.name}`} disabled={agents.length === 0} onClick={() => setDialog({ kind: "new", projectId: p.id })}>
                  <Icon name="plus" />
                </button>
                <Menu align="end" className="btn ghost icon sm proj-add" trigger={<><span title={`Actions for ${p.name}`} style={{ display: "inline-flex" }}><Icon name="more" /></span><span className="sr">{`Actions for ${p.name}`}</span></>}>
                  <MenuItem onSelect={() => setDialog({ kind: "remove", projectId: p.id })}>Remove from Hearth…</MenuItem>
                </Menu>
              </div>
              {open ? (
                list.length === 0 ? <p className="sb-empty">No threads yet</p> : (
                  <ul className="threads">
                    {list.map((t) => {
                      const status = threadStatus(transcripts[t.id]);
                      const label = agents.find((a) => a.id === t.agent)?.label ?? t.agent;
                      const meta = t.archived ? "archived" : status ? STATUS_TEXT[status] : "";
                      return (
                        <li key={t.id}>
                          <button
                            type="button"
                            className={`thread${t.parentThreadId ? " child" : ""}${t.archived ? " archived" : ""}`}
                            aria-current={t.id === active}
                            onClick={() => void select(t.id)}
                          >
                            {status ? <span className={`dot s-${status}`} aria-hidden="true" /> : <span className="dot-slot" aria-hidden="true" />}
                            <span>
                              <span className="t-title">{t.title}</span>
                              <span className="t-meta">
                                <AgentGlyph agent={t.agent} label={label} />
                                <span>{t.branch ? t.branch.replace(/^hearth\//, "") : "in repo"}</span>
                                {meta ? <span>{meta}</span> : null}
                              </span>
                            </span>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )
              ) : null}
            </section>
          );
        })}
      </div>
      <div className="sb-foot">
        <button type="button" className="btn ghost sm" onClick={() => setDialog({ kind: "usage" })}><Icon name="bars" /> Usage</button>
        <button type="button" className="btn ghost icon" aria-label="Settings" title="Settings" onClick={() => setDialog({ kind: "settings" })}><Icon name="gear" /></button>
        <button type="button" className="btn ghost sm" aria-pressed={showArchived} onClick={() => setShowArchived(!showArchived)}>{showArchived ? "Hide archived" : "Show archived"}</button>
        <span className="grow" />
        <button type="button" className="btn ghost icon" aria-label="Add project" title="Add project" onClick={() => setDialog({ kind: "project" })}><Icon name="folder" /></button>
      </div>
      {dialog?.kind === "new" ? <NewThreadDialog projectId={dialog.projectId} onClose={() => setDialog(null)} /> : null}
      {dialog?.kind === "usage" ? <UsageDialog onClose={() => setDialog(null)} /> : null}
      {dialog?.kind === "settings" ? <SettingsDialog onClose={() => setDialog(null)} /> : null}
      {dialog?.kind === "remove" ? <RemoveProjectDialog projectId={dialog.projectId} onClose={() => setDialog(null)} /> : null}
      {dialog?.kind === "project" ? <AddProjectDialog onClose={() => setDialog(null)} /> : null}
    </nav>
  );
}
