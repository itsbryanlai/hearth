import { useVirtualizer } from "@tanstack/react-virtual";
import { useRef, useState } from "react";
import type { CommitResult, StagedReview } from "../ipc/contract";
import { useApp } from "../state/context";

export function StagedFiles({ files }: { files: StagedReview["files"] }) {
  const scrollRef = useRef<HTMLDivElement>(null);
  // eslint-disable-next-line react-hooks/incompatible-library
  const rows = useVirtualizer({ count: files.length, getScrollElement: () => scrollRef.current, estimateSize: () => 28, overscan: 6 });
  const decoder = new TextDecoder();
  return (
    <div ref={scrollRef} className="staged-files" aria-label="Staged files">
      <div style={{ height: rows.getTotalSize(), position: "relative" }}>
        {rows.getVirtualItems().map((row) => {
          const file = files[row.index];
          return file ? <div key={row.key} className="staged-file" style={{ transform: `translateY(${row.start}px)` }}>{file.status} {decoder.decode(new Uint8Array(file.path))}</div> : null;
        })}
      </div>
    </div>
  );
}

export function CommitReview({ threadId, disabled = false }: { threadId: string; disabled?: boolean }) {
  const stagedReview = useApp((s) => s.stagedReview);
  const commitStaged = useApp((s) => s.commitStaged);
  const [open, setOpen] = useState(false);
  const [review, setReview] = useState<StagedReview | null>(null);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState<CommitResult | null>(null);
  const pending = useRef(false);

  async function refresh() {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try { setReview(await stagedReview(threadId)); }
    catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { pending.current = false; setBusy(false); }
  }

  async function commit() {
    if (pending.current || !review || !review.files.length || !message.trim()) return;
    pending.current = true;
    setBusy(true);
    setError("");
    try { setResult(await commitStaged(threadId, review, message)); setReview(null); }
    catch (e) { setError(e instanceof Error ? e.message : String(e)); }
    finally { pending.current = false; setBusy(false); }
  }

  if (!open) return <button type="button" disabled={disabled} onClick={() => { setOpen(true); void refresh(); }}>Commit</button>;
  return (
    <section className="commit-review" aria-label="Commit review">
      <div className="commit-review-actions">
        <strong>Review staged files</strong>
        <button type="button" disabled={busy} onClick={() => void refresh()}>Refresh</button>
        <button type="button" disabled={busy} onClick={() => setOpen(false)}>Close</button>
      </div>
      {review ? <><div>Branch: {review.branch}</div>{review.files.length ? <StagedFiles files={review.files} /> : <p>No staged files.</p>}</> : null}
      {result ? <p>Committed {result.id} on {result.branch}.</p> : null}
      {result?.hooksChanged ? <p role="status">A Git hook changed this commit. Review it before pushing.</p> : null}
      {error ? <p role="alert">{error}</p> : null}
      <label>Commit message<textarea value={message} onChange={(event) => setMessage(event.target.value)} /></label>
      <button type="button" disabled={busy || !review?.files.length || !message.trim()} onClick={() => void commit()}>{busy ? "Working…" : "Commit staged files"}</button>
    </section>
  );
}
