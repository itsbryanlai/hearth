import { useLayoutEffect, useRef, useState } from "react";
import { useApp } from "../state/context";
import { modelPickerBusy } from "../state/store";
import { AgentGlyph, Icon } from "./kit";

const MAX_HEIGHT = 220;

export function Composer() {
  const threadId = useApp((s) => s.activeThreadId);
  const running = useApp((s) => (s.activeThreadId ? (s.transcripts[s.activeThreadId]?.running ?? false) : false));
  const changingModel = useApp((s) => threadId !== null && modelPickerBusy(s.modelPickers[threadId]));
  const archivePending = useApp((s) => threadId !== null && !!s.archivePending[threadId]);
  const thread = useApp((s) => Object.values(s.threads).flat().find((t) => t.id === s.activeThreadId));
  const agentLabel = useApp((s) => s.agents.find((a) => a.id === thread?.agent)?.label ?? thread?.agent ?? "");
  const archived = thread?.archived ?? false;
  const send = useApp((s) => s.send);
  const cancel = useApp((s) => s.cancel);
  const [text, setText] = useState("");
  const boxRef = useRef<HTMLTextAreaElement>(null);
  const disabled = threadId === null || archived || archivePending;

  // Grow with the text up to a cap, then scroll.
  useLayoutEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_HEIGHT)}px`;
  }, [text]);

  const submit = () => {
    if (disabled || text.trim() === "" || running || changingModel) return;
    void send(text);
    setText("");
  };

  const placeholder = archivePending
    ? "Updating thread…"
    : archived
      ? "Restore this thread to send a message"
      : disabled
        ? "Select or create a thread"
        : `Message ${agentLabel}…`;

  return (
    <div className="composer">
      <div className="c-card">
        <textarea
          ref={boxRef}
          aria-label="Message"
          placeholder={placeholder}
          value={text}
          disabled={disabled}
          rows={2}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            const mod = e.metaKey || e.ctrlKey;
            if (mod && e.key === "Enter") {
              e.preventDefault();
              submit();
            } else if (mod && e.key === ".") {
              e.preventDefault();
              void cancel();
            }
          }}
        />
        <div className="c-bar">
          <div className="status">
            {thread ? (
              <>
                <span className="st-model">
                  <AgentGlyph agent={thread.agent} label={agentLabel} />
                  <span className="txt">{thread.model}</span>
                </span>
                <span className="st-branch" title={thread.branch ?? undefined}>
                  <Icon name="branch" />
                  <span className="txt">{thread.branch ? thread.branch.replace(/^hearth\//, "") : "repo"}</span>
                </span>
              </>
            ) : null}
          </div>
          {thread && !archived ? (
            <span className="hint">
              {running ? <><span className="kbd">⌘.</span> stop</> : <><span className="kbd">⌘↵</span> send</>}
            </span>
          ) : null}
          {running ? (
            <button type="button" className="btn" onClick={() => void cancel()}>
              <Icon name="stop" /> Stop
            </button>
          ) : (
            <button type="button" className="btn accent" disabled={disabled || changingModel || text.trim() === ""} onClick={submit}>
              <Icon name="up" /> Send
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
