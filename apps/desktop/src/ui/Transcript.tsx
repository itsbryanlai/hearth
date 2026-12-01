import { useVirtualizer } from "@tanstack/react-virtual";
import { memo, useCallback, useEffect, useMemo, useRef } from "react";
import type { ApprovalDecision } from "@hearth/protocol";
import { useApp } from "../state/context";
import { emptyTranscript, type Block } from "../state/transcript";
import { BlockView } from "./Blocks";

const isActivity = (b: Block | undefined) =>
  b?.kind === "reasoning" || b?.kind === "tool" || b?.kind === "fileEdit" || b?.kind === "command";

/** One pass per `blocks` identity: each block's place in its activity run and its 0-based turn. */
function annotate(blocks: Block[]): { group: string; turnIndex: number }[] {
  let users = 0;
  return blocks.map((b, i) => {
    if (b.kind === "user") users += 1;
    if (!isActivity(b)) return { group: "", turnIndex: users - 1 };
    const before = isActivity(blocks[i - 1]);
    const after = isActivity(blocks[i + 1]);
    const group = before ? (after ? "middle" : "last") : after ? "first" : "only";
    return { group, turnIndex: users - 1 };
  });
}

/** A guess at a block's height so unmeasured rows (and the scrollbar) land near the truth. */
function estimate(b: Block | undefined): number {
  switch (b?.kind) {
    case "text":
      return 16 + 22 * Math.max(1, Math.ceil(b.text.length / 85));
    case "user":
      return 16 + 20 + 22 * Math.max(1, Math.ceil(b.text.length / 70));
    case "approval":
      return 130;
    case "error":
      return 56;
    default:
      return 40;
  }
}

/**
 * One virtual row. Memoized so a scroll tick, which re-renders the list, leaves rows that stay on
 * screen alone: only rows entering the window render (and parse) anything.
 */
const Row = memo(function Row({
  block, index, start, group, turnIndex, threadId, remembersApprovals, streaming, onAnswer, measure,
}: {
  block: Block;
  index: number;
  start: number;
  group: string;
  turnIndex: number;
  threadId: string;
  remembersApprovals: boolean;
  streaming: boolean;
  onAnswer: (id: string, d: ApprovalDecision) => void;
  measure: (el: HTMLElement | null) => void;
}) {
  return (
    <div
      ref={measure}
      data-index={index}
      className="row"
      data-group={group || undefined}
      style={{ transform: `translateY(${start}px)` }}
    >
      <BlockView block={block} threadId={threadId} turnIndex={turnIndex} remembersApprovals={remembersApprovals} streaming={streaming} onAnswer={onAnswer} />
    </div>
  );
});

export function TranscriptView({ threadId, remembersApprovals }: {
  threadId: string;
  remembersApprovals: boolean;
}) {
  const transcript = useApp((s) => s.transcripts[threadId] ?? emptyTranscript);
  const answer = useApp((s) => s.answerApproval);
  const { blocks } = transcript;
  const thread = useApp((s) => Object.values(s.threads).flat().find((t) => t.id === threadId));
  const agentLabel = useApp((s) => s.agents.find((a) => a.id === thread?.agent)?.label ?? thread?.agent ?? "the agent");
  const onAnswer = useCallback((id: string, d: ApprovalDecision) => void answer(id, d), [answer]);
  const notes = useMemo(() => annotate(blocks), [blocks]);
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickToBottom = useRef(true);

  // The compiler skips this component; the virtualizer returns unstable functions by design.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: blocks.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => estimate(blocks[i]),
    overscan: 6,
    getItemKey: (i) => blocks[i]?.id ?? i,
  });

  const last = blocks[blocks.length - 1];
  const lastLength = last && "text" in last ? last.text.length : 0;
  useEffect(() => {
    if (stickToBottom.current && blocks.length > 0) {
      virtualizer.scrollToIndex(blocks.length - 1, { align: "end" });
    }
  }, [blocks.length, lastLength, virtualizer]);

  const lastBlock = blocks[blocks.length - 1];
  const working =
    transcript.running &&
    lastBlock !== undefined &&
    lastBlock.kind !== "text" &&
    lastBlock.kind !== "reasoning" &&
    !(lastBlock.kind === "approval" && lastBlock.answer === undefined);

  return (
    <div
      ref={scrollRef}
      className="transcript"
      data-testid="transcript"
      onScroll={(e) => {
        const el = e.currentTarget;
        stickToBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
      }}
    >
      {blocks.length === 0 ? (
        <div className="t-empty">
          <h2>What should {agentLabel} work on?</h2>
          <p>
            Describe the task below.{" "}
            {thread?.branch ? "Changes land on their own branch, in their own worktree." : "Changes land directly in your checkout."}
          </p>
        </div>
      ) : null}
      <div className="transcript-inner" style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map((row) => {
          const block = blocks[row.index];
          if (!block) return null;
          return (
            <Row
              key={row.key}
              block={block}
              index={row.index}
              start={row.start}
              group={notes[row.index]?.group ?? ""}
              turnIndex={notes[row.index]?.turnIndex ?? -1}
              threadId={threadId}
              remembersApprovals={remembersApprovals}
              streaming={transcript.running && row.index === blocks.length - 1}
              onAnswer={onAnswer}
              measure={virtualizer.measureElement}
            />
          );
        })}
      </div>
      {working ? (
        <div className="typing" role="status" aria-label="Working">
          <i /><i /><i />
        </div>
      ) : null}
    </div>
  );
}
