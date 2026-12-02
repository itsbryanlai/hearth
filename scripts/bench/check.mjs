#!/usr/bin/env node
// Compares benchmark results with budgets and a stored baseline.
//   node scripts/bench/check.mjs <results.jsonl> <baseline.json>
// Prints a markdown table; exits 1 if any metric is over its budget, more than its tolerance
// (default 10%) worse than the baseline in median, or missing from the results. p95 is printed,
// never a regression reason (shared-runner tail noise); a budget with budget_stat "p95" still checks p95.
//
// Baseline shape: { "<metric>": { unit, median, p95, budget, budget_stat?, budget_ci?, tolerance?,
//                                  higher_is_better?, report_only?, runner? } }
// `budget_stat` is the statistic the budget limits ("median" by default). `budget_ci` replaces
// `budget` when the CI environment variable is set. `higher_is_better` makes the budget a floor.
// `report_only` rows are printed and never fail (not even when the result is missing).
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export function parseResults(text) {
  const out = {};
  for (const line of text.split("\n")) {
    if (line.trim()) {
      const row = JSON.parse(line);
      out[row.metric] = row;
    }
  }
  return out;
}

export function check(results, baseline, env = {}) {
  const rows = [];
  for (const [metric, base] of Object.entries(baseline)) {
    const now = results[metric];
    if (!now) {
      rows.push(
        base.report_only
          ? { metric, unit: base.unit, status: "report", note: "no result" }
          : { metric, status: "FAIL", note: "no result" },
      );
      continue;
    }
    const budgetOnly = base.tolerance === null;
    const tol = base.tolerance ?? 0.1;
    const stat = base.budget_stat ?? "median";
    const budget = env.CI && base.budget_ci != null ? base.budget_ci : base.budget;
    const reasons = [];
    const over = base.higher_is_better ? now[stat] < budget : now[stat] > budget;
    if (over) reasons.push(`${stat} ${base.higher_is_better ? "under" : "over"} budget`);
    if (!budgetOnly) {
      const worse = base.higher_is_better
        ? now.median < base.median * (1 - tol)
        : now.median > base.median * (1 + tol);
      if (worse) reasons.push(`median regressed over ${tol * 100}%`);
    }
    rows.push({
      metric,
      unit: base.unit,
      budget: `${budget} (${stat})`,
      baseline: `${base.median} / ${base.p95}`,
      now: `${now.median} / ${now.p95}`,
      delta: `${pct(now.median, base.median)} / ${pct(now.p95, base.p95)}`,
      status: reasons.length ? (base.report_only ? "report" : "FAIL") : "ok",
      note: reasons.join("; "),
    });
  }
  return { rows, failed: rows.some((r) => r.status === "FAIL") };
}

function pct(now, base) {
  if (!base) return "n/a";
  const d = ((now - base) / base) * 100;
  return `${d >= 0 ? "+" : ""}${d.toFixed(1)}%`;
}

export function table(rows) {
  const head = "| metric | unit | budget | baseline (median / p95) | now (median / p95) | delta | status |";
  const sep = "|---|---|---|---|---|---|---|";
  const body = rows.map(
    (r) =>
      `| ${r.metric} | ${r.unit ?? ""} | ${r.budget ?? ""} | ${r.baseline ?? ""} | ${r.now ?? ""} | ${r.delta ?? ""} | ${r.status}${r.note ? ` (${r.note})` : ""} |`,
  );
  return [head, sep, ...body].join("\n");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [resultsPath, baselinePath] = process.argv.slice(2);
  if (!resultsPath || !baselinePath) {
    console.error("usage: check.mjs <results.jsonl> <baseline.json>");
    process.exit(2);
  }
  const { rows, failed } = check(
    parseResults(readFileSync(resultsPath, "utf8")),
    JSON.parse(readFileSync(baselinePath, "utf8")),
    process.env,
  );
  console.log(table(rows));
  process.exit(failed ? 1 : 0);
}
