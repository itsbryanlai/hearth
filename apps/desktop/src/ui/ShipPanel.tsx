import { useRef, useState } from "react";
import type { PullRequest, PushResult, PushReview } from "../ipc/contract";
import { useApp } from "../state/context";
import { StagedFiles } from "./CommitReview";

/** Review a hook-changed commit, push the branch, open the pull request: each step on its own click. */
export function ShipPanel({ threadId, disabled = false }: { threadId: string; disabled?: boolean }) {
  const pendingPushReview = useApp((s) => s.pendingPushReview);
  const confirmPushReview = useApp((s) => s.confirmPushReview);
  const pushBranch = useApp((s) => s.pushBranch);
  const prDraft = useApp((s) => s.prDraft);
  const openPr = useApp((s) => s.openPr);
  const [open, setOpen] = useState(false);
  const [review, setReview] = useState<PushReview | null>(null);
  const [pushed, setPushed] = useState<PushResult | null>(null);
  const [pr, setPr] = useState<PullRequest | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef(false);

  async function run(step: () => Promise<void>) {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try { await step(); }
    catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { pending.current = false; setBusy(false); }
  }

  const load = () => run(async () => {
    setReview(await pendingPushReview(threadId));
    const draft = await prDraft(threadId);
    setTitle(draft.title);
    setBody(draft.body);
  });

  if (!open) return <button type="button" disabled={disabled} onClick={() => { setOpen(true); void load(); }}>Ship</button>;
  return (
    <section className="commit-review" aria-label="Ship">
      <div className="commit-review-actions">
        <strong>Push and open a pull request</strong>
        <button type="button" disabled={busy} onClick={() => void load()}>Refresh</button>
        <button type="button" disabled={busy} onClick={() => setOpen(false)}>Close</button>
      </div>
      {review ? (
        <>
          <p role="status">A Git hook changed commit {review.commit}. Review its files before pushing.</p>
          {review.files.length ? <StagedFiles files={review.files} /> : <p>This commit changes no files.</p>}
          <button type="button" disabled={busy || disabled} onClick={() => void run(async () => { await confirmPushReview(threadId, review.commit); setReview(null); })}>Mark commit reviewed</button>
        </>
      ) : null}
      <button type="button" disabled={busy || disabled || review !== null} onClick={() => void run(async () => { setPushed(await pushBranch(threadId)); })}>Push</button>
      {pushed ? <p>Pushed {pushed.branch} to {pushed.remote}.</p> : null}
      <label>Pull request title<input value={title} onChange={(event) => setTitle(event.target.value)} /></label>
      <label>Pull request description<textarea value={body} onChange={(event) => setBody(event.target.value)} /></label>
      <button type="button" disabled={busy || disabled || !title.trim()} onClick={() => void run(async () => { setPr(await openPr(threadId, title, body)); })}>Open pull request</button>
      {pr ? <p>{pr.created ? "Opened" : "Existing"} pull request: {pr.url}</p> : null}
      {error ? <p role="alert">{error}</p> : null}
    </section>
  );
}
