import { useEffect, useState, type KeyboardEvent } from "react";
import { Changes, type ChangesFocus } from "../Changes";
import { Icon, RadioGroup } from "../kit";
import { ShipPanel } from "../ShipPanel";

export type PanelTab = "changes" | "ship";

/** The right-hand review panel: what changed, then commit, push and pull request. */
export function ReviewPanel({ threadId, tab, worktree, shipDisabled, request, onRequestHandled, onTab, onClose }: {
  threadId: string;
  tab: PanelTab;
  worktree: boolean;
  shipDisabled: boolean;
  request: ChangesFocus | null;
  onRequestHandled: (seq: number) => void;
  onTab: (tab: PanelTab) => void;
  onClose: () => void;
}) {
  // Ship keeps what was typed and done while Changes is in front; it mounts on first use.
  const [shipSeen, setShipSeen] = useState(tab === "ship");
  if (tab === "ship" && !shipSeen) setShipSeen(true);
  // Focus goes back to the control that opened the panel when it closes.
  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    return () => {
      if (opener && document.contains(opener)) opener.focus();
    };
  }, []);
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape" && !e.defaultPrevented) {
      e.stopPropagation();
      onClose();
    }
  };
  return (
    <aside className="panel" aria-label="Review" onKeyDown={onKeyDown}>
      <div className="panel-head">
        <RadioGroup role="tablist" label="Review" className="tabs">
          {(["changes", "ship"] as const).map((name) => (
            <button key={name} type="button" role="tab" className="tab" aria-selected={tab === name} onClick={() => onTab(name)}>
              {name === "changes" ? "Changes" : "Ship"}
            </button>
          ))}
        </RadioGroup>
        <button type="button" className="btn ghost icon" aria-label="Close panel" onClick={onClose}>
          <Icon name="x" />
        </button>
      </div>
      {tab === "changes" ? (
        <Changes threadId={threadId} worktree={worktree} request={request} onRequestHandled={onRequestHandled} />
      ) : null}
      {shipSeen ? (
        <div className="panel-pane" hidden={tab !== "ship"}>
          <ShipPanel key={threadId} threadId={threadId} disabled={shipDisabled} />
        </div>
      ) : null}
    </aside>
  );
}
