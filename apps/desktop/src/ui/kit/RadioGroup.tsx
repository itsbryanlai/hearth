import { useLayoutEffect, useRef, type KeyboardEvent, type ReactNode } from "react";

const OPTION = '[role="radio"]:not(:disabled),[role="tab"]:not(:disabled)';

/**
 * A radiogroup or tablist with a roving tabindex: one Tab stop (the checked option, else the first
 * enabled one); arrows move and select, Home/End jump. Options are buttons with role radio or tab.
 */
export function RadioGroup({ role = "radiogroup", label, className, children }: {
  role?: "radiogroup" | "tablist";
  label: string;
  className?: string;
  children: ReactNode;
}) {
  const root = useRef<HTMLDivElement>(null);
  const options = () => [...(root.current?.querySelectorAll<HTMLElement>(OPTION) ?? [])];

  useLayoutEffect(() => {
    const all = options();
    const checked = all.find((o) => o.getAttribute("aria-checked") === "true" || o.getAttribute("aria-selected") === "true") ?? all[0];
    for (const o of all) o.tabIndex = o === checked ? 0 : -1;
  });

  const onKeyDown = (e: KeyboardEvent) => {
    const all = options();
    const i = all.indexOf(document.activeElement as HTMLElement);
    if (i < 0) return;
    let next: number;
    if (e.key === "ArrowDown" || e.key === "ArrowRight") next = (i + 1) % all.length;
    else if (e.key === "ArrowUp" || e.key === "ArrowLeft") next = (i - 1 + all.length) % all.length;
    else if (e.key === "Home") next = 0;
    else if (e.key === "End") next = all.length - 1;
    else return;
    e.preventDefault();
    const target = all[next];
    if (!target) return;
    target.focus();
    target.click();
  };

  return (
    <div className={className} role={role} aria-label={label} ref={root} onKeyDown={onKeyDown}>
      {children}
    </div>
  );
}
