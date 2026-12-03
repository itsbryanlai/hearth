import { useEffect, useRef, useState } from "react";
import type { CommitResult, PullRequest, PushResult, PushReview, ShipDraft, StagedReview } from "../ipc/contract";
import { useApp } from "../state/context";
import { StagedFiles } from "./CommitReview";
import { Icon } from "./kit";

type StepName = "commit" | "push" | "pr";
type DraftKind = "commit" | "pr";

const commitText = (draft: ShipDraft) => (draft.body ? `${draft.title}\n\n${draft.body}` : draft.title);

function Step({ n, title, sub, done, active, children }: {
  n: number;
  title: string;
  sub: string;
  done: boolean;
  active: boolean;
  children: React.ReactNode;
}) {
  return (
    <div className={`step${done ? " done" : ""}${active ? " active" : ""}`}>
      <span className="num">{done ? <Icon name="check" /> : n}</span>
      <div>
        <h3>{title}</h3>
        <p className="sub">{sub}</p>
        {children}
      </div>
    </div>
  );
}

/** Commit every change in the checkout, review a hook-changed commit, push, open the pull request: each step on its own click. */
export function ShipPanel({ threadId, disabled = false }: { threadId: string; disabled?: boolean }) {
  const stagedReview = useApp((s) => s.stagedReview);
  const commitStaged = useApp((s) => s.commitStaged);
  const pendingPushReview = useApp((s) => s.pendingPushReview);
  const confirmPushReview = useApp((s) => s.confirmPushReview);
  const pushBranch = useApp((s) => s.pushBranch);
  const prDraft = useApp((s) => s.prDraft);
  const openPr = useApp((s) => s.openPr);
  const openPullRequest = useApp((s) => s.openPullRequest);
  const draftCommitMessage = useApp((s) => s.draftCommitMessage);
  const draftPullRequest = useApp((s) => s.draftPullRequest);
  const cancelShipDraft = useApp((s) => s.cancelShipDraft);
  const agentLabel = useApp((s) => {
    const agent = Object.values(s.threads).flat().find((t) => t.id === threadId)?.agent;
    return s.agents.find((a) => a.id === agent)?.label ?? agent ?? "agent";
  });
  const [staged, setStaged] = useState<StagedReview | null>(null);
  const [message, setMessage] = useState("");
  const [committed, setCommitted] = useState<CommitResult | null>(null);
  const [review, setReview] = useState<PushReview | null>(null);
  const [pushed, setPushed] = useState<PushResult | null>(null);
  const [pr, setPr] = useState<PullRequest | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const [hasCommits, setHasCommits] = useState(false);
  const [drafting, setDrafting] = useState<DraftKind | null>(null);
  const [replacing, setReplacing] = useState<{ kind: DraftKind; draft: ShipDraft } | null>(null);
  // The user typed in the field since it was loaded or last drafted: a draft must ask first.
  const [edited, setEdited] = useState({ commit: false, pr: false });
  const stopped = useRef(false);
  const [errors, setErrors] = useState<Partial<Record<StepName, string>>>({});
  const pending = useRef(false);

  async function run(step: StepName, action: () => Promise<void>) {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setErrors((e) => ({ ...e, [step]: undefined }));
    try { await action(); }
    catch (e) { setErrors((all) => ({ ...all, [step]: e instanceof Error ? e.message : String(e) })); }
    finally { pending.current = false; setBusy(false); }
  }

  const loadStaged = () => run("commit", async () => { setStaged(await stagedReview(threadId)); });
  const loadShip = () => run("push", async () => {
    setReview(await pendingPushReview(threadId));
    setHasCommits(false);
    const draft = await prDraft(threadId);
    setTitle(draft.title);
    setBody(draft.body);
    setHasCommits(true);
    setEdited((e) => ({ ...e, pr: false }));
  });
  const refresh = async () => { await loadStaged(); await loadShip(); };

  // Opening the tab reads local state only; nothing is committed, pushed or opened until a click.
  useEffect(() => {
    void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [threadId]);

  const apply = (kind: DraftKind, draft: ShipDraft) => {
    if (kind === "commit") setMessage(commitText(draft));
    else { setTitle(draft.title); setBody(draft.body); }
    setEdited((e) => ({ ...e, [kind]: false }));
    setReplacing(null);
  };

  /** One click asks the thread's agent for text; a second click on "Stop" ends it. */
  async function draft(kind: DraftKind) {
    if (drafting) {
      stopped.current = true;
      await cancelShipDraft(threadId).catch(() => {});
      return;
    }
    stopped.current = false;
    setDrafting(kind);
    setReplacing(null);
    setErrors((e) => ({ ...e, [kind]: undefined }));
    try {
      const result = await (kind === "commit" ? draftCommitMessage(threadId) : draftPullRequest(threadId));
      if (stopped.current) return;
      if (edited[kind]) setReplacing({ kind, draft: result });
      else apply(kind, result);
    } catch (e) {
      if (!stopped.current) setErrors((all) => ({ ...all, [kind]: e instanceof Error ? e.message : String(e) }));
    } finally { setDrafting(null); }
  }

  const draftButton = (kind: DraftKind, unavailable: boolean) => (
    <button type="button" className="btn" disabled={drafting !== null ? drafting !== kind : unavailable} onClick={() => void draft(kind)}>
      {drafting === kind ? "Stop" : `Draft with ${agentLabel}`}
    </button>
  );

  const replaceNote = (kind: DraftKind) => replacing?.kind === kind ? (
    <p className="note" role="status">
      Replace your text with the draft?{" "}
      <button type="button" className="btn sm" onClick={() => apply(kind, replacing.draft)}>Replace</button>{" "}
      <button type="button" className="btn sm" onClick={() => setReplacing(null)}>Keep mine</button>
    </p>
  ) : null;

  const commit = () => run("commit", async () => {
    if (!staged || !staged.files.length || !message.trim()) return;
    setCommitted(await commitStaged(threadId, staged, message));
    setStaged(null);
    // A Git hook may have rewritten the commit: ask which one must be reviewed before pushing.
    setReview(await pendingPushReview(threadId));
  });

  const off = busy || disabled || drafting !== null;
  const draftOff = busy || disabled;
  const active = committed === null ? 1 : pushed === null ? 2 : 3;
  const cls = (n: number) => (active === n ? "btn accent" : "btn");
  const branch = committed?.branch ?? staged?.branch;

  return (
    <div className="ship">
      <div className="ship-top">
        <span className="muted">Each step runs only when you click it.</span>
        <button type="button" className="btn sm" disabled={busy || drafting !== null} onClick={() => void refresh()}>Refresh</button>
      </div>
      <Step n={1} title="Commit" done={committed !== null} active={active === 1}
        sub={committed ? `Committed ${committed.id} on ${committed.branch}.` : "Review what will be committed, then write the message."}>
        {committed === null ? (
          <div className="stack">
            {staged ? <><div className="muted">Branch: {staged.branch}</div>{staged.files.length ? <StagedFiles files={staged.files} /> : <p className="muted">No changes to commit.</p>}</> : null}
            <label className="field">Commit message<textarea rows={3} value={message} onChange={(event) => { setMessage(event.target.value); setEdited((e) => ({ ...e, commit: true })); }} /></label>
            {replaceNote("commit")}
            <div className="ship-actions">
              {draftButton("commit", draftOff || !staged?.files.length)}
              <button type="button" className={cls(1)} disabled={off || !staged?.files.length || !message.trim()} onClick={() => void commit()}>
                {busy ? "Working…" : "Commit changes"}
              </button>
            </div>
          </div>
        ) : null}
        {committed?.hooksChanged && review === null ? <p className="note" role="status">A Git hook changed this commit. Review it before pushing.</p> : null}
        {errors.commit ? <p className="note err" role="alert">{errors.commit}</p> : null}
      </Step>
      <Step n={2} title="Push" done={pushed !== null} active={active === 2}
        sub={pushed ? `Pushed ${pushed.branch} to ${pushed.remote}.` : `Sends ${branch ?? "the branch"} to the remote.`}>
        <div className="stack">
          {review ? (
            <>
              <p className="note" role="status">A Git hook changed commit {review.commit}. Review its files before pushing.</p>
              {review.files.length ? <StagedFiles files={review.files} label="Files in the commit" /> : <p className="muted">This commit changes no files.</p>}
              <div>
                <button type="button" className="btn" disabled={off} onClick={() => void run("push", async () => { await confirmPushReview(threadId, review.commit); setReview(null); })}>Mark commit reviewed</button>
              </div>
            </>
          ) : null}
          {pushed === null ? (
            <div>
              <button type="button" className={cls(2)} disabled={off || review !== null} onClick={() => void run("push", async () => { setPushed(await pushBranch(threadId)); })}>Push</button>
            </div>
          ) : null}
          {errors.push ? <p className="note err" role="alert">{errors.push}</p> : null}
        </div>
      </Step>
      <Step n={3} title="Pull request" done={pr !== null} active={active === 3}
        sub={pr ? `${pr.created ? "Opened" : "Existing"} pull request.` : "Drafted from the thread. Nothing is opened until you click."}>
        {pr === null ? (
          <div className="stack">
            <label className="field">Pull request title<input value={title} onChange={(event) => { setTitle(event.target.value); setEdited((e) => ({ ...e, pr: true })); }} /></label>
            <label className="field">Pull request description<textarea rows={6} value={body} onChange={(event) => { setBody(event.target.value); setEdited((e) => ({ ...e, pr: true })); }} /></label>
            {replaceNote("pr")}
            <div className="ship-actions">
              {draftButton("pr", draftOff || !hasCommits)}
              <button type="button" className={cls(3)} disabled={off || !title.trim()} onClick={() => void run("pr", async () => { setPr(await openPr(threadId, title, body)); })}>Open pull request</button>
            </div>
          </div>
        ) : null}
        {pr ? (
          <div className="ship-actions">
            <button type="button" className="btn link" onClick={() => void run("pr", async () => { await openPullRequest(threadId); })}>{pr.url}</button>
            <button type="button" className="btn sm" onClick={() => { void navigator.clipboard.writeText(pr.url).then(() => setCopied(true), () => setCopied(false)); }}>Copy</button>
            {copied ? <span className="muted" role="status">Copied</span> : null}
          </div>
        ) : null}
        {errors.pr ? <p className="note err" role="alert">{errors.pr}</p> : null}
      </Step>
    </div>
  );
}
