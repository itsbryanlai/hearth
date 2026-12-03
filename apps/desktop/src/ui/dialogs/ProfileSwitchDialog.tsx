import { useEffect, useState } from "react";
import type { AgentProfile, ThreadSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog, RadioGroup } from "../kit";

const DEFAULT = "";

/** Continues the thread under another login of the same agent, with an editable first message. */
export function ProfileSwitchDialog({ thread, onClose }: { thread: ThreadSummary; onClose: () => void }) {
  const agentProfiles = useApp((s) => s.agentProfiles);
  const draftProfileSwitch = useApp((s) => s.draftProfileSwitch);
  const startProfileSwitch = useApp((s) => s.startProfileSwitch);
  const [profiles, setProfiles] = useState<AgentProfile[] | null>(null);
  const [chosen, setTarget] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, { text: string; error: string | null }>>({});
  const [starting, setStarting] = useState(false);
  const [loadError, setLoadError] = useState("");

  useEffect(() => {
    let current = true;
    agentProfiles(thread.agent).then(
      (saved) => { if (current) setProfiles(saved.profiles); },
      (e: unknown) => { if (current) setLoadError(e instanceof Error ? e.message : String(e)); },
    );
    return () => { current = false; };
  }, [agentProfiles, thread.agent]);

  const currentId = thread.profile?.id ?? DEFAULT;
  const options = [{ id: DEFAULT, label: "Default login" }, ...(profiles ?? []).map((p) => ({ id: p.id, label: p.label }))].filter((o) => o.id !== currentId);
  // Opens with the first option chosen so its draft loads at once; a draft starts nothing.
  const target = chosen ?? options[0]?.id ?? null;

  useEffect(() => {
    if (target === null) return;
    let current = true;
    draftProfileSwitch(thread.id, target === DEFAULT ? null : target).then(
      (result) => current && setDrafts((d) => ({ ...d, [target]: { text: result.text, error: null } })),
      (e) => current && setDrafts((d) => ({ ...d, [target]: { text: "", error: e instanceof Error ? e.message : String(e) } })),
    );
    return () => { current = false; };
  }, [draftProfileSwitch, thread.id, target]);

  const draft = target === null ? undefined : drafts[target];
  const ready = draft !== undefined && draft.error === null;
  const text = draft?.text ?? "";
  const targetLabel = target === null ? "" : target === DEFAULT ? "Default login" : (profiles?.find((p) => p.id === target)?.label ?? target);

  const start = async () => {
    if (target === null) return;
    setStarting(true);
    const started = await startProfileSwitch(target === DEFAULT ? null : target, text);
    setStarting(false);
    if (started) onClose();
  };

  return (
    <Dialog
      title="Switch profile"
      wide
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn" onClick={onClose}>Cancel</button>
          <button type="button" className="btn accent" disabled={!ready || starting || text.trim() === ""} onClick={() => void start()}>
            Continue as {targetLabel || "…"}
          </button>
        </>
      }
    >
      <p className="lead">
        This thread continues in the same working directory under another login, as a new agent session. The message below is built locally from this transcript and sent as its next turn. Edit it before it is sent.
      </p>
      <div className="dlg-label">Continue under</div>
      <RadioGroup label="Profile" className="dlg-opts">
        {options.map((o) => (
          <button key={o.id || "default"} type="button" role="radio" aria-checked={target === o.id} className="dlg-opt" disabled={starting} onClick={() => setTarget(o.id)}>
            <b>{o.label}</b>
          </button>
        ))}
      </RadioGroup>
      <label className="field">
        Hand-off message
        <textarea
          rows={9}
          value={text}
          disabled={!ready || starting}
          onChange={(event) => target !== null && setDrafts((d) => ({ ...d, [target]: { text: event.target.value, error: null } }))}
        />
      </label>
      {draft?.error ? <p role="alert" className="field-error">{draft.error}</p> : null}
      {loadError ? <p role="alert" className="field-error">{loadError}</p> : null}
    </Dialog>
  );
}
