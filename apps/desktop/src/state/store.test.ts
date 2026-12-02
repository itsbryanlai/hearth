import { expect, test, vi } from "vitest";
import { createMockIpc } from "../ipc/mock";
import { createAppStore } from "./store";

test("fails if a repeated openChangesAt for the same file does not produce a new request", () => {
  const store = createAppStore(createMockIpc());
  store.getState().openChangesAt("th", 2, "a.ts");
  const first = store.getState().changesRequest;
  store.getState().openChangesAt("th", 2, "a.ts");
  const second = store.getState().changesRequest;
  expect(first).toMatchObject({ threadId: "th", turnIndex: 2, path: "a.ts" });
  expect(second?.seq).toBeGreaterThan(first?.seq ?? 0);
});

// Fails if saving profiles leaves a thread's cached profile (header "Profile: Work") stale.
test("saving profiles refreshes a thread's profile from the engine without a reload", async () => {
  const mock = createMockIpc();
  await mock.saveAgentProfiles("claude-code", [{ id: "", label: "Work", configDir: "~/.claude-work" }], null);
  const work = (await mock.agentProfiles("claude-code")).profiles[0]!;
  let removed = false;
  const listThreads: typeof mock.listThreads = async (projectId) =>
    (await mock.listThreads(projectId)).map((t) => ({ ...t, profile: { id: work.id, label: removed ? "Removed profile" : "Work", removed } }));
  const store = createAppStore({ ...mock, listThreads });
  await store.getState().init();
  const all = () => Object.values(store.getState().threads).flat();
  await vi.waitFor(() => expect(all().length).toBeGreaterThan(0));
  removed = true;
  await store.getState().saveAgentProfiles("claude-code", [], null);
  expect(all().every((t) => t.profile?.removed === true && t.profile.label === "Removed profile")).toBe(true);
});
