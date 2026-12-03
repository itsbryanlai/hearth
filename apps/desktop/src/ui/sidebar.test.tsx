import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { App } from "../App";
import type { Ipc } from "../ipc/contract";
import { createMockIpc } from "../ipc/mock";
import { createAppStore } from "../state/store";

beforeEach(() => {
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

function harness(overrides: Partial<Ipc> = {}) {
  const base = createMockIpc();
  const ipc: Ipc = { ...base, ...overrides };
  const queue: (() => void)[] = [];
  const store = createAppStore(ipc, { raf: (cb) => void queue.push(cb) });
  render(<App store={store} />);
  return { ipc, store, flush: () => act(() => queue.splice(0).forEach((cb) => cb())) };
}

const CLAUDE = { id: "claude-code", label: "Claude Code", status: { kind: "ready" as const }, remembersApprovals: false };

// Fails if a thread with an unanswered approval does not show needs approval in the sidebar.
test("a thread with an unanswered approval shows needs approval", async () => {
  const base = createMockIpc();
  const waiting = async (threadId: string) => {
    const snapshot = await base.loadThread(threadId);
    return {
      ...snapshot,
      turns: [{
        turnId: "t9",
        agent: "claude-code",
        model: "opus",
        input: { kind: "text" as const, text: "go" },
        events: [{ kind: "approval.request" as const, request: { id: "a", tool: "Read", title: "Read file", detail: "", options: [] } }],
        approvals: [],
      }],
    };
  };
  harness({ loadThread: waiting });
  fireEvent.click(await screen.findByRole("button", { name: /Fix flaky auth test/ }));
  await vi.waitFor(() => {
    const row = screen.getByRole("button", { name: /Fix flaky auth test/ });
    expect(within(row).getByText("needs approval")).toBeTruthy();
  });
});

// Fails if Create thread is enabled for a worktree with an empty base.
test("Create thread is disabled for a worktree with an empty base", async () => {
  harness({
    listAgents: async () => [CLAUDE],
    worktreeInfo: async () => ({ isGit: true, base: "main", reason: null }),
  });
  const open = await screen.findByRole("button", { name: "New thread" });
  await vi.waitFor(() => expect(open).toHaveProperty("disabled", false));
  fireEvent.click(open);
  const base = await screen.findByRole("textbox", { name: "Base" });
  const create = screen.getByRole("button", { name: "Create thread" });
  expect(create).toHaveProperty("disabled", false);
  fireEvent.change(base, { target: { value: "  " } });
  expect(create).toHaveProperty("disabled", true);
  expect(screen.getByText("Choose a base for the worktree.")).toBeTruthy();
});

// Fails if collapsing a project does not hide its threads.
test("collapsing a project hides its threads and expanding restores them", async () => {
  harness();
  await screen.findByRole("button", { name: /Fix flaky auth test/ });
  const toggle = screen.getByRole("button", { name: "demo" });
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
  fireEvent.click(toggle);
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(screen.queryByRole("button", { name: /Fix flaky auth test/ })).toBeNull();
  fireEvent.click(toggle);
  expect(screen.getByRole("button", { name: /Fix flaky auth test/ })).toBeTruthy();
});

// Fails if the usage dialog does not reload rows each time it opens.
test("the usage dialog reloads rows on reopen", async () => {
  const usageSummary = vi.fn<Ipc["usageSummary"]>(async () => []);
  harness({ usageSummary });
  fireEvent.click(await screen.findByRole("button", { name: "Usage" }));
  await screen.findByText("No usage yet.");
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  usageSummary.mockResolvedValueOnce([
    { agent: "qwen-code", model: "q", turns: 1, inputTokens: 2_500_000, outputTokens: 1, cacheReadTokens: 0, cacheWriteTokens: 0 },
  ]);
  fireEvent.click(screen.getByRole("button", { name: "Usage" }));
  expect(await screen.findByText("2.5M")).toBeTruthy();
  expect(usageSummary).toHaveBeenCalledTimes(2);
});

async function openAddDialog() {
  fireEvent.click(await screen.findByRole("button", { name: "Add project" }));
  return screen.getByLabelText("Project path") as HTMLInputElement;
}

// Fails if a refused add closes the dialog and loses the typed path.
test("a failing add keeps the dialog open with the path and the message", async () => {
  harness({ addProject: async (path) => { throw new Error(`No folder at ${path}.`); } });
  const input = await openAddDialog();
  fireEvent.change(input, { target: { value: "/nope" } });
  fireEvent.submit(input.closest("form")!);
  expect((await screen.findByRole("alert")).textContent).toBe("No folder at /nope.");
  expect((screen.getByLabelText("Project path") as HTMLInputElement).value).toBe("/nope");
});

// Fails if the picked folder is dropped, or a cancelled picker clears what was typed.
test("Choose fills the path with the picked folder and a cancel keeps the typed text", async () => {
  const picks: (string | null)[] = ["/Users/me/site", null];
  harness({ chooseFolder: async () => picks.shift() ?? null });
  const input = await openAddDialog();
  fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
  await vi.waitFor(() => expect(input.value).toBe("/Users/me/site"));
  fireEvent.change(input, { target: { value: "~/typed" } });
  fireEvent.click(screen.getByRole("button", { name: "Choose…" }));
  await vi.waitFor(() => expect(picks.length).toBe(0));
  expect(input.value).toBe("~/typed");
});

// Fails if adding a path already in Hearth appends a second sidebar row.
test("adding a folder already in Hearth says so and keeps one row", async () => {
  const base = createMockIpc();
  const existing = (await base.listProjects())[0]!;
  harness({ addProject: async () => existing });
  await vi.waitFor(() => expect(screen.queryAllByText(existing.name).length).toBe(1));
  const input = await openAddDialog();
  fireEvent.change(input, { target: { value: existing.path } });
  fireEvent.submit(input.closest("form")!);
  expect((await screen.findByRole("alert")).textContent).toBe(`${existing.name} is already in Hearth.`);
  expect(screen.queryAllByText(existing.name).length).toBe(1);
});
