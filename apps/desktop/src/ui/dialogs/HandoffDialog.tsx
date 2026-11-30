import { useEffect, useState } from "react";
import type { InstalledAgent, ThreadSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog, Segmented } from "../kit";

/** Switches the thread to another agent in the same working directory with an editable first message. */
export function HandoffDialog({ thread, targets, onClose }: { thread: ThreadSummary; targets: InstalledAgent[]; onClose: () => void }) {
  const draftHandoff = useApp((s) => s.draftHandoff);
  const startHandoff = useApp((s) => s.startHandoff);
  const [target, setTarget] = useState(targets[0]?.id ?? "");
  const [drafts, setDrafts] = useState<Record<string, { text: string; error: string | null }>>({});
  const [starting, setStarting] = useState(false);
  const draft = drafts[target];
  const ready = draft !== undefined && draft.error === null;
  const text = draft?.text ?? "";
  const targetLabel = targets.find((agent) => agent.id === target)?.label ?? target;

  useEffect(() => {
    if (!target) return;
    let current = true;
    draftHandoff(thread.id, target).then(
      (result) => current && setDrafts((d) => ({ ...d, [target]: { text: result.text, error: null } })),
      (e) => current && setDrafts((d) => ({ ...d, [target]: { text: "", error: e instanceof Error ? e.message : String(e) } })),
    );
    return () => {
      current = false;
    };
  }, [draftHandoff, thread.id, target]);

  const start = async () => {
    setStarting(true);
    const started = await startHandoff(target, text);
    setStarting(false);
    if (started) onClose();
  };

  return (
    <Dialog
      title="Hand off this thread"
      wide
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button type="button" className="btn accent" disabled={!ready || starting || text.trim() === ""} onClick={() => void start()}>
            Start with {targetLabel}
          </button>
        </>
      }
    >
      <p className="lead">
        This thread switches to {targetLabel} in the same working directory and sends the message below as its next turn.
        The message is built locally from this transcript. Edit it before it is sent.
      </p>
      <div className="field">
        Hand off to
        <Segmented label="Target agent" value={target} options={targets.map((agent) => ({ value: agent.id, label: agent.label }))} onChange={setTarget} />
      </div>
      <label className="field">
        Hand-off message
        <textarea
          rows={9}
          value={text}
          disabled={!ready || starting}
          onChange={(event) => setDrafts((d) => ({ ...d, [target]: { text: event.target.value, error: null } }))}
        />
      </label>
      {draft?.error ? <p role="alert" className="field-error">{draft.error}</p> : null}
    </Dialog>
  );
}
