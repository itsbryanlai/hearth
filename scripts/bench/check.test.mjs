import assert from "node:assert/strict";
import test from "node:test";
import { check } from "./check.mjs";

const baseline = { m: { unit: "ms", median: 100, p95: 120, budget: 150 } };
const run = (median, p95) => check({ m: { metric: "m", median, p95 } }, baseline);

// Fails if a value above its budget is let through.
test("over budget fails", () => {
  assert.equal(run(151, 120).failed, true);
});

// Fails if a result more than 10% slower than the baseline (but inside budget) is let through.
test("regression beyond tolerance fails", () => {
  assert.equal(run(100, 133).failed, true);
});

// Fails if noise inside the tolerance, or a missing metric, is judged wrongly.
test("within tolerance passes and a missing metric fails", () => {
  assert.equal(run(109, 130).failed, false);
  assert.equal(check({}, baseline).failed, true);
});
