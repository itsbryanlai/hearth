import { expect, test } from "vitest";
import { threadStatus } from "./threadStatus";
import { emptyTranscript, type Transcript } from "./transcript";

const request = { id: "a1" } as never;
const approval = (answer?: "allow") => ({ id: 1, kind: "approval", request, ...(answer ? { answer } : {}) }) as never;
const expired = { id: 2, kind: "approval", request, expired: true } as never;
const t = (running: boolean, blocks: unknown[]): Transcript => ({ ...emptyTranscript, running, blocks: blocks as never });

test("fails if an unanswered approval in a running transcript is not reported as approval, or an unloaded thread reports a status", () => {
  const cases: [string, Transcript | undefined, string | null][] = [
    ["unloaded", undefined, null],
    ["idle", t(false, []), "idle"],
    ["running", t(true, []), "running"],
    ["unanswered approval", t(true, [approval()]), "approval"],
    ["answered approval", t(true, [approval("allow")]), "running"],
    ["unanswered approval of an earlier ended turn", t(true, [expired]), "running"],
    ["stale approval, not running", t(false, [approval()]), "idle"],
  ];
  for (const [, transcript, want] of cases) expect(threadStatus(transcript)).toBe(want);
});
