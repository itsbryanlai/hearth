import assert from "node:assert/strict";
import test from "node:test";
import { check } from "./check.mjs";

const baseline = { m: { unit: "ms", median: 100, p95: 120, budget: 150 } };
const run = (median, p95) => check({ m: { metric: "m", median, p95 } }, baseline);

// Fails if a value above its budget is let through.
test("over budget fails", () => {
  assert.equal(run(151, 120).failed, true);
});

// Fails if a median >10% worse than baseline is let through, a p95-only regression fails the
// build (runner tail noise), or a p95 budget stops being checked.
test("regression is judged on the median only; a p95 budget still applies", () => {
  assert.equal(run(115, 120).failed, true);
  assert.equal(run(100, 140).failed, false);
  const p95 = { m: { ...baseline.m, budget_stat: "p95", budget: 130 } };
  assert.equal(check({ m: { metric: "m", median: 100, p95: 131 } }, p95).failed, true);
});

// Fails if noise inside the tolerance, or a missing metric, is judged wrongly.
test("within tolerance passes and a missing metric fails", () => {
  assert.equal(run(109, 130).failed, false);
  assert.equal(check({}, baseline).failed, true);
});

// Fails if a budget-only metric (tolerance null) is compared with the baseline, or its budget is ignored.
test("tolerance null checks the budget only", () => {
  const only = { m: { ...baseline.m, tolerance: null } };
  const at = (median) => check({ m: { metric: "m", median, p95: 999 } }, only).failed;
  assert.equal(at(149), false);
  assert.equal(at(151), true);
});

// Fails if a report-only metric (over budget, or missing) can break the build.
test("report_only rows are printed and never fail", () => {
  const only = { m: { ...baseline.m, report_only: true } };
  const over = check({ m: { metric: "m", median: 999, p95: 999 } }, only);
  assert.equal(over.failed, false);
  assert.equal(over.rows[0].status, "report");
  assert.equal(check({}, only).failed, false);
});

// Fails if budget_ci is used off CI or ignored on CI, or a floor budget (higher is better) is read as a ceiling.
test("budget_ci applies only on CI, and higher_is_better makes the budget a floor", () => {
  const ci = { m: { ...baseline.m, budget: 150, budget_ci: 250, tolerance: null } };
  const at = (median, env) => check({ m: { metric: "m", median, p95: 0 } }, ci, env).failed;
  assert.equal(at(200, {}), true);
  assert.equal(at(200, { CI: "true" }), false);
  assert.equal(at(251, { CI: "true" }), true);
  const fps = { m: { unit: "fps", median: 60, p95: 60, budget: 58, higher_is_better: true, tolerance: null } };
  const fpsAt = (median) => check({ m: { metric: "m", median, p95: 0 } }, fps).failed;
  assert.equal(fpsAt(59), false);
  assert.equal(fpsAt(40), true);
});
