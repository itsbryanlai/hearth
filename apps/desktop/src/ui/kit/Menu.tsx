import { createContext, useContext, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { Icon } from "./Icon";

const CloseMenu = createContext<() => void>(() => {});

export function Menu({ trigger, className, align = "start", children }: { trigger: ReactNode; className?: string; align?: "start" | "end"; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const items = () => [...(root.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]:not(:disabled)') ?? [])];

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
    items()[0]?.focus();
    const trigger = root.current?.querySelector<HTMLElement>("[aria-haspopup]");
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
      // The menu's items are gone; if focus fell to the page, give it back to the trigger.
      const active = document.activeElement;
      if (!active || active === document.body) trigger?.focus();
    };
  }, [open]);

  const onKeyDown = (e: ReactKeyboardEvent) => {
    if (!open) return;
    if (e.key === "Escape") {
      e.stopPropagation();
      setOpen(false);
      return;
    }
    const all = items();
    const i = all.indexOf(document.activeElement as HTMLElement);
    let next: number;
    if (e.key === "ArrowDown") next = (i + 1) % all.length;
    else if (e.key === "ArrowUp") next = (i - 1 + all.length) % all.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = all.length - 1;
    else return;
    e.preventDefault();
    all[next]?.focus();
  };

  return (
    <div className="menu" ref={root} onKeyDown={onKeyDown}>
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
