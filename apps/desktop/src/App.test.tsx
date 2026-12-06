import type { AgentEvent, ApprovalDecision } from "@hearth/protocol";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { App } from "./App";
import type { DeleteBranchOutcome, RemoveWorktreeOutcome, InstalledAgent, Ipc, ThreadEventPayload, ThreadModels, ThreadSnapshot } from "./ipc/contract";
import { createMockIpc } from "./ipc/mock";
import { createAppStore, nextFrame } from "./state/store";

const THREAD = { id: "th", projectId: "p", title: "Thread one", agent: "claude-code", model: "opus", branch: null, archived: false };

beforeEach(() => {
  // jsdom has no layout: give every element a size so the virtualizer has a viewport.
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    width: 800, height: 40, top: 0, left: 0, right: 800, bottom: 40, x: 0, y: 0, toJSON: () => ({}),
  });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, value: 800 });
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, value: 800 });
  HTMLElement.prototype.scrollTo = function (this: HTMLElement, opts?: ScrollToOptions | number) {
    this.scrollTop = typeof opts === "object" ? (opts.top ?? 0) : 0;
    this.dispatchEvent(new Event("scroll"));
  };
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

/** A manual animation-frame queue. */
function frames() {
  const queue: (() => void)[] = [];
  return {
    raf: (cb: () => void) => void queue.push(cb),
    pending: () => queue.length,
    run: () => act(() => queue.splice(0).forEach((cb) => cb())),
  };
}

const QWEN: InstalledAgent = {
  id: "qwen-code",
  label: "Qwen Code",
  status: { kind: "ready" },
  remembersApprovals: true,
};
const CLAUDE: InstalledAgent = {
  id: "claude-code",
  label: "Claude Code",
  status: { kind: "ready" },
  remembersApprovals: false,
};

function fakeIpc(snapshot: ThreadSnapshot = { thread: THREAD, turns: [], lastSeq: 0 }) {
  let emit: (p: ThreadEventPayload) => void = () => {};
  const ipc = {
    listAgents: vi.fn(async (): Promise<InstalledAgent[]> => [{ ...CLAUDE, remembersApprovals: true }]),
    usageSummary: vi.fn<Ipc["usageSummary"]>(async () => []),
    diagnosticsPreview: vi.fn<Ipc["diagnosticsPreview"]>(async () => ""),
    diagnosticsSave: vi.fn<Ipc["diagnosticsSave"]>(async () => ""),
    dataSummary: vi.fn<Ipc["dataSummary"]>(async () => ({ dataDir: "", sizeBytes: 0, projects: [], worktrees: [] })),
    deleteAllData: vi.fn<Ipc["deleteAllData"]>(async () => {}),
    listProjects: vi.fn(async () => [{ id: "p", name: "proj", path: "/work/proj" }]),
    addProject: vi.fn(),
    chooseFolder: vi.fn<Ipc["chooseFolder"]>(async () => null),
    projectRemovalSummary: vi.fn<Ipc["projectRemovalSummary"]>(async () => ({ name: "proj", path: "/work/proj", threadCount: 1, worktrees: ["/work/proj-wt"] })),
    removeProject: vi.fn<Ipc["removeProject"]>(async () => {}),
    listThreads: vi.fn<Ipc["listThreads"]>(async () => [THREAD]),
    worktreeInfo: vi.fn<Ipc["worktreeInfo"]>(async () => ({ isGit: false, base: null, reason: null })),
    createThread: vi.fn(),
    loadThread: vi.fn<Ipc["loadThread"]>(async () => snapshot),
    reviewTurns: vi.fn<Ipc["reviewTurns"]>(async () => []),
    startWorktreeReview: vi.fn<Ipc["startWorktreeReview"]>(async () => "review"),
    worktreeDiffStat: vi.fn<Ipc["worktreeDiffStat"]>(async () => null),
    worktreeDiffFiles: vi.fn<Ipc["worktreeDiffFiles"]>(async () => null),
    worktreeDiffFile: vi.fn<Ipc["worktreeDiffFile"]>(async () => null),
    releaseWorktreeReview: vi.fn<Ipc["releaseWorktreeReview"]>(async () => {}),
    turnDiffFiles: vi.fn<Ipc["turnDiffFiles"]>(async () => null),
    turnDiffFile: vi.fn<Ipc["turnDiffFile"]>(async () => null),
    archiveThread: vi.fn<Ipc["archiveThread"]>(async () => ({ ...THREAD, archived: true })),
    restoreThread: vi.fn<Ipc["restoreThread"]>(async () => THREAD),
    cleanupState: vi.fn<Ipc["cleanupState"]>(async () => null),
    removeThreadWorktree: vi.fn(async (): Promise<RemoveWorktreeOutcome> => ({ kind: "done" })),
    deleteThreadBranch: vi.fn(async (): Promise<DeleteBranchOutcome> => ({ kind: "done", tip: "abc123" })),
    listThreadModels: vi.fn(async (): Promise<ThreadModels> => ({ choices: [], selected: null, current: null })),
    setThreadModel: vi.fn<Ipc["setThreadModel"]>(async () => THREAD),
    agentProfiles: vi.fn<Ipc["agentProfiles"]>(async () => ({ profiles: [], defaultProfile: null })),
    saveAgentProfiles: vi.fn<Ipc["saveAgentProfiles"]>(async () => ({ profiles: [], defaultProfile: null })),
    draftProfileSwitch: vi.fn<Ipc["draftProfileSwitch"]>(async () => ({ threadId: "th", sourceAgent: "claude-code", targetAgent: "claude-code", text: "" })),
    startProfileSwitch: vi.fn<Ipc["startProfileSwitch"]>(async () => THREAD),
    draftHandoff: vi.fn<Ipc["draftHandoff"]>(async (threadId, target) => ({ threadId, sourceAgent: "claude-code", targetAgent: target, text: `Draft for ${target}` })),
    startHandoff: vi.fn<Ipc["startHandoff"]>(async () => ({ ...THREAD, agent: "qwen-code" })),
    stagedReview: vi.fn<Ipc["stagedReview"]>(async () => ({ branch: "main", head: null, files: [], stagedIdentity: [] })),
    commitStaged: vi.fn<Ipc["commitStaged"]>(async () => ({ branch: "main", id: "abc", hooksChanged: false })),
    pendingPushReview: vi.fn<Ipc["pendingPushReview"]>(async () => null),
    confirmPushReview: vi.fn<Ipc["confirmPushReview"]>(async () => {}),
    pushBranch: vi.fn<Ipc["pushBranch"]>(async () => ({ remote: "origin", branch: "main", head: "abc" })),
    prDraft: vi.fn<Ipc["prDraft"]>(async () => ({ title: "Subject", body: "Body" })),
    draftCommitMessage: vi.fn<Ipc["draftCommitMessage"]>(async () => ({ title: "feat: drafted", body: "Why it changed." })),
    draftPullRequest: vi.fn<Ipc["draftPullRequest"]>(async () => ({ title: "feat: drafted pr", body: "PR body." })),
    cancelShipDraft: vi.fn<Ipc["cancelShipDraft"]>(async () => {}),
    openPr: vi.fn<Ipc["openPr"]>(async () => ({ url: "https://github.com/o/r/pull/1", created: true })),
    openPullRequest: vi.fn<Ipc["openPullRequest"]>(async () => {}),
    sendMessage: vi.fn(async () => THREAD),
    answerApproval: vi.fn(async () => {}),
    cancelTurn: vi.fn(async () => {}),
    onThreadEvent: (h: (p: ThreadEventPayload) => void) => {
      emit = h;
      return () => {};
    },
  } satisfies Record<keyof Ipc, unknown>;
  const send = (event: AgentEvent, seq = 1, model?: string) =>
    act(() => emit({ threadId: "th", turnId: "t1", seq, event, model }));
  const sendFor = (threadId: string, event: AgentEvent, seq = 1) =>
    act(() => emit({ threadId, turnId: "t1", seq, event }));
  return { ipc: ipc as Ipc & typeof ipc, send, sendFor };
}

/** Opens a header menu by its button and picks an item. */
function pickMenu(trigger: string | RegExp, item: string | RegExp) {
  fireEvent.click(screen.getByRole("button", { name: trigger }));
  fireEvent.click(screen.getByRole("menuitem", { name: item }));
}

const radio = (name: string) => screen.getByRole("menuitemradio", { name });

async function openThread(ipc: Ipc, f = frames()) {
  const store = createAppStore(ipc, { raf: f.raf });
  render(<App store={store} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Thread one/ }));
  await screen.findByLabelText("Message");
  await vi.waitFor(() => expect((screen.getByLabelText("Message") as HTMLTextAreaElement).disabled).toBe(false));
  return { store, f };
}

// Fails if rejection leaves a stale catalog, a change loses an alias or relabels old replies,
// or Send is enabled before the new selection is ready.
test("model changes keep historical labels and accept only the acknowledged selection", async () => {
  const { ipc, send } = fakeIpc({
    thread: THREAD,
    lastSeq: 2,
    turns: [{
      turnId: "prior",
      agent: "claude-code",
      model: "prior-model",
      input: { kind: "text", text: "Earlier request" },
      events: [
        { kind: "text.delta", text: "Earlier reply" },
        { kind: "turn.end", stopReason: "endTurn" },
      ],
      approvals: [],
    }],
  });
  ipc.listThreadModels.mockResolvedValue({
    selected: null,
    current: "opus",
    choices: [
      { id: "default", label: "Default", resolvedId: "opus" },
      { id: "opus", label: "Opus", resolvedId: "opus" },
      { id: "sonnet", label: "Sonnet", resolvedId: "sonnet" },
    ],
  });
  const { f } = await openThread(ipc);
  const trigger = () => screen.getByRole("button", { name: /Model/ });
  fireEvent.click(trigger());
  await screen.findByRole("menuitemradio", { name: "Sonnet" });

  let refresh: () => void = () => {};
  ipc.listThreadModels.mockImplementationOnce(() => new Promise((resolve) => {
    refresh = () => resolve({
      selected: null,
      current: "haiku",
      choices: [
        { id: "default", label: "Default", resolvedId: "opus" },
        { id: "opus", label: "Opus", resolvedId: "opus" },
        { id: "haiku", label: "Haiku", resolvedId: "haiku" },
      ],
    });
  }));
  ipc.setThreadModel.mockRejectedValueOnce(new Error("The model change was rejected."));
  fireEvent.click(radio("Sonnet"));
  expect((await screen.findByRole("alert")).textContent).toBe("The model change was rejected.");
  expect(screen.getByRole("button", { name: "Send" }).hasAttribute("disabled")).toBe(true);
  await act(async () => refresh());

  fireEvent.click(trigger());
  expect(radio("Opus").getAttribute("aria-checked")).toBe("true");
  expect(screen.queryByRole("menuitemradio", { name: "Sonnet" })).toBeNull();
  expect(radio("Haiku")).toBeDefined();

  let acknowledge: () => void = () => {};
  ipc.setThreadModel.mockImplementationOnce(() => new Promise((resolve) => {
    acknowledge = () => resolve(THREAD);
  }));
  fireEvent.click(radio("Default"));
  expect(screen.getByRole("button", { name: "Send" }).hasAttribute("disabled")).toBe(true);
  await act(async () => acknowledge());

  expect(ipc.setThreadModel).toHaveBeenLastCalledWith("th", "default");
  fireEvent.click(trigger());
  expect(radio("Default").getAttribute("aria-checked")).toBe("true");
  fireEvent.click(trigger());
  expect(screen.getByText("Reply model: prior-model")).toBeDefined();
  fireEvent.change(screen.getByLabelText("Message"), { target: { value: "Another request" } });
  expect(screen.getByRole("button", { name: "Send" }).hasAttribute("disabled")).toBe(false);

  let finishSend: () => void = () => {};
  ipc.sendMessage.mockImplementationOnce(() => new Promise((resolve) => {
    finishSend = () => resolve({ ...THREAD, title: "Updated thread title", model: "old-model" });
  }));
  fireEvent.change(screen.getByLabelText("Message"), { target: { value: "Another request" } });
  fireEvent.click(screen.getByRole("button", { name: "Send" }));
  await send({ kind: "text.delta", text: "Live reply" }, 3, "observed-model");
  f.run();
  await act(async () => finishSend());
  expect(screen.getByRole("button", { name: /^Updated thread title/ })).toBeDefined();
  expect(screen.getByText(/Claude Code · observed-model/)).toBeDefined();
  expect(screen.getByText("Reply model: observed-model")).toBeDefined();
});

// Fails if each delta is rendered on arrival, or if deltas become separate blocks.
test("deltas arriving within one frame show as one merged block after the frame", async () => {
  const { ipc, send } = fakeIpc();
  const { f } = await openThread(ipc);
  for (const text of ["Hel", "lo ", "world"]) await send({ kind: "text.delta", text });
  expect(screen.queryByText(/Hel/)).toBeNull();
  expect(f.pending()).toBe(1);
  f.run();
  const blocks = document.querySelectorAll(".block.text");
  expect(blocks).toHaveLength(1);
  expect(blocks[0]?.textContent).toBe("Hello world");
});

// Fails if a button sends the wrong decision, or none, to the backend.
test.each([
  ["Allow once", "allowOnce"],
  ["Allow for this thread", "allowForThread"],
  ["Deny", "deny"],
] as [string, ApprovalDecision][])("approval button %s answers %s", async (label, decision) => {
  const { ipc, send } = fakeIpc();
  const { f } = await openThread(ipc);
  await send({
    kind: "approval.request",
    request: { id: "a9", tool: "Bash", title: "Run tests", detail: "cargo test", options: [] },
  });
  f.run();
  let accept = () => {};
  ipc.answerApproval.mockImplementationOnce(() => new Promise<void>((resolve) => { accept = resolve; }));
  const button = await screen.findByRole("button", { name: label });
  fireEvent.click(button);
  fireEvent.click(button);
  expect(ipc.answerApproval).toHaveBeenCalledExactlyOnceWith("th", "a9", decision);
  expect(screen.getByRole("button", { name: label })).toBe(button);
  await act(async () => accept());
  expect(screen.queryByRole("button", { name: label })).toBeNull();
});

// Fails if the shortcut does not send, does not clear the box, or plain Enter sends too.
test("Cmd+Enter sends the message and clears the composer; plain Enter does not send", async () => {
  const { ipc } = fakeIpc();
  await openThread(ipc);
  const box = screen.getByLabelText("Message") as HTMLTextAreaElement;
  fireEvent.change(box, { target: { value: "fix the test" } });
  fireEvent.keyDown(box, { key: "Enter" });
  expect(ipc.sendMessage).not.toHaveBeenCalled();
  fireEvent.keyDown(box, { key: "Enter", metaKey: true });
  expect(ipc.sendMessage).toHaveBeenCalledWith("th", { kind: "text", text: "fix the test" });
  expect(box.value).toBe("");
});

// Fails if the header keeps the empty model a new thread starts with, instead of the
// model the agent reported when the turn started.
test("the header shows the model the agent reported after the first message", async () => {
  const fresh = { ...THREAD, model: "" };
  const { ipc } = fakeIpc({ thread: fresh, turns: [], lastSeq: 0 });
  ipc.listThreads.mockImplementation(async () => [fresh]);
  ipc.sendMessage.mockImplementation(async () => ({ ...fresh, model: "qwen4-max" }));
  await openThread(ipc);
  expect(screen.queryByText(/qwen4-max/)).toBeNull();
  const box = screen.getByLabelText("Message");
  fireEvent.change(box, { target: { value: "hi" } });
  fireEvent.keyDown(box, { key: "Enter", metaKey: true });
  expect((await screen.findAllByText(/qwen4-max/)).length).toBeGreaterThan(0);
});

// Fails if Cmd+. does not cancel the running turn, or cancels when nothing runs.
test("Cmd+. cancels the running turn only", async () => {
  const { ipc } = fakeIpc();
  await openThread(ipc);
  const box = screen.getByLabelText("Message") as HTMLTextAreaElement;
  fireEvent.keyDown(box, { key: ".", metaKey: true });
  expect(ipc.cancelTurn).not.toHaveBeenCalled();
  fireEvent.change(box, { target: { value: "go" } });
  fireEvent.keyDown(box, { key: "Enter", metaKey: true });
  fireEvent.keyDown(box, { key: ".", metaKey: true });
  expect(ipc.cancelTurn).toHaveBeenCalledWith("th");
});

// Fails if the transcript mounts a row per block instead of only the visible ones.
test("a 10,000-event thread keeps fewer than 100 rows in the DOM", async () => {
  const events: AgentEvent[] = Array.from({ length: 10_000 }, (_, i) => ({ kind: "error", message: `e${i}` }));
  const { ipc } = fakeIpc({
    thread: THREAD,
    turns: [{ turnId: "t1", agent: "claude-code", model: "opus", input: { kind: "text", text: "hi" }, events, approvals: [] }],
    lastSeq: events.length,
  });
  await openThread(ipc);
  const rows = document.querySelectorAll(".transcript .row");
  expect(rows.length).toBeGreaterThan(0);
  expect(rows.length).toBeLessThan(100);
});

// Fails if the send -> stream -> approval -> turn end flow breaks anywhere between UI, store and IPC.
test("the mock backend drives a thread from send to the end of the turn", async () => {
  const steps: (() => void)[] = [];
  const f = frames();
  const ipc = createMockIpc({ schedule: (s) => void steps.push(s) });
  const store = createAppStore(ipc, { raf: f.raf });
  render(<App store={store} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Fix flaky auth test/ }));
  await screen.findByText(/timing race in the session refresh/);

  const box = screen.getByLabelText("Message");
  fireEvent.change(box, { target: { value: "run it again" } });
  fireEvent.keyDown(box, { key: "Enter", metaKey: true });

  const drain = () => {
    while (steps.length > 0) act(() => steps.shift()?.());
    f.run();
  };
  await vi.waitFor(() => expect(steps.length).toBeGreaterThan(0));
  drain(); // runs up to the approval request
  const card = await screen.findByRole("group", { name: /Run the auth tests/ });
  expect(screen.getByRole("button", { name: "Stop" })).toBeTruthy();
  fireEvent.click(within(card).getByRole("button", { name: "Allow once" }));
  await vi.waitFor(() => expect(steps.length).toBeGreaterThan(0));
  drain();
  expect(await screen.findByText(/passes ten runs in a row/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
});

// Fails if events wait for an animation frame that a hidden window never gets,
// or if the callback runs twice when both the frame and the timer fire.
test("the frame scheduler falls back to a timer and runs once", () => {
  vi.useFakeTimers();
  const frameCbs: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frameCbs.push(cb));
  const cb = vi.fn();
  nextFrame(cb);
  expect(cb).not.toHaveBeenCalled();
  vi.advanceTimersByTime(100);
  expect(cb).toHaveBeenCalledTimes(1);
  frameCbs.forEach((f) => f(0));
  expect(cb).toHaveBeenCalledTimes(1);
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

// Fails if the selector ignores availability or sends the default agent instead of the chosen one.
test.each([
  { status: { kind: "ready" }, expected: CLAUDE.id },
  { status: { kind: "unsupported", version: "1.0.0" }, expected: QWEN.id },
] satisfies { status: InstalledAgent["status"]; expected: InstalledAgent["id"] }[])(
  "new thread routes to an available agent when Claude is $status.kind",
  async ({ status, expected }) => {
    const { ipc } = fakeIpc();
    ipc.listAgents.mockResolvedValue([QWEN, { ...CLAUDE, status }]);
    ipc.createThread.mockResolvedValue({ ...THREAD, agent: expected });
    const store = createAppStore(ipc);
    render(<App store={store} />);
    const button = await screen.findByRole("button", { name: "New thread" });
    await vi.waitFor(() => expect(button).not.toHaveProperty("disabled", true));
    fireEvent.click(button);
    const selector = await screen.findByRole("radiogroup", { name: "Agent" });
    if (status.kind === "ready") {
      fireEvent.click(within(selector).getByRole("radio", { name: /Claude Code/ }));
    } else {
      expect(within(selector).getByRole("radio", { name: /Claude Code.*unsupported version 1.0.0/ }))
        .toHaveProperty("disabled", true);
    }
    await vi.waitFor(() => expect(screen.getByRole("button", { name: "Create thread" })).not.toHaveProperty("disabled", true));
    fireEvent.click(screen.getByRole("button", { name: "Create thread" }));
    await vi.waitFor(() => expect(ipc.createThread).toHaveBeenCalledWith("p", expected, null, null));
  },
);

// Fails if choosing another project in the dialog still creates the thread in the first one.
test("new thread is created in the project chosen in the dialog", async () => {
  const { ipc } = fakeIpc();
  ipc.listProjects.mockResolvedValue([{ id: "p", name: "proj", path: "/work/proj" }, { id: "q", name: "other", path: "/work/other" }]);
  ipc.createThread.mockResolvedValue(THREAD);
  render(<App store={createAppStore(ipc)} />);
  fireEvent.click(await screen.findByRole("button", { name: "New thread" }));
  fireEvent.change(await screen.findByRole("combobox", { name: "Project" }), { target: { value: "q" } });
  await vi.waitFor(() => expect(ipc.worktreeInfo).toHaveBeenCalledWith("q"));
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Create thread" })).not.toHaveProperty("disabled", true));
  fireEvent.click(screen.getByRole("button", { name: "Create thread" }));
  await vi.waitFor(() => expect(ipc.createThread).toHaveBeenCalledWith("q", CLAUDE.id, null, null));
});

// Fails if "Choose a folder…" does not add the picked folder as a project and create the thread there.
test("choosing a folder in the dialog adds it as a project and creates the thread there", async () => {
  const { ipc } = fakeIpc();
  ipc.chooseFolder.mockResolvedValue("/work/new");
  ipc.addProject.mockResolvedValue({ id: "n", name: "new", path: "/work/new" });
  ipc.createThread.mockResolvedValue(THREAD);
  render(<App store={createAppStore(ipc)} />);
  fireEvent.click(await screen.findByRole("button", { name: "New thread" }));
  fireEvent.change(await screen.findByRole("combobox", { name: "Project" }), { target: { value: "__choose_folder__" } });
  await vi.waitFor(() => expect(ipc.addProject).toHaveBeenCalledWith("/work/new"));
  await vi.waitFor(() => expect(ipc.worktreeInfo).toHaveBeenCalledWith("n"));
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Create thread" })).not.toHaveProperty("disabled", true));
  fireEvent.click(screen.getByRole("button", { name: "Create thread" }));
  await vi.waitFor(() => expect(ipc.createThread).toHaveBeenCalledWith("n", CLAUDE.id, null, null));
});

// Fails if a cancelled or failed folder panel changes the selected project.
test.each([
  { name: "cancel", pick: async () => null, alert: false },
  { name: "error", pick: async () => { throw new Error("panel failed"); }, alert: true },
])("a $name in the folder panel keeps the selected project", async ({ pick, alert }) => {
  const { ipc } = fakeIpc();
  ipc.chooseFolder.mockImplementation(pick);
  render(<App store={createAppStore(ipc)} />);
  fireEvent.click(await screen.findByRole("button", { name: "New thread" }));
  const select = await screen.findByRole("combobox", { name: "Project" });
  fireEvent.change(select, { target: { value: "__choose_folder__" } });
  await vi.waitFor(() => expect(ipc.chooseFolder).toHaveBeenCalled());
  if (alert) expect((await screen.findByRole("alert")).textContent).toBe("panel failed");
  await vi.waitFor(() => expect((select as HTMLSelectElement).value).toBe("p"));
  expect(ipc.addProject).not.toHaveBeenCalled();
});

// Fails if a single ready agent bypasses the directory choice or the selected base.
test.each([
  { mode: "worktree", expected: "topic" },
  { mode: "repo", expected: null },
])("new thread uses the selected $mode directory", async ({ mode, expected }) => {
  const { ipc } = fakeIpc();
  ipc.worktreeInfo.mockResolvedValue({ isGit: true, base: "main", reason: null });
  ipc.createThread.mockResolvedValue(THREAD);
  render(<App store={createAppStore(ipc)} />);
  fireEvent.click(await screen.findByRole("button", { name: "New thread" }));
  const directory = await screen.findByRole("radiogroup", { name: "Working directory" });
  expect(within(directory).getByRole("radio", { name: /New worktree/ }).getAttribute("aria-checked")).toBe("true");
  fireEvent.change(screen.getByRole("textbox", { name: "Base" }), { target: { value: "topic" } });
  fireEvent.change(screen.getByRole("textbox", { name: "Worktree parent" }), { target: { value: "/tmp/trees" } });
  if (mode === "repo") {
    fireEvent.click(within(directory).getByRole("radio", { name: /Work in repo/ }));
    expect(screen.queryByRole("textbox", { name: "Worktree parent" })).toBeNull();
  }
  fireEvent.click(screen.getByRole("button", { name: "Create thread" }));
  await vi.waitFor(() => expect(ipc.createThread).toHaveBeenCalledWith("p", CLAUDE.id, expected, mode === "worktree" ? "/tmp/trees" : null));
});

// Fails if a rejected creation loses the chosen inputs or allows duplicate submissions.
test("worktree creation retains inputs after failure and closes after retry", async () => {
  const { ipc } = fakeIpc();
  ipc.worktreeInfo.mockResolvedValue({ isGit: true, base: "main", reason: null });
  let rejectCreation: (error: Error) => void = () => {};
  ipc.createThread.mockImplementationOnce(() => new Promise((_, reject) => { rejectCreation = reject; }));
  ipc.createThread.mockResolvedValueOnce(THREAD);
  render(<App store={createAppStore(ipc)} />);
  fireEvent.click(await screen.findByRole("button", { name: "New thread" }));
  const base = await screen.findByRole("textbox", { name: "Base" });
  const parent = screen.getByRole("textbox", { name: "Worktree parent" });
  fireEvent.change(base, { target: { value: "topic" } });
  fireEvent.change(parent, { target: { value: "/tmp/missing" } });
  const submit = screen.getByRole("button", { name: "Create thread" });
  fireEvent.click(submit);
  expect(submit).toHaveProperty("disabled", true);
  fireEvent.click(submit);
  expect(ipc.createThread).toHaveBeenCalledTimes(1);
  await act(async () => rejectCreation(new Error("Folder does not exist")));
  expect((await screen.findByRole("alert")).textContent).toContain("Folder does not exist");
  expect(base).toHaveProperty("value", "topic");
  expect(parent).toHaveProperty("value", "/tmp/missing");
  fireEvent.change(parent, { target: { value: "/tmp/existing" } });
  fireEvent.click(submit);
  await vi.waitFor(() => expect(screen.queryByRole("button", { name: "Create thread" })).toBeNull());
  expect(ipc.createThread).toHaveBeenLastCalledWith("p", CLAUDE.id, "topic", "/tmp/existing");
});

// Fails if an agent without a known approval scope offers a remembered approval.
test("an unscoped approval only offers one-shot choices", async () => {
  const { ipc, send } = fakeIpc();
  ipc.listAgents.mockResolvedValue([CLAUDE]);
  const { f } = await openThread(ipc);
  await send({
    kind: "approval.request",
    request: { id: "a", tool: "Read", title: "Read file", detail: "", options: [] },
  });
  f.run();
  expect(screen.getByRole("button", { name: "Allow once" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Deny" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Allow for this thread" })).toBeNull();
});

// Fails if a hand-off approval offers "Allow for this thread" (Hearth asks each time) or does not answer the backend.
test("a hand-off approval offers only Allow once and Deny and answers the backend", async () => {
  const { ipc, send } = fakeIpc();
  const { f } = await openThread(ipc);
  await send({
    kind: "approval.request",
    request: { id: "h1", tool: "hearth.handoff", title: "Hand off to Claude Code", detail: "Write the tests", options: [] },
  });
  f.run();
  expect(screen.queryByRole("button", { name: "Allow for this thread" })).toBeNull();
  fireEvent.click(await screen.findByRole("button", { name: "Allow once" }));
  expect(ipc.answerApproval).toHaveBeenCalledExactlyOnceWith("th", "h1", "allowOnce");
});

// Fails if a hand-off sub-thread never reaches the sidebar, replaces the other threads, or
// is not shown under its parent.
test("an event for an unlisted sub-thread lists it under its parent without dropping others", async () => {
  const { ipc, sendFor } = fakeIpc();
  const child = { ...THREAD, id: "kid", title: "Hand-off: write docs", parentThreadId: "th" };
  const other = { ...THREAD, id: "zz", title: "Unrelated" };
  ipc.listThreads.mockResolvedValueOnce([THREAD, other]).mockResolvedValue([THREAD, other, child]);
  const { f } = await openThread(ipc);
  await sendFor("kid", { kind: "text.delta", text: "hi" });
  f.run();
  const row = await screen.findByRole("button", { name: /Hand-off: write docs/ });
  expect(row.classList.contains("child")).toBe(true);
  const names = screen.getAllByRole("button", { name: /Thread one|Unrelated|Hand-off/ }).map((b) => b.querySelector(".t-title")?.textContent);
  expect(names).toEqual(["Thread one", "Hand-off: write docs", "Unrelated"]);
});

// Fails if every frame refetches the thread lists although all events are for listed threads.
test("events for listed threads never reload the thread lists", async () => {
  const { ipc, send } = fakeIpc();
  const { f } = await openThread(ipc);
  const calls = ipc.listThreads.mock.calls.length;
  await send({ kind: "text.delta", text: "a" });
  f.run();
  await send({ kind: "text.delta", text: "b" }, 2);
  f.run();
  expect(ipc.listThreads.mock.calls.length).toBe(calls);
});

// Fails if the latest turn or selected file cannot be reviewed and closing loses the composer.
test("opens changes and selects a historical turn and file", async () => {
  const { ipc } = fakeIpc();
  ipc.reviewTurns.mockResolvedValue([{ turnId: "old", label: "Earlier", available: true }, { turnId: "new", label: "Latest", available: true }]);
  ipc.turnDiffFiles.mockImplementation(async (_thread, turn) => [{ id: turn, path: `${turn}.txt`, oldPath: null, status: "modified" }]);
  ipc.turnDiffFile.mockImplementation(async (_thread, _turn, file) => ({ binary: false, hunks: [{ header: "@@", rows: [{ kind: "add", text: `${file} content`, oldLine: null, newLine: 1 }], splitRows: [{ left: null, right: 0, notice: null }] }] }));
  await openThread(ipc);
  fireEvent.change(screen.getByLabelText("Message"), { target: { value: "draft" } });
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  expect(await screen.findByText("new content", { exact: false })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Earlier" }));
  expect(await screen.findByText("old content", { exact: false })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Close panel" }));
  expect((screen.getByLabelText("Message") as HTMLTextAreaElement).value).toBe("draft");
});

// Fails if changing the view hides line numbers or the changed text.
test("switches between unified and side by side diffs", async () => {
  const { ipc } = fakeIpc();
  ipc.reviewTurns.mockResolvedValue([{ turnId: "t", label: "Turn", available: true }]);
  ipc.turnDiffFiles.mockResolvedValue([{ id: "f", path: "file", oldPath: null, status: "modified" }]);
  ipc.turnDiffFile.mockResolvedValue({ binary: false, hunks: [{ header: "@@", rows: [{ kind: "delete", text: "before", oldLine: 4, newLine: null }, { kind: "add", text: "after", oldLine: null, newLine: 5 }], splitRows: [{ left: 0, right: 1, notice: null }] }] });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  expect(await screen.findByText(/4.*before/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Side by side" }));
  expect(screen.getByText(/4.*before/)).toBeTruthy();
  expect(screen.getByText(/5.*after/)).toBeTruthy();
  expect(screen.getByText(/4.*before/).parentElement).toBe(screen.getByText(/5.*after/).parentElement);
});

// Fails if a late response replaces the currently selected turn's empty result.
test("keeps unavailable and empty turn results scoped to the selection", async () => {
  const { ipc } = fakeIpc();
  let resolveOld: (value: Awaited<ReturnType<Ipc["turnDiffFiles"]>>) => void = () => {};
  ipc.reviewTurns.mockResolvedValue([{ turnId: "old", label: "Earlier", available: true }, { turnId: "new", label: "Latest", available: true }]);
  ipc.turnDiffFiles.mockImplementation((_thread, turn) => turn === "old" ? new Promise((resolve) => { resolveOld = resolve; }) : Promise.resolve([]));
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  expect(await screen.findByText("No files changed in this turn.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Earlier" }));
  fireEvent.click(screen.getByRole("button", { name: "Latest" }));
  await act(async () => resolveOld(null));
  expect(await screen.findByText("No files changed in this turn.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Earlier" }));
  await act(async () => resolveOld(null));
  expect(await screen.findByText("Snapshot unavailable for this turn.")).toBeTruthy();
});

// Fails if refresh or switching scope leaves a review allocated or loses the historical diff.
test("refreshes and releases worktree reviews while preserving turn changes", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.listThreads.mockResolvedValue([thread]);
  ipc.reviewTurns.mockResolvedValue([{ turnId: "t", label: "Turn", available: true }]);
  ipc.turnDiffFiles.mockResolvedValue([{ id: "f", path: "turn.txt", oldPath: null, status: "modified" }]);
  ipc.turnDiffFile.mockResolvedValue({ binary: false, hunks: [{ header: "@@", rows: [{ kind: "add", text: "historical", oldLine: null, newLine: 1 }], splitRows: [] }] });
  ipc.startWorktreeReview.mockResolvedValueOnce("one").mockResolvedValueOnce("two");
  ipc.worktreeDiffFiles.mockImplementation(async (_thread, id) => ({ id, files: [{ id: "wf", path: "worktree.txt", oldPath: null, status: "modified" }] }));
  ipc.worktreeDiffFile.mockImplementation(async (_thread, id) => ({ binary: false, hunks: [{ header: "@@", rows: [{ kind: "add", text: `worktree ${id}`, oldLine: null, newLine: 1 }], splitRows: [] }] }));
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  expect(await screen.findByText(/historical/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Whole worktree" }));
  expect(await screen.findByText(/worktree one/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  await vi.waitFor(() => expect(ipc.releaseWorktreeReview).toHaveBeenCalledWith("th", "one"));
  expect(await screen.findByText(/worktree two/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "By turn" }));
  await vi.waitFor(() => expect(ipc.releaseWorktreeReview).toHaveBeenCalledWith("th", "two"));
  expect(await screen.findByText(/historical/)).toBeTruthy();
});

// Fails if a reservation arriving after close is captured or left allocated.
test("releases a late worktree reservation after closing changes", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.listThreads.mockResolvedValue([thread]);
  let resolveStart: (id: string) => void = () => {};
  ipc.startWorktreeReview.mockImplementationOnce(() => new Promise((resolve) => { resolveStart = resolve; }));
  ipc.worktreeDiffFiles.mockResolvedValue({ id: "review", files: [] });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  fireEvent.click(screen.getByRole("button", { name: "Whole worktree" }));
  await vi.waitFor(() => expect(ipc.startWorktreeReview).toHaveBeenCalledTimes(1));
  fireEvent.click(screen.getByRole("button", { name: "Close panel" }));
  fireEvent.click(screen.getByRole("button", { name: "Changes" }));
  fireEvent.click(screen.getByRole("button", { name: "Whole worktree" }));
  expect(ipc.startWorktreeReview).toHaveBeenCalledTimes(1);
  await act(async () => resolveStart("late"));
  expect(ipc.releaseWorktreeReview).toHaveBeenCalledWith("th", "late");
  expect(await screen.findByText("No files changed in this worktree.")).toBeTruthy();
  expect(ipc.startWorktreeReview).toHaveBeenCalledTimes(2);
  expect(ipc.worktreeDiffFiles).toHaveBeenCalledOnce();
  expect(ipc.worktreeDiffFiles).toHaveBeenCalledWith("th", "review");
});

// Fails if archived history disappears or allows sending before it is restored.
test("archive hides a thread while keeping its history available for restore", async () => {
  const ipc = createMockIpc();
  const store = createAppStore(ipc);
  render(<App store={store} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Fix flaky auth test/ }));
  await screen.findByText("It is a timing race in the session refresh.");
  pickMenu("More actions", "Archive thread");
  await vi.waitFor(() => expect((screen.getByLabelText("Message") as HTMLTextAreaElement).disabled).toBe(true));
  expect(screen.queryByRole("button", { name: /Fix flaky auth test/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show archived" }));
  expect(within(screen.getByRole("button", { name: /Fix flaky auth test/ })).getByText("archived")).toBeTruthy();
  expect(screen.getByText("It is a timing race in the session refresh.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  await vi.waitFor(() => expect((screen.getByLabelText("Message") as HTMLTextAreaElement).disabled).toBe(false));
});

// Fails if worktree removal starts before the user confirms the exact path.
test("archived worktree cleanup requires explicit confirmation", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.listThreads.mockResolvedValue([thread]);
  ipc.archiveThread.mockResolvedValue({ ...thread, archived: true });
  ipc.cleanupState.mockResolvedValue({ path: "/tmp/example/tree", worktreeRemoved: false, branchDeleted: false });
  await openThread(ipc);
  pickMenu("More actions", "Archive thread");
  await screen.findByText("Worktree: /tmp/example/tree");
  fireEvent.click(screen.getByRole("button", { name: "Remove worktree" }));
  expect(screen.getByText("Remove the worktree at /tmp/example/tree? Its branch is kept.")).toBeTruthy();
  expect(ipc.removeThreadWorktree).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Confirm removal" }));
  await vi.waitFor(() => expect(ipc.removeThreadWorktree).toHaveBeenCalledWith("th", false));
});

async function openCleanup(ipc: ReturnType<typeof fakeIpc>["ipc"], thread: Omit<typeof THREAD, "branch"> & { branch: string | null }) {
  ipc.listThreads.mockResolvedValue([thread]);
  ipc.archiveThread.mockResolvedValue({ ...thread, archived: true });
  await openThread(ipc);
  pickMenu("More actions", "Archive thread");
  await screen.findByText("Worktree: /tmp/example/tree");
}

// Fails if archiving a worktree thread does not offer cleanup, or offers it for a branchless thread or a failed archive.
test.each([
  { name: "with a branch", branch: "feature" as string | null, fails: false, opens: true },
  { name: "without a branch", branch: null, fails: false, opens: false },
  { name: "when the archive fails", branch: "feature", fails: true, opens: false },
])("archiving a thread $name opens cleanup: $opens", async ({ branch, fails, opens }) => {
  const thread = { ...THREAD, branch };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.listThreads.mockResolvedValue([thread]);
  if (fails) ipc.archiveThread.mockRejectedValue(new Error("nope"));
  else ipc.archiveThread.mockResolvedValue({ ...thread, archived: true });
  ipc.cleanupState.mockResolvedValue({ path: "/tmp/example/tree", worktreeRemoved: false, branchDeleted: false });
  await openThread(ipc);
  pickMenu("More actions", "Archive thread");
  await vi.waitFor(() => expect(ipc.archiveThread).toHaveBeenCalled());
  if (opens) await screen.findByText("Worktree: /tmp/example/tree");
  else {
    await act(async () => {});
    expect(ipc.cleanupState).not.toHaveBeenCalled();
  }
});

// Fails if the cleanup offer is gone once the auto-opened dialog is closed.
test("the archived banner keeps a Clean up worktree button", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.listThreads.mockResolvedValue([thread]);
  ipc.archiveThread.mockResolvedValue({ ...thread, archived: true });
  ipc.cleanupState.mockResolvedValue({ path: "/tmp/example/tree", worktreeRemoved: false, branchDeleted: false });
  await openThread(ipc);
  pickMenu("More actions", "Archive thread");
  await screen.findByText("Worktree: /tmp/example/tree");
  fireEvent.click(screen.getByRole("button", { name: "Done" }));
  await vi.waitFor(() => expect(screen.queryByText("Worktree: /tmp/example/tree")).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Clean up worktree…" }));
  await screen.findByText("Worktree: /tmp/example/tree");
});

// Fails if Delete branch is clickable while the worktree still exists.
test("cleanup disables Delete branch until the worktree is removed", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.cleanupState.mockResolvedValue({ path: "/tmp/example/tree", worktreeRemoved: false, branchDeleted: false });
  await openCleanup(ipc, thread);
  expect((screen.getByRole("button", { name: "Delete branch" }) as HTMLButtonElement).disabled).toBe(true);
  expect(screen.getByText("Remove the worktree first.")).toBeTruthy();
});

// Fails if the stale Remove offer returns after the worktree is gone, or Delete branch stays locked.
test("cleanup after removal drops Remove and enables Delete branch", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.cleanupState.mockResolvedValueOnce({ path: "/tmp/example/tree", worktreeRemoved: false, branchDeleted: false });
  ipc.cleanupState.mockResolvedValue({ path: "/tmp/example/tree", worktreeRemoved: true, branchDeleted: false });
  ipc.removeThreadWorktree.mockResolvedValueOnce({ kind: "done" });
  await openCleanup(ipc, thread);
  fireEvent.click(screen.getByRole("button", { name: "Remove worktree" }));
  fireEvent.click(screen.getByRole("button", { name: "Confirm removal" }));
  await screen.findByText("Removed");
  expect(screen.queryByRole("button", { name: "Remove worktree" })).toBeNull();
  expect((screen.getByRole("button", { name: "Delete branch" }) as HTMLButtonElement).disabled).toBe(false);
});

// Fails if a dirty worktree is discarded without the separate danger click, or the file list is hidden.
test("cleanup of a dirty worktree lists the files and only the danger click discards", async () => {
  const thread = { ...THREAD, branch: "feature" };
  const { ipc } = fakeIpc({ thread, lastSeq: 0, turns: [] });
  ipc.listThreads.mockResolvedValue([thread]);
  ipc.archiveThread.mockResolvedValue({ ...thread, archived: true });
  ipc.cleanupState.mockResolvedValue({ path: "/tmp/example/tree", worktreeRemoved: false, branchDeleted: false });
  ipc.removeThreadWorktree.mockResolvedValueOnce({ kind: "needsConfirm", files: ["a.txt", "dir/b.txt"], more: 3, hidden: 1 });
  await openThread(ipc);
  pickMenu("More actions", "Archive thread");
  await screen.findByText("Worktree: /tmp/example/tree");
  fireEvent.click(screen.getByRole("button", { name: "Remove worktree" }));
  fireEvent.click(screen.getByRole("button", { name: "Confirm removal" }));
  await screen.findByText("dir/b.txt");
  expect(screen.getByText(/This worktree has 5 uncommitted or ignored files/)).toBeTruthy();
  expect(screen.getByText("+ 3 more")).toBeTruthy();
  expect(screen.getByText("1 files hidden from Git status")).toBeTruthy();
  expect(ipc.removeThreadWorktree).toHaveBeenCalledTimes(1);
  expect(ipc.removeThreadWorktree).toHaveBeenLastCalledWith("th", false);
  fireEvent.click(screen.getByRole("button", { name: "Remove and discard changes" }));
  await vi.waitFor(() => expect(ipc.removeThreadWorktree).toHaveBeenLastCalledWith("th", true));
});

// Fails if pending archive accepts a message or a late history load revives the thread.
test("pending archive blocks sending and survives a late thread load", async () => {
  const { ipc } = fakeIpc();
  let finishLoad: (snapshot: ThreadSnapshot) => void = () => {};
  let finishArchive: (thread: typeof THREAD) => void = () => {};
  ipc.loadThread.mockImplementation(() => new Promise((resolve) => { finishLoad = resolve; }));
  ipc.archiveThread.mockImplementation(() => new Promise((resolve) => { finishArchive = resolve; }));
  const store = createAppStore(ipc);
  render(<App store={store} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Thread one/ }));
  pickMenu("More actions", "Archive thread");
  expect((screen.getByLabelText("Message") as HTMLTextAreaElement).disabled).toBe(true);
  await act(async () => { await store.getState().send("must not appear"); });
  expect(ipc.sendMessage).not.toHaveBeenCalled();
  await act(async () => { finishArchive({ ...THREAD, archived: true }); });
  await act(async () => { finishLoad({ thread: THREAD, turns: [], lastSeq: 0 }); });
  expect(screen.getByRole("button", { name: "Restore" })).toBeTruthy();
  expect((screen.getByLabelText("Message") as HTMLTextAreaElement).disabled).toBe(true);
});

// Fails if Start does not send the edited draft to the chosen target.
test("hand-off Start sends the edited draft to the chosen agent and the header follows", async () => {
  const { ipc } = fakeIpc();
  ipc.listAgents.mockResolvedValue([CLAUDE, QWEN]);
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "More actions" }));
  await vi.waitFor(() => expect(screen.getByRole("menuitem", { name: "Hand off…" }).hasAttribute("disabled")).toBe(false));
  fireEvent.click(screen.getByRole("menuitem", { name: "Hand off…" }));
  const box = (await screen.findByLabelText("Hand-off message")) as HTMLTextAreaElement;
  await vi.waitFor(() => expect(box.value).toBe("Draft for qwen-code"));
  fireEvent.change(box, { target: { value: "Edited preamble" } });
  fireEvent.click(screen.getByRole("button", { name: "Start with Qwen Code" }));
  await vi.waitFor(() => expect(ipc.startHandoff).toHaveBeenCalledWith("th", "qwen-code", "Edited preamble"));
  expect(await screen.findByText(/Qwen Code ·/)).toBeDefined();
  expect(screen.queryByLabelText("Hand-off message")).toBeNull();
});

// Fails if Cancel calls the backend to start the hand-off.
test("hand-off Cancel closes the panel without starting anything", async () => {
  const { ipc } = fakeIpc();
  ipc.listAgents.mockResolvedValue([CLAUDE, QWEN]);
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "More actions" }));
  await vi.waitFor(() => expect(screen.getByRole("menuitem", { name: "Hand off…" }).hasAttribute("disabled")).toBe(false));
  fireEvent.click(screen.getByRole("menuitem", { name: "Hand off…" }));
  await screen.findByLabelText("Hand-off message");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByLabelText("Hand-off message")).toBeNull();
  expect(ipc.startHandoff).not.toHaveBeenCalled();
  expect(ipc.sendMessage).not.toHaveBeenCalled();
});

// Fails if the usage panel does not show the backend's rows, or does not refetch each time it opens.
test("usage panel lists the backend rows and refreshes on every open", async () => {
  const { ipc } = fakeIpc();
  ipc.usageSummary.mockResolvedValueOnce([
    { agent: "claude-code", model: "opus", turns: 3, inputTokens: 1200, outputTokens: 340, cacheReadTokens: 50, cacheWriteTokens: 7 },
  ]);
  render(<App store={createAppStore(ipc, { raf: frames().raf })} />);
  fireEvent.click(await screen.findByRole("button", { name: "Usage" }));
  const row = (await screen.findByText(/Claude Code · opus/)).closest("tr")!;
  expect(within(row).getAllByRole("cell").map((c) => c.textContent)).toEqual(["Claude Code · opus", "3", "1.2k", "340", "50", "7"]);
  expect(screen.getByText("Computed from this Mac's Hearth data. Never sent anywhere.")).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  fireEvent.click(screen.getByRole("button", { name: "Usage" }));
  await vi.waitFor(() => expect(ipc.usageSummary).toHaveBeenCalledTimes(2));
});

// Fails if opening commits or submission loses the reviewed bytes.
test("commit review submits only on explicit action with the exact review", async () => {
  const { ipc } = fakeIpc();
  const review = { branch: "feature", head: "123", files: [{ status: "M", path: [97, 46, 116, 115] }], stagedIdentity: [0, 255] };
  ipc.stagedReview.mockResolvedValue(review);
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("Branch: feature");
  expect(ipc.commitStaged).not.toHaveBeenCalled();
  fireEvent.change(screen.getByLabelText("Commit message"), { target: { value: "my change" } });
  fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
  await screen.findByText("Committed abc on main.");
  expect(ipc.commitStaged).toHaveBeenCalledExactlyOnceWith("th", review, "my change");
});

// Fails if a hook-modified commit is reported as an ordinary one.
test("commit shows the hook warning when a Git hook changed the commit", async () => {
  const { ipc } = fakeIpc();
  ipc.stagedReview.mockResolvedValue({ branch: "feature", head: null, files: [{ status: "A", path: [97] }], stagedIdentity: [1] });
  ipc.commitStaged.mockResolvedValue({ branch: "feature", id: "def", hooksChanged: true });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("Branch: feature");
  fireEvent.change(screen.getByLabelText("Commit message"), { target: { value: "msg" } });
  fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
  expect(await screen.findByText("A Git hook changed this commit. Review it before pushing.")).toBeTruthy();
});

// Fails if a stale failure discards the message or prevents refreshing the review.
test("failed commit preserves message and permits refresh", async () => {
  const { ipc } = fakeIpc();
  ipc.stagedReview.mockResolvedValue({ branch: "feature", head: null, files: [{ status: "A", path: [97] }], stagedIdentity: [1] });
  ipc.commitStaged.mockRejectedValueOnce(new Error("Stale review"));
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("Branch: feature");
  fireEvent.change(screen.getByLabelText("Commit message"), { target: { value: "keep me" } });
  fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
  await screen.findByRole("alert");
  expect((screen.getByLabelText("Commit message") as HTMLTextAreaElement).value).toBe("keep me");
  fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
  await vi.waitFor(() => expect(ipc.stagedReview).toHaveBeenCalledTimes(2));
});

// Fails if a prior thread's review enables committing an empty stage on another thread.
test("switching threads clears the review and empty stage cannot be committed", async () => {
  const { ipc } = fakeIpc();
  const second = { ...THREAD, id: "th2", title: "Thread two" };
  ipc.listThreads.mockResolvedValue([THREAD, second]);
  ipc.loadThread.mockImplementation(async (id) => ({ thread: id === "th2" ? second : THREAD, turns: [], lastSeq: 0 }));
  ipc.stagedReview.mockResolvedValueOnce({ branch: "first", head: null, files: [{ status: "A", path: [97] }], stagedIdentity: [1] })
    .mockResolvedValueOnce({ branch: "second", head: null, files: [], stagedIdentity: [] });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("Branch: first");
  fireEvent.click(screen.getByRole("button", { name: /^Thread two/ }));
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("No changes to commit.");
  expect((screen.getByRole("button", { name: "Commit changes" }) as HTMLButtonElement).disabled).toBe(true);
  expect(ipc.commitStaged).not.toHaveBeenCalled();
});

// Fails if a draft does not fill an untouched commit field, or silently overwrites text the user typed.
test("drafting a commit message fills an untouched field and asks before replacing typed text", async () => {
  const { ipc } = fakeIpc();
  ipc.stagedReview.mockResolvedValue({ branch: "feature", head: null, files: [{ status: "A", path: [97] }], stagedIdentity: [1] });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("Branch: feature");
  const field = () => screen.getByLabelText("Commit message") as HTMLTextAreaElement;
  fireEvent.click(screen.getAllByRole("button", { name: /^Draft with/ })[0]!);
  await vi.waitFor(() => expect(field().value).toBe("feat: drafted\n\nWhy it changed."));
  fireEvent.change(field(), { target: { value: "my own words" } });
  fireEvent.click(screen.getAllByRole("button", { name: /^Draft with/ })[0]!);
  await screen.findByText("Replace your text with the draft?");
  expect(field().value).toBe("my own words");
  fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
  expect(field().value).toBe("my own words");
  fireEvent.click(screen.getAllByRole("button", { name: /^Draft with/ })[0]!);
  fireEvent.click(await screen.findByRole("button", { name: "Replace" }));
  expect(field().value).toBe("feat: drafted\n\nWhy it changed.");
});

// Fails if opening the panel pushes or opens a PR, or a click sends anything but the edited title and body.
test("ship panel pushes and opens a pull request only on click, with the edited text", async () => {
  const { ipc } = fakeIpc();
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await vi.waitFor(() => expect((screen.getByLabelText("Pull request title") as HTMLInputElement).value).toBe("Subject"));
  expect(ipc.pushBranch).not.toHaveBeenCalled();
  expect(ipc.openPr).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Push" }));
  await screen.findByText("Pushed main to origin.");
  expect(ipc.pushBranch).toHaveBeenCalledExactlyOnceWith("th");
  expect(ipc.openPr).not.toHaveBeenCalled();
  fireEvent.change(screen.getByLabelText("Pull request title"), { target: { value: "Edited" } });
  fireEvent.change(screen.getByLabelText("Pull request description"), { target: { value: "Edited body" } });
  fireEvent.click(screen.getByRole("button", { name: "Open pull request" }));
  await screen.findByText("Opened pull request.");
  expect(ipc.openPr).toHaveBeenCalledExactlyOnceWith("th", "Edited", "Edited body");
  expect(ipc.openPullRequest).not.toHaveBeenCalled();
});

// Fails if the pull request URL is plain text (not a click target) or Copy does not reach the clipboard.
test("opened pull request URL opens on click and Copy writes it to the clipboard", async () => {
  const { ipc } = fakeIpc();
  const writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await vi.waitFor(() => expect((screen.getByLabelText("Pull request title") as HTMLInputElement).value).toBe("Subject"));
  fireEvent.click(screen.getByRole("button", { name: "Open pull request" }));
  const link = await screen.findByRole("button", { name: "https://github.com/o/r/pull/1" });
  expect(ipc.openPullRequest).not.toHaveBeenCalled();
  fireEvent.click(link);
  await vi.waitFor(() => expect(ipc.openPullRequest).toHaveBeenCalledExactlyOnceWith("th"));
  fireEvent.click(screen.getByRole("button", { name: "Copy" }));
  await screen.findByText("Copied");
  expect(writeText).toHaveBeenCalledExactlyOnceWith("https://github.com/o/r/pull/1");
});

// Fails if both hook notices render after a hook-changed commit.
test("a hook-changed commit shows one hook notice", async () => {
  const { ipc } = fakeIpc();
  ipc.stagedReview.mockResolvedValue({ branch: "feature", head: null, files: [{ status: "A", path: [97] }], stagedIdentity: [1] });
  ipc.commitStaged.mockResolvedValue({ branch: "feature", id: "def", hooksChanged: true });
  ipc.pendingPushReview.mockResolvedValue({ commit: "def", files: [{ status: "M", path: [97] }] });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("Branch: feature");
  fireEvent.change(screen.getByLabelText("Commit message"), { target: { value: "msg" } });
  fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
  await screen.findByText("A Git hook changed commit def. Review its files before pushing.");
  expect(screen.queryByText("A Git hook changed this commit. Review it before pushing.")).toBeNull();
});

// Fails if an icon-only button has no tooltip, or Changes/Ship lose their name when the label is hidden.
test.each(["Settings", "Add project", "New thread in proj", "Changes", "Ship"])("%s has a name and a matching tooltip", async (name) => {
  const { ipc } = fakeIpc();
  await openThread(ipc);
  const button = screen.getByRole("button", { name });
  expect(button.getAttribute("title")).toBe(name);
});

// Fails if Push is allowed while a hook-changed commit is unreviewed.
test("ship panel blocks push until the hook-changed commit is marked reviewed", async () => {
  const { ipc } = fakeIpc();
  ipc.pendingPushReview.mockResolvedValue({ commit: "def", files: [{ status: "M", path: [97] }] });
  await openThread(ipc);
  fireEvent.click(screen.getByRole("button", { name: "Ship" }));
  await screen.findByText("A Git hook changed commit def. Review its files before pushing.");
  expect((screen.getByRole("button", { name: "Push" }) as HTMLButtonElement).disabled).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Mark commit reviewed" }));
  await vi.waitFor(() => expect((screen.getByRole("button", { name: "Push" }) as HTMLButtonElement).disabled).toBe(false));
  expect(ipc.confirmPushReview).toHaveBeenCalledExactlyOnceWith("th", "def");
});

// Fails if the project is dropped without a confirm, or stays in the sidebar after the engine removed it.
test("removing a project asks first, lists what stays, then drops it from the sidebar", async () => {
  const { ipc } = fakeIpc({ thread: THREAD, turns: [], lastSeq: 0 });
  await openThread(ipc);
  pickMenu("Actions for proj", /Remove from Hearth/);
  await screen.findByText("Remove proj from Hearth?");
  expect(screen.getByText("/work/proj-wt")).toBeTruthy();
  expect(ipc.removeProject).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Remove from Hearth" }));
  await vi.waitFor(() => expect(ipc.removeProject).toHaveBeenCalledWith("p"));
  await vi.waitFor(() => expect(screen.queryByRole("button", { name: /Thread one/ })).toBeNull());
  expect(screen.queryByText("proj")).toBeNull();
});
