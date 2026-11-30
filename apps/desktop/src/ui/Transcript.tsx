import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useMemo, useRef } from "react";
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

export function NoThreadState() {
  return (
    <div className="t-empty">
      <h2>Pick up where you left off</h2>
      <p>Select a thread, or start a new one. Each thread keeps its own transcript, branch and worktree.</p>
    </div>
  );
}

export function TranscriptView({ threadId, remembersApprovals }: {
  threadId: string;
  remembersApprovals: boolean;
}) {
  const transcript = useApp((s) => s.transcripts[threadId] ?? emptyTranscript);
  const answer = useApp((s) => s.answerApproval);
  const { blocks } = transcript;
  const thread = useApp((s) => Object.values(s.threads).flat().find((t) => t.id === threadId));
  const agentLabel = useApp((s) => s.agents.find((a) => a.id === thread?.agent)?.label ?? thread?.agent ?? "the agent");
  const notes = useMemo(() => annotate(blocks), [blocks]);
  const scrollRef = useRef<HTMLDivElement>(null);
  const stickToBottom = useRef(true);

  // The compiler skips this component; the virtualizer returns unstable functions by design.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: blocks.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 64,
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
            <div
              key={row.key}
              ref={virtualizer.measureElement}
              data-index={row.index}
              className="row"
              data-group={notes[row.index]?.group || undefined}
              style={{ transform: `translateY(${row.start}px)` }}
            >
              <BlockView block={block} threadId={threadId} turnIndex={notes[row.index]?.turnIndex ?? -1} remembersApprovals={remembersApprovals} onAnswer={(id, d) => void answer(id, d)} />
            </div>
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
