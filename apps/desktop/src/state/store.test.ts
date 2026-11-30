import { expect, test } from "vitest";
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
