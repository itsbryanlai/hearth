import type { ApprovalDecision } from "@hearth/protocol";
import { useState } from "react";
import { useApp } from "../state/context";
import type { Block } from "../state/transcript";
import { Markdown } from "./Markdown";
import { Icon, type IconName } from "./kit";

function Disclosure({
  icon,
  label,
  mono,
  tag,
  children,
}: {
  icon: IconName;
  label: string;
  mono?: boolean;
  tag?: React.ReactNode;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="act-row" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <Icon name={icon} />
        <span className={mono ? "lbl mono" : "lbl"}>{label}</span>
        {tag}
        <span className="chev"><Icon name="chev" /></span>
      </button>
      {open ? <div className="act-body">{children}</div> : null}
    </>
  );
}

const STATUS_TAG = { running: "run", completed: "", failed: "failed" } as const;

/** One row of a run of activity blocks; the row wrapper's data-group lets CSS draw the shared frame. */
function ActivityRow({
  block,
  threadId,
  turnIndex,
}: {
  block: Block;
  threadId: string;
  turnIndex: number;
}) {
  const openChangesAt = useApp((s) => s.openChangesAt);
  let body: React.ReactNode = null;
  if (block.kind === "reasoning") {
    body = (
      <Disclosure icon="spark" label="Reasoning">
        <div className="think">{block.text}</div>
      </Disclosure>
    );
  } else if (block.kind === "tool") {
    body = (
      <Disclosure
        icon="tool"
        label={block.title}
        tag={<span className={`tag ${STATUS_TAG[block.status]}`}>{block.status}</span>}
      >
        <pre>{block.output === "" ? "(no output)" : block.output}</pre>
      </Disclosure>
    );
  } else if (block.kind === "command") {
    body = (
      <div className="act-row">
        <Icon name="term" />
        <span className="lbl mono">$ {block.command}</span>
        {block.exitCode !== undefined ? (
          <span className={block.exitCode !== 0 ? "tag failed" : "tag"}>exit {block.exitCode}</span>
        ) : null}
      </div>
    );
  } else if (block.kind === "fileEdit") {
    const inner = (
      <>
        <Icon name="pen" />
        <span className="lbl mono">{block.path}</span>
        <span className="tag">{block.editKind}</span>
      </>
    );
    body =
      turnIndex >= 0 ? (
        <button
          type="button"
          className="act-row"
          title="Show in Changes"
          aria-label={`Show ${block.path} in Changes`}
          onClick={() => openChangesAt(threadId, turnIndex, block.path)}
        >
          {inner}
        </button>
      ) : (
        <div className="act-row">{inner}</div>
      );
  }
  return (
    <div className={`block act act-${block.kind}${block.kind === "tool" ? ` status-${block.status}` : ""}`}>
      {body}
    </div>
  );
}

function ApprovalCard({
  block,
  remembersApprovals,
  onAnswer,
}: {
  block: Extract<Block, { kind: "approval" }>;
  remembersApprovals: boolean;
  onAnswer: (approvalId: string, decision: ApprovalDecision) => void;
}) {
  const { request, answer } = block;
  // A hand-off is asked each time: Hearth keeps no rule for it.
  const mayRemember = remembersApprovals && request.tool !== "hearth.handoff";
  const choices: [string, ApprovalDecision, string][] = [
    ["Allow once", "allowOnce", "btn strong"],
    ["Allow for this thread", "allowForThread", "btn"],
    ["Deny", "deny", "btn danger"],
  ];
  const answered = choices.find(([, d]) => d === answer);
  const ANSWERED = { allowOnce: "Allowed once", allowForThread: "Allowed for this thread", deny: "Denied" } as const;
  return (
    <div
      className={answer === undefined && !block.expired ? "block approval" : "block approval done"}
      role="group"
      aria-label={`Approval: ${request.title}`}
    >
      {answer === undefined && block.expired ? (
        <>
          <div className="eyebrow">No answer recorded · {request.tool}</div>
          <p className="q small">{request.title}</p>
        </>
      ) : answer === undefined || answered === undefined ? (
        <>
          <div className="eyebrow">Waiting for your approval · {request.tool}</div>
          <p className="q">{request.title}</p>
          <pre>{request.detail}</pre>
          <div className="approval-actions">
            {choices.filter(([, decision]) => mayRemember || decision !== "allowForThread").map(([label, decision, cls]) => (
              <button key={decision} type="button" className={cls} onClick={() => onAnswer(request.id, decision)}>
                {label}
              </button>
            ))}
          </div>
        </>
      ) : (
        <>
          <div className="eyebrow">
            <Icon name="check" /> Answered · {request.tool} · {ANSWERED[answer]}
          </div>
          <p className="q small">{request.title}</p>
        </>
      )}
    </div>
  );
}

export function BlockView({
  block,
  threadId,
  turnIndex,
  remembersApprovals,
  streaming = false,
  onAnswer,
}: {
  block: Block;
  /** True for the last block of a running turn: its text is still growing. */
  streaming?: boolean;
  threadId: string;
  turnIndex: number;
  remembersApprovals: boolean;
  onAnswer: (approvalId: string, decision: ApprovalDecision) => void;
}) {
  switch (block.kind) {
    case "user":
      return (
        <div className="block user">
          {block.text}
          {block.replyModel ? <div className="reply-model">Reply model: {block.replyModel}</div> : null}
        </div>
      );
    case "text":
      return <div className="block text md"><Markdown text={block.text} streaming={streaming} /></div>;
    case "reasoning":
    case "tool":
    case "fileEdit":
    case "command":
      return <ActivityRow block={block} threadId={threadId} turnIndex={turnIndex} />;
    case "approval":
      return <ApprovalCard block={block} remembersApprovals={remembersApprovals} onAnswer={onAnswer} />;
    case "error":
      return (
        <div className="block error" role="alert">
          {block.message}
        </div>
      );
  }
}
