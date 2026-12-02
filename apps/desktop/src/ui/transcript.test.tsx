import type { AgentEvent } from "@hearth/protocol";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { App } from "../App";
import type { ApprovalAnswer, Ipc, ThreadSnapshot } from "../ipc/contract";
import { createMockIpc } from "../ipc/mock";
import { createAppStore } from "../state/store";

const THREAD = { id: "th", projectId: "p", title: "Thread one", agent: "claude-code", model: "opus", branch: null, archived: false };

beforeEach(() => {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    width: 800, height: 40, top: 0, left: 0, right: 800, bottom: 40, x: 0, y: 0, toJSON: () => ({}),
  });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, value: 800 });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 800 });
  HTMLElement.prototype.scrollTo = function (this: HTMLElement) {};
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const turn = (turnId: string, text: string, events: AgentEvent[]) => ({
  turnId, agent: "claude-code" as const, model: "opus", input: { kind: "text" as const, text }, events, approvals: [] as ApprovalAnswer[],
});

async function open(turns: ThreadSnapshot["turns"]) {
  const snapshot: ThreadSnapshot = { thread: THREAD, turns, lastSeq: 0 };
  const ipc: Ipc = {
    ...createMockIpc(),
    listProjects: async () => [{ id: "p", name: "proj", path: "/work/proj" }],
    listThreads: async () => [THREAD],
    loadThread: async () => snapshot,
  };
  const store = createAppStore(ipc, { raf: (cb) => void cb() });
  render(<App store={store} />);
  await act(async () => {
    fireEvent.click(await screen.findByRole("button", { name: /^Thread one/ }));
  });
  await screen.findByLabelText("Message");
  return store;
}

const END: AgentEvent = { kind: "turn.end", stopReason: "endTurn" };
const edit = (path: string): AgentEvent => ({ kind: "file.edit", toolCallId: "c", path, editKind: "modify" });
const approval: AgentEvent = { kind: "approval.request", request: { id: "a", tool: "Bash", title: "Run tests", detail: "cargo test", options: [] } };

// Fails if a pending approval leaves Send in place of Stop, so the user cannot stop the turn.
test("Stop is shown instead of Send while an approval is pending", async () => {
  await open([turn("t1", "go", [approval])]);
  expect(screen.getByRole("button", { name: "Stop" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
});

// Fails if an edited file does not ask Changes for that turn's index and path.
test("clicking an edited file requests that turn's file in Changes", async () => {
  const store = await open([
    turn("t1", "one", [edit("a.ts"), END]),
    turn("t2", "two", [edit("b.ts"), END]),
  ]);
  fireEvent.click(screen.getByRole("button", { name: "Show b.ts in Changes" }));
  expect(store.getState().changesRequest).toMatchObject({ threadId: "th", turnIndex: 1, path: "b.ts" });
});

// Fails if consecutive activity blocks are not one run, or a text block between them does not split it.
test("activity blocks group into runs that a text block splits", async () => {
  await open([
    turn("t1", "go", [
      edit("a.ts"),
      { kind: "command.run", toolCallId: "c", command: "ls", exitCode: 0 },
      { kind: "text.delta", text: "middle" },
      edit("b.ts"),
      END,
    ]),
  ]);
  const groups = [...document.querySelectorAll(".transcript .row")].map((r) => r.getAttribute("data-group"));
  expect(groups).toEqual([null, "first", "last", null, "only"]);
});

// Fails if a failed command is shown the same as a passing one.
test("a command with a non-zero exit shows a failed tag", async () => {
  await open([turn("t1", "go", [{ kind: "command.run", toolCallId: "c", command: "make", exitCode: 2 }, END])]);
  expect(screen.getByText("exit 2").className).toContain("failed");
});

// Fails if a decided approval shows buttons again after a reload, or an approval whose turn
// ended with no answer stays clickable.
test.each([
  ["decided in the snapshot", [approval, END], [{ approvalId: "a", decision: "allowOnce" as const }], /Answered · Bash · Allowed once/, 0],
  ["unanswered in an ended turn", [approval, END], [], /No answer recorded/, 0],
])("approval after reload: %s", async (_name, events, approvals, text, buttons) => {
  await open([{ ...turn("t1", "go", events), approvals }]);
  expect(await screen.findByText(text)).toBeTruthy();
  expect(screen.queryAllByRole("button", { name: "Allow once" })).toHaveLength(buttons);
});
