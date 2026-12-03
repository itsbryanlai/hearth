import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { App } from "../App";
import type { InstalledAgent, Ipc } from "../ipc/contract";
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

const claude: InstalledAgent = { id: "claude-code", label: "Claude Code", status: { kind: "ready" }, remembersApprovals: false, supportsProfiles: true };
const qwen: InstalledAgent = { id: "qwen-code", label: "Qwen Code", status: { kind: "ready" }, remembersApprovals: true, supportsProfiles: false };

function harness(overrides: Partial<Ipc> = {}, agents: InstalledAgent[] = [claude, qwen]) {
  const ipc: Ipc = { ...createMockIpc(), listAgents: async () => agents, worktreeInfo: async () => ({ isGit: false, base: null, reason: null }), ...overrides };
  const queue: (() => void)[] = [];
  const store = createAppStore(ipc, { raf: (cb) => void queue.push(cb) });
  render(<App store={store} />);
  return ipc;
}

// Fails if the typed profile is not what gets saved, or the engine's refusal text is swallowed.
test("Settings saves a new profile and shows the engine's refusal", async () => {
  const mock = createMockIpc();
  const saveAgentProfiles = vi.fn<Ipc["saveAgentProfiles"]>((agent, profiles, def) => mock.saveAgentProfiles(agent, profiles, def));
  harness({ agentProfiles: mock.agentProfiles, saveAgentProfiles });
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const section = await screen.findByRole("region", { name: "Claude Code profiles" });
  await within(section).findByRole("button", { name: "Add profile" });
  fireEvent.change(within(section).getByLabelText("New profile name"), { target: { value: "Work" } });
  fireEvent.change(within(section).getByLabelText("New profile folder"), { target: { value: "~/.claude-work" } });
  fireEvent.click(within(section).getByRole("button", { name: "Add profile" }));
  fireEvent.click(within(section).getByRole("radio", { name: "Make Work the default" }));
  fireEvent.click(within(section).getByRole("button", { name: "Save profiles" }));
  await waitFor(() => expect(saveAgentProfiles).toHaveBeenCalledTimes(2));
  expect(saveAgentProfiles.mock.calls[0]?.slice(0, 3)).toEqual(["claude-code", [{ id: "", label: "Work", configDir: "~/.claude-work" }], null]);
  const workId = (await mock.agentProfiles("claude-code")).profiles[0]!.id;
  expect(saveAgentProfiles.mock.calls[1]?.[2]).toBe(workId);

  saveAgentProfiles.mockRejectedValueOnce(new Error("Threads still use ~/.claude-work."));
  fireEvent.change(within(section).getByLabelText("Folder of Work"), { target: { value: "~/.other" } });
  fireEvent.click(within(section).getByRole("button", { name: "Save profiles" }));
  expect((await within(section).findByRole("alert")).textContent).toBe("Threads still use ~/.claude-work.");
});

// Fails if the Login picker leaks to an agent without supportsProfiles, or the chosen id is not sent.
test("New thread sends the chosen profile id and shows no Login picker for Qwen", async () => {
  const mock = createMockIpc();
  await mock.saveAgentProfiles("claude-code", [{ id: "", label: "Work", configDir: "~/.claude-work" }], null);
  const workId = (await mock.agentProfiles("claude-code")).profiles[0]!.id;
  const createThread = vi.fn<Ipc["createThread"]>((...args) => mock.createThread(...args));
  harness({ agentProfiles: mock.agentProfiles, createThread });
  const open = await screen.findByRole("button", { name: "New thread" });
  await vi.waitFor(() => expect(open).toHaveProperty("disabled", false));
  fireEvent.click(open);
  const login = await screen.findByRole("radiogroup", { name: "Login" });
  fireEvent.click(within(login).getByRole("radio", { name: "Work" }));
  fireEvent.click(await screen.findByRole("radio", { name: "Qwen Code" }));
  await waitFor(() => expect(screen.queryByRole("radiogroup", { name: "Login" })).toBeNull());
  fireEvent.click(screen.getByRole("radio", { name: "Claude Code" }));
  fireEvent.click(within(await screen.findByRole("radiogroup", { name: "Login" })).getByRole("radio", { name: "Work" }));
  const create = screen.getByRole("button", { name: "Create thread" });
  await vi.waitFor(() => expect(create).toHaveProperty("disabled", false));
  fireEvent.click(create);
  await waitFor(() => expect(createThread).toHaveBeenCalledTimes(1));
  expect(createThread.mock.calls[0]?.[4]).toBe(workId);
});

// Fails if the edited draft is not what is sent, or the header keeps the old label.
test("Switch profile sends the edited draft and the header shows the new label", async () => {
  const mock = createMockIpc();
  await mock.saveAgentProfiles("claude-code", [{ id: "", label: "Work", configDir: "~/.claude-work" }], null);
  const workId = (await mock.agentProfiles("claude-code")).profiles[0]!.id;
  const thread = { id: "th1", title: "Fix flaky auth test" };
  const startProfileSwitch = vi.fn<Ipc["startProfileSwitch"]>((...args) => mock.startProfileSwitch(...args));
  harness({ agentProfiles: mock.agentProfiles, draftProfileSwitch: mock.draftProfileSwitch, startProfileSwitch, listThreads: mock.listThreads });
  fireEvent.click(await screen.findByText(thread.title));
  fireEvent.click(await screen.findByRole("button", { name: /Model:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: /Switch profile/ }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.click(within(dialog).getByRole("radio", { name: "Work" }));
  const box = await within(dialog).findByLabelText("Hand-off message");
  await vi.waitFor(() => expect((box as HTMLTextAreaElement).value).not.toBe(""));
  fireEvent.change(box, { target: { value: "Continue please" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Continue as Work" }));
  await waitFor(() => expect(startProfileSwitch).toHaveBeenCalledWith(thread.id, workId, "Continue please"));
  expect(await screen.findByText("Profile: Work")).toBeTruthy();
});

// Fails if Switch profile opens with nothing chosen (empty draft, "Continue as …").
test("Switch profile opens with the first option chosen and its draft filled", async () => {
  const mock = createMockIpc();
  await mock.saveAgentProfiles("claude-code", [{ id: "", label: "Work", configDir: "~/.claude-work" }], null);
  harness({ agentProfiles: mock.agentProfiles, draftProfileSwitch: mock.draftProfileSwitch, listThreads: mock.listThreads });
  fireEvent.click(await screen.findByText("Fix flaky auth test"));
  fireEvent.click(await screen.findByRole("button", { name: /Model:/ }));
  fireEvent.click(await screen.findByRole("menuitem", { name: /Switch profile/ }));
  const dialog = await screen.findByRole("dialog");
  const first = await within(dialog).findByRole("radio", { name: /./ });
  await vi.waitFor(() => expect(first.getAttribute("aria-checked")).toBe("true"));
  const box = within(dialog).getByLabelText("Hand-off message") as HTMLTextAreaElement;
  await vi.waitFor(() => expect(box.value).not.toBe(""));
});
