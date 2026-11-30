import { useEffect, useState } from "react";
import type { UsageRow } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";

/** 1234 -> "1.2k", 2_500_000 -> "2.5M"; small numbers stay as they are. */
export function compact(n: number): string {
  const fmt = (v: number, unit: string) => `${(Math.round(v * 10) / 10).toString()}${unit}`;
  if (n >= 1_000_000) return fmt(n / 1_000_000, "M");
  if (n >= 1_000) return fmt(n / 1_000, "k");
  return String(n);
}

export function UsageDialog({ onClose }: { onClose: () => void }) {
  const usageSummary = useApp((s) => s.usageSummary);
  const agents = useApp((s) => s.agents);
  const [rows, setRows] = useState<UsageRow[] | null>(null);
  const [error, setError] = useState("");
  useEffect(() => {
    let current = true;
    void usageSummary().then((value) => { if (current) setRows(value); }, (e: unknown) => { if (current) setError(String(e)); });
    return () => { current = false; };
  }, [usageSummary]);
  const largest = Math.max(1, ...(rows ?? []).map((r) => r.inputTokens + r.outputTokens));
  return (
    <Dialog title="Usage" wide onClose={onClose}>
      <p className="dlg-lead">Computed from this Mac's Hearth data. Never sent anywhere.</p>
      {error ? <p role="alert" className="dlg-err">{error}</p> : rows === null ? <p className="dlg-lead">Loading…</p> : rows.length === 0 ? <p className="dlg-lead">No usage yet.</p> : (
        <table className="dlg-use">
          <thead><tr><th>Agent · model</th><th>Turns</th><th>Input</th><th>Output</th><th>Cache read</th><th>Cache write</th></tr></thead>
          <tbody>
            {rows.map((r) => (
              <tr key={`${r.agent}/${r.model}`}>
                <td>
                  {agents.find((a) => a.id === r.agent)?.label ?? r.agent} · {r.model}
                  <span className="dlg-bar"><i style={{ width: `${((r.inputTokens + r.outputTokens) / largest) * 100}%` }} /></span>
                </td>
                <td>{r.turns}</td><td>{compact(r.inputTokens)}</td><td>{compact(r.outputTokens)}</td><td>{compact(r.cacheReadTokens)}</td><td>{compact(r.cacheWriteTokens)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </Dialog>
  );
}
