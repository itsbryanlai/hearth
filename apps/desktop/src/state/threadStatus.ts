import type { Transcript } from "./transcript";

export type ThreadStatus = "idle" | "running" | "approval";

/** null while the transcript is not loaded; "approval" when a running turn waits on an unanswered approval. */
export function threadStatus(transcript: Transcript | undefined): ThreadStatus | null {
  if (!transcript) return null;
  if (!transcript.running) return "idle";
  return transcript.blocks.some((b) => b.kind === "approval" && b.answer === undefined && !b.expired) ? "approval" : "running";
}
