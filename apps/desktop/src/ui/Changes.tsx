import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef, useState } from "react";
import type { DiffFile, DiffRow, FileDiff, ReviewTurn, WorktreeReview } from "../ipc/contract";
import { useApp } from "../state/context";
import type { HighlightedHunk, Span } from "./diffHighlight";
import { diffLanguage } from "./diffLanguage";
import { Segmented } from "./kit";

type Load<T> = { kind: "loading" } | { kind: "error" } | { kind: "ready"; value: T };

/** A request to show one file as of one turn (from a file edit in the transcript). */
export type ChangesFocus = { seq: number; turnIndex: number; path: string };

function Empty({ reason }: { reason: string }) {
  return (
    <div className="panel-empty">
      <b>Nothing to review</b>
      <p>{reason}</p>
    </div>
  );
}

function Note({ children, alert }: { children: string; alert?: boolean }) {
  return <p className="panel-note" role={alert ? "alert" : undefined}>{children}</p>;
}

export function Changes({ threadId, worktree, request, onRequestHandled }: {
  threadId: string;
  worktree: boolean;
  /** A pending request to show a turn and file; `onRequestHandled` is called once it is applied. */
  request: ChangesFocus | null;
  onRequestHandled: (seq: number) => void;
}) {
  const [scope, setScope] = useState<"turn" | "worktree">("turn");
  const [refresh, setRefresh] = useState(0);
  const reviewTurns = useApp((s) => s.reviewTurns);
  const [turns, setTurns] = useState<Load<ReviewTurn[]>>({ kind: "loading" });
  const [turnId, setTurnId] = useState("");
  const [focus, setFocus] = useState<{ seq: number; path: string } | null>(null);
  useEffect(() => {
    let live = true;
    void reviewTurns(threadId).then((value) => {
      if (live) {
        setTurns({ kind: "ready", value });
        setTurnId([...value].reverse().find((turn) => turn.available)?.turnId ?? value.at(-1)?.turnId ?? "");
      }
    }, () => { if (live) setTurns({ kind: "error" }); });
    return () => { live = false; };
  }, [threadId, reviewTurns]);

  // Show the requested turn and file once the turn list is known; a bad index leaves the default turn.
  useEffect(() => {
    if (!request || turns.kind === "loading") return;
    const turn = turns.kind === "ready" ? turns.value[request.turnIndex] : undefined;
    // eslint-disable-next-line react-hooks/set-state-in-effect
    setScope("turn");
    if (turn) {
      setTurnId(turn.turnId);
      setFocus({ seq: request.seq, path: request.path });
    }
    onRequestHandled(request.seq);
  }, [request, turns, onRequestHandled]);

  let content;
  if (turns.kind === "loading") content = <Note>Loading turns…</Note>;
  else if (turns.kind === "error") content = <Note alert>Could not load turns.</Note>;
  else if (turns.value.length === 0) content = <Empty reason="No turns to review." />;
  else content = (
    <>
      <div className="turns" role="group" aria-label="Turn">
        {turns.value.map((turn) => (
          <button
            key={turn.turnId}
            type="button"
            className="turn-chip"
            aria-pressed={turn.turnId === turnId}
            disabled={!turn.available && turn.turnId !== turnId}
            title={turn.label}
            onClick={() => { setFocus(null); setTurnId(turn.turnId); }}
          >
            {turn.label}
          </button>
        ))}
      </div>
      {turnId ? <TurnChanges key={`${turnId}:${focus?.seq ?? 0}`} threadId={threadId} turnId={turnId} focusPath={focus?.path} /> : null}
    </>
  );
  return (
    <section className="changes-pane" aria-label="Changes">
      <div className="panel-bar">
        {worktree ? (
          <>
            <Segmented
              label="Scope"
              value={scope}
              options={[{ value: "turn", label: "By turn" }, { value: "worktree", label: "Whole worktree" }]}
              onChange={setScope}
            />
            <span className="muted caption">{scope === "worktree" ? "Everything changed on this branch against its base" : "What the agent changed in one turn"}</span>
            {scope === "worktree" ? <button type="button" className="btn sm" onClick={() => setRefresh((n) => n + 1)}>Refresh</button> : null}
          </>
        ) : (
          <span className="muted caption">Working in repo: only per-turn changes are available.</span>
        )}
      </div>
      {scope === "worktree" && worktree ? <WorktreeChanges key={refresh} threadId={threadId} /> : content}
    </section>
  );
}

type Scope = { kind: "turn"; id: string } | { kind: "worktree"; id: string };

function TurnChanges({ threadId, turnId, focusPath }: { threadId: string; turnId: string; focusPath: string | undefined }) {
  const load = useApp((s) => s.turnDiffFiles);
  const [files, setFiles] = useState<Load<DiffFile[] | null>>({ kind: "loading" });
  useEffect(() => {
    let live = true;
    void load(threadId, turnId).then(
      (value) => { if (live) setFiles({ kind: "ready", value }); },
      () => { if (live) setFiles({ kind: "error" }); },
    );
    return () => { live = false; };
  }, [threadId, turnId, load]);
  return <ChangesFiles threadId={threadId} scope={{ kind: "turn", id: turnId }} files={files} focusPath={focusPath} />;
}

function WorktreeChanges({ threadId }: { threadId: string }) {
  const start = useApp((s) => s.startWorktreeReview);
  const capture = useApp((s) => s.worktreeDiffFiles);
  const release = useApp((s) => s.releaseWorktreeReview);
  const [review, setReview] = useState<Load<WorktreeReview | null>>({ kind: "loading" });
  useEffect(() => {
    let live = true;
    let id: string | undefined;
    void (async () => {
      try {
        const reserved = await start(threadId);
        if (!live) {
          await release(threadId, reserved).catch(() => {});
          return;
        }
        id = reserved;
        const value = await capture(threadId, reserved);
        if (live) {
          setReview({ kind: "ready", value });
        }
      } catch {
        if (live) {
          setReview({ kind: "error" });
        }
      }
    })();
    return () => {
      live = false;
      if (id !== undefined) {
        void release(threadId, id).catch(() => {});
      }
    };
  }, [threadId, start, capture, release]);
  if (review.kind === "loading") return <Note>Loading files…</Note>;
  if (review.kind === "error") return <Note alert>Could not load changes.</Note>;
  if (review.value === null) return <Empty reason="Worktree changes unavailable." />;
  return <ChangesFiles threadId={threadId} scope={{ kind: "worktree", id: review.value.id }} files={{ kind: "ready", value: review.value.files }} focusPath={undefined} />;
}

function ChangesFiles({ threadId, scope, files, focusPath }: { threadId: string; scope: Scope; files: Load<DiffFile[] | null>; focusPath: string | undefined }) {
  const [selected, setSelected] = useState("");
  const scrollRef = useRef<HTMLDivElement>(null);
  const list = files.kind === "ready" ? files.value ?? [] : [];
  const fileId = selected || (focusPath ? list.find((file) => file.path === focusPath)?.id : undefined) || list[0]?.id || "";
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: list.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 30,
    overscan: 6,
  });
  if (files.kind === "loading") return <Note>Loading files…</Note>;
  if (files.kind === "error") return <Note alert>Could not load changes.</Note>;
  if (files.value === null) return <Empty reason={scope.kind === "turn" ? "Snapshot unavailable for this turn." : "Worktree changes unavailable."} />;
  if (files.value.length === 0) return <Empty reason={scope.kind === "turn" ? "No files changed in this turn." : "No files changed in this worktree."} />;
  return (
    <div className="changes-body">
      <nav className="files" aria-label="Changed files" ref={scrollRef}>
        <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {virtualizer.getVirtualItems().map((row) => {
            const file = list[row.index];
            if (!file) return null;
            const letter = file.status.slice(0, 1).toUpperCase();
            return (
              <button
                key={file.id}
                type="button"
                className="file"
                aria-current={file.id === fileId ? "true" : undefined}
                title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}
                style={{ transform: `translateY(${row.start}px)` }}
                onClick={() => setSelected(file.id)}
              >
                <span className={`st ${letter}`}>{letter}</span>
                <span className="fn">{file.oldPath ? `${file.oldPath} → ` : ""}{file.path}</span>
              </button>
            );
          })}
        </div>
      </nav>
      {fileId ? <FileChanges key={fileId} threadId={threadId} scope={scope} fileId={fileId} path={list.find((file) => file.id === fileId)?.path ?? ""} /> : null}
    </div>
  );
}

type DisplayRow =
  | { kind: "header"; text: string }
  | { kind: "unified"; row: DiffRow; hunkIndex: number; rowIndex: number }
  | { kind: "split"; left: DiffRow | undefined; right: DiffRow | undefined; notice: DiffRow | undefined; hunkIndex: number; leftIndex: number | null; rightIndex: number | null };

function SourceText({ text, spans }: { text: string; spans: Span[] | undefined }) {
  if (!spans?.length) return text;
  return spans.map((span, index) => <span key={index} className={`syntax-${span.kind}`}>{span.text}</span>);
}

function RowContent({ row, highlights }: { row: DisplayRow; highlights: HighlightedHunk[] | undefined }) {
  if (row.kind === "header") return row.text;
  if (row.kind === "split") {
    if (row.notice) return <span className="diff-notice">{row.notice.text}</span>;
    return (
      <>
        <span className={`diff-cell ${row.left?.kind ?? ""}`}>
          {row.left ? <>{row.left.oldLine ?? ""} {row.left.kind === "delete" ? "−" : " "} <SourceText text={row.left.text} spans={row.leftIndex === null ? undefined : highlights?.[row.hunkIndex]?.old[row.leftIndex]} /></> : ""}
        </span>
        <span className={`diff-cell ${row.right?.kind ?? ""}`}>
          {row.right ? <>{row.right.newLine ?? ""} {row.right.kind === "add" ? "+" : " "} <SourceText text={row.right.text} spans={row.rightIndex === null ? undefined : highlights?.[row.hunkIndex]?.new[row.rightIndex]} /></> : ""}
        </span>
      </>
    );
  }
  let marker = " ";
  if (row.row.kind === "add") marker = "+";
  else if (row.row.kind === "delete") marker = "−";
  return <span>{row.row.oldLine ?? ""} {row.row.newLine ?? ""} {marker} <SourceText text={row.row.text} spans={highlights?.[row.hunkIndex]?.[row.row.kind === "delete" ? "old" : "new"][row.rowIndex]} /></span>;
}

function FileChanges({ threadId, scope, fileId, path }: { threadId: string; scope: Scope; fileId: string; path: string }) {
  const loadTurn = useApp((s) => s.turnDiffFile);
  const loadWorktree = useApp((s) => s.worktreeDiffFile);
  const [diff, setDiff] = useState<Load<FileDiff | null>>({ kind: "loading" });
  const [split, setSplit] = useState(false);
  const [highlighted, setHighlighted] = useState<{ diff: FileDiff; hunks: HighlightedHunk[] } | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const rows = useMemo<DisplayRow[]>(() => {
    if (diff.kind !== "ready" || !diff.value) return [];
    return diff.value.hunks.flatMap((h, hunkIndex): DisplayRow[] => {
      const header: DisplayRow = { kind: "header", text: h.header };
      if (!split) return [header, ...h.rows.map((row, rowIndex): DisplayRow => ({ kind: "unified", row, hunkIndex, rowIndex }))];
      return [header, ...h.splitRows.map((pair): DisplayRow => ({
        kind: "split",
        hunkIndex, leftIndex: pair.left, rightIndex: pair.right,
        left: pair.left === null ? undefined : h.rows[pair.left],
        right: pair.right === null ? undefined : h.rows[pair.right],
        notice: pair.notice === null ? undefined : h.rows[pair.notice],
      }))];
    });
  }, [diff, split]);
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 24,
    overscan: 10,
  });
  useEffect(() => {
    let live = true;
    const request = scope.kind === "turn" ? loadTurn(threadId, scope.id, fileId) : loadWorktree(threadId, scope.id, fileId);
    void request.then(
      (value) => { if (live) setDiff({ kind: "ready", value }); },
      () => { if (live) setDiff({ kind: "error" }); },
    );
    return () => { live = false; };
  }, [threadId, scope.kind, scope.id, fileId, loadTurn, loadWorktree]);

  useEffect(() => {
    if (diff.kind !== "ready" || !diff.value || diff.value.binary || typeof Worker === "undefined" || !diffLanguage(path)) return;
    const value = diff.value;
    let worker: Worker | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const frame = requestAnimationFrame(() => {
      timer = setTimeout(() => {
        try {
          worker = new Worker(new URL("./diffHighlight.worker.ts", import.meta.url), { type: "module" });
          worker.onmessage = (event: MessageEvent<HighlightedHunk[] | null>) => {
            if (event.data) setHighlighted({ diff: value, hunks: event.data });
          };
          worker.postMessage({ path, diff: value });
        } catch {
          worker?.terminate();
          worker = undefined;
        }
      }, 0);
    });
    return () => {
      cancelAnimationFrame(frame);
      if (timer !== undefined) clearTimeout(timer);
      if (worker) {
        worker.onmessage = null;
        worker.terminate();
      }
    };
  }, [diff, path, threadId, scope.kind, scope.id, fileId]);

  const highlights = diff.kind === "ready" && highlighted?.diff === diff.value ? highlighted.hunks : undefined;

  let content;
  if (diff.kind === "loading") content = <Note>Loading diff…</Note>;
  else if (diff.kind === "error") content = <Note alert>Could not load diff.</Note>;
  else if (diff.value === null) content = <Note>{scope.kind === "turn" ? "Snapshot unavailable for this turn." : "Worktree changes unavailable."}</Note>;
  else if (diff.value.binary) content = <Note>Binary file; diff unavailable.</Note>;
  else if (rows.length === 0) content = <Note>No textual changes.</Note>;
  else content = (
    <div className="diff-scroll" ref={scrollRef} tabIndex={0} aria-label="File diff">
      <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
        {virtualizer.getVirtualItems().map((item) => {
          const row = rows[item.index];
          if (!row) return null;
          const rowClass = row.kind === "unified" ? row.row.kind : row.kind === "split" ? row.left?.kind ?? row.right?.kind ?? "notice" : "header";
          return (
            <div key={item.key} className={`diff-row ${rowClass} ${row.kind}`} style={{ transform: `translateY(${item.start}px)` }}>
              <RowContent row={row} highlights={highlights} />
            </div>
          );
        })}
      </div>
    </div>
  );
  return (
    <div className="diff-wrap">
      <div className="diff-top">
        <span className="path" title={path}>{path}</span>
        <Segmented
          label="Diff layout"
          value={split ? "split" : "unified"}
          options={[{ value: "unified", label: "Unified" }, { value: "split", label: "Side by side" }]}
          onChange={(layout) => setSplit(layout === "split")}
        />
      </div>
      {content}
    </div>
  );
}
