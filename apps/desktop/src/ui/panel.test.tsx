import type { AgentEvent } from "@hearth/protocol";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { App } from "../App";
import type { Ipc, ThreadEventPayload, ThreadSummary } from "../ipc/contract";
import { createMockIpc } from "../ipc/mock";
import { createAppStore } from "../state/store";

const THREAD: ThreadSummary = { id: "th", projectId: "p", title: "Thread one", agent: "claude-code", model: "opus", branch: "feature", archived: false };

beforeEach(() => {
  // jsdom has no layout: give every element a size so the virtualizer has a viewport.
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    width: 800, height: 40, top: 0, left: 0, right: 800, bottom: 40, x: 0, y: 0, toJSON: () => ({}),
  });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, value: 800 });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 800 });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function setup(over: Partial<Ipc> = {}) {
  let emit: (p: ThreadEventPayload) => void = () => {};
  const queue: (() => void)[] = [];
  const ipc: Ipc = {
    ...createMockIpc(),
    listProjects: async () => [{ id: "p", name: "proj", path: "/w" }],
    listThreads: async () => [THREAD],
    loadThread: async () => ({ thread: THREAD, turns: [], lastSeq: 0 }),
    sendMessage: async () => THREAD,
    onThreadEvent: (h) => {
      emit = h;
      return () => {};
    },
    ...over,
  };
  const store = createAppStore(ipc, { raf: (cb) => void queue.push(cb) });
  render(<App store={store} />);
  return {
    store,
    event: (event: AgentEvent) => act(() => emit({ threadId: "th", turnId: "t1", seq: 1, event })),
    frame: () => act(() => queue.splice(0).forEach((cb) => cb())),
  };
}

async function open() {
  fireEvent.click(await screen.findByRole("button", { name: /^Thread one/ }));
  await vi.waitFor(() => expect((screen.getByLabelText("Message") as HTMLTextAreaElement).disabled).toBe(false));
}

function send(text: string) {
  const box = screen.getByLabelText("Message");
  fireEvent.change(box, { target: { value: text } });
  fireEvent.keyDown(box, { key: "Enter", metaKey: true });
}

// Fails if the header counts are not refreshed after the turn ends.
test("the header counts are recounted when the running turn ends", async () => {
  const worktreeDiffStat = vi.fn<Ipc["worktreeDiffStat"]>()
    .mockResolvedValueOnce({ files: 1, added: 3, deleted: 1 })
    .mockResolvedValue({ files: 2, added: 9, deleted: 4 });
  const { event, frame } = setup({ worktreeDiffStat });
  await open();
  await screen.findByRole("button", { name: /\+3.*−1/ });
  send("go");
  await event({ kind: "text.delta", text: "working" });
  frame();
  expect(worktreeDiffStat).toHaveBeenCalledTimes(1);
  await event({ kind: "turn.end", stopReason: "endTurn" });
  frame();
  expect(await screen.findByRole("button", { name: /\+9.*−4/ })).toBeTruthy();
});

// Fails if a changesRequest does not open the requested turn and file.
test("a changes request opens the panel on the requested turn and file", async () => {
  const diffFor = (id: string) => ({ binary: false, hunks: [{ header: "@@", rows: [{ kind: "add" as const, text: id, oldLine: null, newLine: 1 }], splitRows: [] }] });
  const { store } = setup({
    reviewTurns: async () => [{ turnId: "t1", label: "First", available: true }, { turnId: "t2", label: "Second", available: true }],
    turnDiffFiles: async () => [{ id: "a", path: "a.txt", oldPath: null, status: "M" }, { id: "b", path: "b.txt", oldPath: null, status: "M" }],
    turnDiffFile: async (_thread, turn, file) => diffFor(`${turn}:${file}`),
  });
  await open();
  act(() => store.getState().openChangesAt("th", 0, "b.txt"));
  expect(await screen.findByText("t1:b", { exact: false })).toBeTruthy();
  expect(screen.getByRole("tab", { name: "Changes" }).getAttribute("aria-selected")).toBe("true");
  expect(screen.getByRole("button", { name: "First" }).getAttribute("aria-pressed")).toBe("true");
  expect(screen.getByRole("button", { name: /b\.txt/ }).getAttribute("aria-current")).toBe("true");
});

// Fails if model choices are selectable while the turn runs.
test("model choices are disabled while the turn runs", async () => {
  const setThreadModel = vi.fn<Ipc["setThreadModel"]>(async () => THREAD);
  const { event, frame } = setup({
    setThreadModel,
    listThreadModels: async () => ({
      selected: null,
      current: "opus",
      choices: [{ id: "opus", label: "Opus", resolvedId: "opus" }, { id: "sonnet", label: "Sonnet", resolvedId: "sonnet" }],
    }),
  });
  await open();
  const trigger = () => screen.getByRole("button", { name: /Model/ });
  fireEvent.click(trigger());
  await screen.findByRole("menuitemradio", { name: "Sonnet" });
  fireEvent.click(trigger());
  send("go");
  await event({ kind: "text.delta", text: "working" });
  frame();
  fireEvent.click(trigger());
  const sonnet = screen.getByRole("menuitemradio", { name: "Sonnet" });
  expect(sonnet.hasAttribute("disabled")).toBe(true);
  expect(screen.getByText("Models can change between turns.")).toBeTruthy();
  fireEvent.click(sonnet);
  expect(setThreadModel).not.toHaveBeenCalled();
});

// Fails if Esc inside the review panel does nothing, or focus drops to the page when it closes.
test("Esc closes the review panel and returns focus to the button that opened it", async () => {
  setup();
  await open();
  const opener = screen.getByRole("button", { name: /Changes/ });
  opener.focus();
  fireEvent.click(opener);
  const tab = await screen.findByRole("tab", { name: "Changes" });
  tab.focus();
  fireEvent.keyDown(tab, { key: "Escape" });
  expect(screen.queryByRole("tab", { name: "Changes" })).toBeNull();
  expect(document.activeElement).toBe(opener);
});
