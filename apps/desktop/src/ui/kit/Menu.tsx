import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "./Icon";

const CloseMenu = createContext<() => void>(() => {});

export function Menu({ trigger, className, align = "start", children }: { trigger: ReactNode; className?: string; align?: "start" | "end"; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  return (
    <div className="menu" ref={root}>
      <button type="button" className={className ?? "btn"} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        {trigger}
      </button>
      {open ? (
        <CloseMenu.Provider value={() => setOpen(false)}>
          <div className="pop" role="menu" data-align={align}>{children}</div>
        </CloseMenu.Provider>
      ) : null}
    </div>
  );
}

export function MenuItem({ onSelect, disabled, children }: { onSelect: () => void; disabled?: boolean; children: ReactNode }) {
  const close = useContext(CloseMenu);
  return (
    <button type="button" role="menuitem" disabled={disabled} onClick={() => { onSelect(); close(); }}>
      {children}
    </button>
  );
}

export function MenuRadio({ checked, onSelect, disabled, children }: { checked: boolean; onSelect: () => void; disabled?: boolean; children: ReactNode }) {
  const close = useContext(CloseMenu);
  return (
    <button type="button" role="menuitemradio" aria-checked={checked} disabled={disabled} onClick={() => { onSelect(); close(); }}>
      {children}
      <span className="check"><Icon name="check" /></span>
    </button>
  );
}
