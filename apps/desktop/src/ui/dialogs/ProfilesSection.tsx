import { useEffect, useState } from "react";
import type { AgentProfile, InstalledAgent } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { RadioGroup } from "../kit";

type Row = AgentProfile & { key: string };

let nextKey = 0;
const withKey = (p: AgentProfile): Row => ({ ...p, key: p.id || `new-${nextKey++}` });

/** Settings block for one agent that supports profiles: separate login folders, one default. */
export function ProfilesSection({ agent }: { agent: InstalledAgent }) {
  const agentProfiles = useApp((s) => s.agentProfiles);
  const saveAgentProfiles = useApp((s) => s.saveAgentProfiles);
  const [rows, setRows] = useState<Row[]>([]);
  const [defaultKey, setDefaultKey] = useState<string>("");
  const [loaded, setLoaded] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [confirmKey, setConfirmKey] = useState<string | null>(null);
  const [label, setLabel] = useState("");
  const [folder, setFolder] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    agentProfiles(agent.id).then(
      (saved) => {
        if (!current) return;
        setRows(saved.profiles.map(withKey));
        setDefaultKey(saved.defaultProfile ?? "");
        setLoaded(true);
      },
      (e: unknown) => { if (current) setError(e instanceof Error ? e.message : String(e)); },
    );
    return () => { current = false; };
  }, [agentProfiles, agent.id]);

  const edit = (key: string, patch: Partial<AgentProfile>) => {
    setRows((all) => all.map((r) => (r.key === key ? { ...r, ...patch } : r)));
    setDirty(true);
  };
  const add = () => {
    if (!label.trim() || !folder.trim()) return;
    setRows((all) => [...all, withKey({ id: "", label: label.trim(), configDir: folder.trim() })]);
    setLabel("");
    setFolder("");
    setDirty(true);
  };
  const remove = (key: string) => {
    setRows((all) => all.filter((r) => r.key !== key));
    if (defaultKey === key) setDefaultKey("");
    setConfirmKey(null);
    setDirty(true);
  };
  const save = async () => {
    setBusy(true);
    setError("");
    try {
      const chosen = rows.find((r) => r.key === defaultKey);
      const payload = rows.map(({ id, label: l, configDir }) => ({ id, label: l, configDir }));
      let saved = await saveAgentProfiles(agent.id, payload, chosen ? chosen.id || null : null);
      // A row added in this session has no id until the first save; make it the default in a second save.
      if (chosen && !chosen.id) {
        const created = saved.profiles[rows.indexOf(chosen)];
        if (created) saved = await saveAgentProfiles(agent.id, saved.profiles, created.id);
      }
      setRows(saved.profiles.map(withKey));
      setDefaultKey(saved.defaultProfile ?? "");
      setDirty(false);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const heading = `${agent.label} profiles`;
  return (
    <section className="dlg-section" aria-label={heading}>
      <h3>{heading}</h3>
      <p className="dlg-lead">Each profile is a separate login. Sign in to its folder once in a terminal, then pick it here.</p>
      {loaded ? (
        <>
          <RadioGroup label={`${heading}: default`} className="dlg-opts">
            <button type="button" role="radio" aria-checked={defaultKey === ""} className="dlg-opt" onClick={() => { setDefaultKey(""); setDirty(true); }}>
              <b>Default login</b>
              <span className="d">The agent's own sign-in, no folder set.</span>
            </button>
          </RadioGroup>
          <ul className="prof-list">
            {rows.map((r) => (
              <li key={r.key} className="prof-row">
                <input type="radio" name={`default-${agent.id}`} aria-label={`Make ${r.label || "this profile"} the default`} checked={defaultKey === r.key} onChange={() => { setDefaultKey(r.key); setDirty(true); }} />
                <input aria-label={`Name of ${r.label || "profile"}`} value={r.label} onChange={(e) => edit(r.key, { label: e.target.value })} />
                <input aria-label={`Folder of ${r.label || "profile"}`} className="mono" value={r.configDir} onChange={(e) => edit(r.key, { configDir: e.target.value })} />
                {confirmKey === r.key ? (
                  <>
                    <button type="button" className="btn sm danger" onClick={() => remove(r.key)}>Delete {r.label}</button>
                    <button type="button" className="btn sm" onClick={() => setConfirmKey(null)}>Keep</button>
                  </>
                ) : (
                  <button type="button" className="btn sm" aria-label={`Remove ${r.label}`} onClick={() => setConfirmKey(r.key)}>Remove…</button>
                )}
              </li>
            ))}
          </ul>
          <div className="prof-add">
            <input aria-label="New profile name" placeholder="Work" value={label} onChange={(e) => setLabel(e.target.value)} />
            <input aria-label="New profile folder" className="mono" placeholder="~/.claude-work" value={folder} onChange={(e) => setFolder(e.target.value)} />
            <button type="button" className="btn" disabled={!label.trim() || !folder.trim()} onClick={add}>Add profile</button>
          </div>
          <div className="dlg-row">
            <button type="button" className="btn strong" disabled={busy || !dirty} onClick={() => void save()}>Save profiles</button>
          </div>
        </>
      ) : null}
      {error ? <p role="alert" className="dlg-err">{error}</p> : null}
    </section>
  );
}
