import type { ThreadSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { AgentGlyph, Icon, Menu, MenuItem, MenuRadio } from "../kit";

/** Agent and model of a thread, as a menu: model choices, then the hand-off entry. */
export function ModelMenu({ thread, locked, running, handoffTarget, handoffDisabled, onHandoff, onSwitchProfile }: {
  thread: ThreadSummary;
  /** Running, archived or archive pending: no model can be chosen. */
  locked: boolean;
  running: boolean;
  /** Label of the agent a hand-off would go to; undefined when no other agent is ready. */
  handoffTarget: string | undefined;
  handoffDisabled: boolean;
  onHandoff: () => void;
  /** Set only for an agent that supports profiles. */
  onSwitchProfile?: () => void;
}) {
  const picker = useApp((s) => s.modelPickers[thread.id]);
  const loadModels = useApp((s) => s.loadModels);
  const setModel = useApp((s) => s.setModel);
  const agentLabel = useApp((s) => s.agents.find((a) => a.id === thread.agent)?.label ?? thread.agent);

  const ready = picker?.kind === "ready" || picker?.kind === "switching";
  const choices = ready ? picker.models.choices : [];
  const actual = thread.model || (ready ? picker.models.current : "") || "";
  const selected = ready
    ? picker.models.selected
      ?? choices.find((choice) => choice.id === actual)?.id
      ?? choices.find((choice) => choice.resolvedId === actual)?.id
      ?? actual
    : "";
  const unavailable = ready && selected !== "" && !choices.some((choice) => choice.id === selected);
  const frozen = locked || picker?.kind === "switching";

  // The menu opens itself; the catalog is only fetched when the trigger is used.
  const open = (event: React.MouseEvent) => {
    if (!(event.target instanceof Element) || !event.target.closest('[aria-haspopup="menu"]')) return;
    if (picker === undefined || picker.kind === "failed") void loadModels(thread.id);
  };

  return (
    <span className="model-menu" onClickCapture={open}>
      <Menu
        trigger={
          <>
            <AgentGlyph agent={thread.agent} label={agentLabel} />
            <span className="sr">Model: </span>
            <span className="agent-model">{thread.model ? `${agentLabel} · ${thread.model}` : agentLabel}</span>
            <Icon name="down" />
          </>
        }
      >
        <h4>Model</h4>
        {picker?.kind === "loading" || (picker === undefined && !running) ? <p className="pop-note">Loading models…</p> : null}
        {picker?.kind === "failed" ? <p className="pop-note" role="alert">{picker.message}</p> : null}
        {ready && choices.length === 0 && selected === "" ? <p className="pop-note">No models available</p> : null}
        {unavailable ? <MenuRadio checked disabled onSelect={() => {}}>Unavailable: {selected}</MenuRadio> : null}
        {choices.map((choice) => (
          <MenuRadio key={choice.id} checked={choice.id === selected} disabled={frozen} onSelect={() => void setModel(thread.id, choice.id)}>
            {choice.label}
          </MenuRadio>
        ))}
        {running ? <p className="pop-note">Models can change between turns.</p> : null}
        {onSwitchProfile ? (
          <>
            <hr />
            <MenuItem disabled={locked} onSelect={onSwitchProfile}>
              <Icon name="swap" /> Switch profile…
            </MenuItem>
          </>
        ) : null}
        {handoffTarget ? (
          <>
            <hr />
            <MenuItem disabled={handoffDisabled} onSelect={onHandoff}>
              <Icon name="swap" /> Hand off to {handoffTarget}…
            </MenuItem>
          </>
        ) : null}
      </Menu>
    </span>
  );
}
