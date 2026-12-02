import { useEffect, useState } from "react";
import type { DataSummary } from "../../ipc/contract";
import { useApp } from "../../state/context";
import { Dialog } from "../kit/Dialog";
import { ProfilesSection } from "./ProfilesSection";

function size(bytes: number): string {
  return bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function SettingsDialog({ onClose }: { onClose: () => void }) {
  const [confirming, setConfirming] = useState(false);
  return confirming ? (
    <ConfirmDelete onBack={() => setConfirming(false)} onClose={onClose} />
  ) : (
    <Main onClose={onClose} onDelete={() => setConfirming(true)} />
  );
}

function Main({ onClose, onDelete }: { onClose: () => void; onDelete: () => void }) {
  const diagnosticsPreview = useApp((s) => s.diagnosticsPreview);
  const diagnosticsSave = useApp((s) => s.diagnosticsSave);
  const profileAgents = useApp((s) => s.agents).filter((a) => a.supportsProfiles);
  const [report, setReport] = useState<string | null>(null);
  const [saved, setSaved] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog title="Settings" wide onClose={onClose}>
      {profileAgents.map((agent) => <ProfilesSection key={agent.id} agent={agent} />)}
      <section className="dlg-section" aria-label="Diagnostics">
        <h3>Diagnostics</h3>
        <p className="dlg-lead">
          The report holds versions, agent status, counts, setting names and when turns failed; no prompts, replies, file names, paths or error text. You see it before you save it, it is written to a file on this Mac, and Hearth never uploads it.
        </p>
        <div className="dlg-row">
          <button type="button" className="btn" disabled={busy} onClick={() => void run(async () => { setSaved(""); setReport(await diagnosticsPreview()); })}>Preview</button>
          <button type="button" className="btn strong" disabled={busy || report === null || saved !== ""} onClick={() => void run(async () => { setSaved(await diagnosticsSave()); })}>Save</button>
        </div>
        {report !== null ? <pre className="dlg-report" aria-label="Diagnostics report" tabIndex={0}>{report}</pre> : null}
        {saved ? <p className="dlg-lead">Saved to {saved}</p> : null}
      </section>
      <section className="dlg-section" aria-label="Your data">
        <h3>Your data</h3>
        <p className="dlg-lead">Everything Hearth keeps lives in one folder on this Mac.</p>
        <div className="dlg-row">
          <button type="button" className="btn danger" onClick={onDelete}>Delete all Hearth data…</button>
        </div>
      </section>
      {error ? <p role="alert" className="dlg-err">{error}</p> : null}
    </Dialog>
  );
}

function ConfirmDelete({ onBack, onClose }: { onBack: () => void; onClose: () => void }) {
  const dataSummary = useApp((s) => s.dataSummary);
  const deleteAllData = useApp((s) => s.deleteAllData);
  const [summary, setSummary] = useState<DataSummary | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let current = true;
    void dataSummary().then((value) => { if (current) setSummary(value); }, (e: unknown) => { if (current) setError(String(e)); });
    return () => { current = false; };
  }, [dataSummary]);
  const confirm = async () => {
    setBusy(true);
    setError("");
    try {
      await deleteAllData();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  };
  return (
    <Dialog
      title="Delete all Hearth data"
      wide
      onClose={onClose}
      footer={(
        <>
          <button type="button" className="btn" disabled={busy} onClick={onBack}>Back</button>
          <button type="button" className="btn danger" disabled={busy || summary === null} onClick={() => void confirm()}>Delete and quit</button>
        </>
      )}
    >
      {summary === null ? (
        error ? null : <p className="dlg-lead">Loading…</p>
      ) : (
        <>
          <section className="dlg-section" aria-label="Will be deleted">
            <h3>Will be deleted</h3>
            <p className="dlg-lead">Hearth's data folder, {size(summary.sizeBytes)}: your threads, transcripts, usage and settings.</p>
            <ul className="dlg-list"><li>{summary.dataDir}</li></ul>
          </section>
          <section className="dlg-section" aria-label="Will stay">
            <h3>Will stay</h3>
            <p className="dlg-lead">Hearth does not remove these; delete them yourself if you no longer need them.</p>
            <ul className="dlg-list">
              {summary.projects.map((p) => <li key={`p:${p}`}>{p}</li>)}
              {summary.worktrees.map((w) => <li key={`w:${w}`}>{w}</li>)}
              {summary.projects.length + summary.worktrees.length === 0 ? <li>No project folders or worktrees.</li> : null}
            </ul>
          </section>
          <p className="dlg-lead">Hearth quits when this finishes and starts empty next time.</p>
        </>
      )}
      {error ? <p role="alert" className="dlg-err">{error}</p> : null}
    </Dialog>
  );
}
