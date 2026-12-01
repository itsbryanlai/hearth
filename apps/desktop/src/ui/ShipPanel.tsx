import { useEffect, useRef, useState } from "react";
import type { CommitResult, PullRequest, PushResult, PushReview, StagedReview } from "../ipc/contract";
import { useApp } from "../state/context";
import { StagedFiles } from "./CommitReview";
import { Icon } from "./kit";

type StepName = "commit" | "push" | "pr";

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

/** Commit what is staged, review a hook-changed commit, push, open the pull request: each step on its own click. */
export function ShipPanel({ threadId, disabled = false }: { threadId: string; disabled?: boolean }) {
  const stagedReview = useApp((s) => s.stagedReview);
  const commitStaged = useApp((s) => s.commitStaged);
  const pendingPushReview = useApp((s) => s.pendingPushReview);
  const confirmPushReview = useApp((s) => s.confirmPushReview);
  const pushBranch = useApp((s) => s.pushBranch);
  const prDraft = useApp((s) => s.prDraft);
  const openPr = useApp((s) => s.openPr);
  const [staged, setStaged] = useState<StagedReview | null>(null);
  const [message, setMessage] = useState("");
  const [committed, setCommitted] = useState<CommitResult | null>(null);
  const [review, setReview] = useState<PushReview | null>(null);
  const [pushed, setPushed] = useState<PushResult | null>(null);
  const [pr, setPr] = useState<PullRequest | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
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
    const draft = await prDraft(threadId);
    setTitle(draft.title);
    setBody(draft.body);
  });
  const refresh = async () => { await loadStaged(); await loadShip(); };

  // Opening the tab reads local state only; nothing is committed, pushed or opened until a click.
  useEffect(() => {
    void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [threadId]);

  const commit = () => run("commit", async () => {
    if (!staged || !staged.files.length || !message.trim()) return;
    setCommitted(await commitStaged(threadId, staged, message));
    setStaged(null);
    // A Git hook may have rewritten the commit: ask which one must be reviewed before pushing.
    setReview(await pendingPushReview(threadId));
  });

  const off = busy || disabled;
  const active = committed === null ? 1 : pushed === null ? 2 : 3;
  const cls = (n: number) => (active === n ? "btn accent" : "btn");
  const branch = committed?.branch ?? staged?.branch;

  return (
    <div className="ship">
      <div className="ship-top">
        <span className="muted">Each step runs only when you click it.</span>
        <button type="button" className="btn sm" disabled={busy} onClick={() => void refresh()}>Refresh</button>
      </div>
      <Step n={1} title="Commit" done={committed !== null} active={active === 1}
        sub={committed ? `Committed ${committed.id} on ${committed.branch}.` : "Review what will be committed, then write the message."}>
        {committed === null ? (
          <div className="stack">
            {staged ? <><div className="muted">Branch: {staged.branch}</div>{staged.files.length ? <StagedFiles files={staged.files} /> : <p className="muted">No staged files.</p>}</> : null}
            <label className="field">Commit message<textarea rows={3} value={message} onChange={(event) => setMessage(event.target.value)} /></label>
            <div>
              <button type="button" className={cls(1)} disabled={off || !staged?.files.length || !message.trim()} onClick={() => void commit()}>
                {busy ? "Working…" : "Commit staged files"}
              </button>
            </div>
          </div>
        ) : null}
        {committed?.hooksChanged ? <p className="note" role="status">A Git hook changed this commit. Review it before pushing.</p> : null}
        {errors.commit ? <p className="note err" role="alert">{errors.commit}</p> : null}
      </Step>
      <Step n={2} title="Push" done={pushed !== null} active={active === 2}
        sub={pushed ? `Pushed ${pushed.branch} to ${pushed.remote}.` : `Sends ${branch ?? "the branch"} to the remote.`}>
        <div className="stack">
          {review ? (
            <>
              <p className="note" role="status">A Git hook changed commit {review.commit}. Review its files before pushing.</p>
              {review.files.length ? <StagedFiles files={review.files} /> : <p className="muted">This commit changes no files.</p>}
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
        sub={pr ? `${pr.created ? "Opened" : "Existing"} pull request: ${pr.url}` : "Drafted from the thread. Nothing is opened until you click."}>
        {pr === null ? (
          <div className="stack">
            <label className="field">Pull request title<input value={title} onChange={(event) => setTitle(event.target.value)} /></label>
            <label className="field">Pull request description<textarea rows={6} value={body} onChange={(event) => setBody(event.target.value)} /></label>
            <div>
              <button type="button" className={cls(3)} disabled={off || !title.trim()} onClick={() => void run("pr", async () => { setPr(await openPr(threadId, title, body)); })}>Open pull request</button>
            </div>
          </div>
        ) : null}
        {errors.pr ? <p className="note err" role="alert">{errors.pr}</p> : null}
      </Step>
    </div>
  );
}
