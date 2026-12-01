import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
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

function harness(overrides: Partial<Ipc>) {
  const ipc: Ipc = { ...createMockIpc(), ...overrides };
  const queue: (() => void)[] = [];
  const store = createAppStore(ipc, { raf: (cb) => void queue.push(cb) });
  render(<App store={store} />);
  return { flush: () => act(() => queue.splice(0).forEach((cb) => cb())) };
}

async function openSettings() {
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
}

// Fails if Save is possible before the report was shown, or does not save and show the written path.
test("Settings shows the previewed report before Save writes it", async () => {
  const diagnosticsSave = vi.fn<Ipc["diagnosticsSave"]>(async () => "/data/exports/hearth-diagnostics-1.txt");
  harness({ diagnosticsPreview: async () => "Hearth diagnostics\nProjects: 2", diagnosticsSave });
  await openSettings();
  const save = screen.getByRole("button", { name: "Save" });
  expect(save).toHaveProperty("disabled", true);
  fireEvent.click(screen.getByRole("button", { name: "Preview" }));
  const box = await screen.findByLabelText("Diagnostics report");
  expect(box.textContent).toBe("Hearth diagnostics\nProjects: 2");
  expect(diagnosticsSave).not.toHaveBeenCalled();
  fireEvent.click(save);
  expect(await screen.findByText("Saved to /data/exports/hearth-diagnostics-1.txt")).toBeTruthy();
  expect(diagnosticsSave).toHaveBeenCalledTimes(1);
});

// Fails if delete runs without the confirm click, or the confirm view hides what stays.
test("Delete all lists the worktrees that stay and waits for Delete and quit", async () => {
  const deleteAllData = vi.fn<Ipc["deleteAllData"]>(async () => {});
  harness({
    dataSummary: async () => ({
      dataDir: "/Users/me/Library/Application Support/hearth",
      sizeBytes: 3 * 1024 * 1024,
      projects: ["/work/demo"],
      worktrees: ["/work/.hearth-worktrees/demo/fix"],
    }),
    deleteAllData,
  });
  await openSettings();
  fireEvent.click(screen.getByRole("button", { name: "Delete all Hearth data…" }));
  expect(await screen.findByText("/work/.hearth-worktrees/demo/fix")).toBeTruthy();
  expect(screen.getByText("/work/demo")).toBeTruthy();
  expect(screen.getByText("/Users/me/Library/Application Support/hearth")).toBeTruthy();
  expect(deleteAllData).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Delete and quit" }));
  await vi.waitFor(() => expect(deleteAllData).toHaveBeenCalledTimes(1));
});
