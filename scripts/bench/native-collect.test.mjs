import assert from "node:assert/strict";
import test from "node:test";
import { vsyncFpsP5 } from "./native-collect.mjs";

const run = (n, at) => Array.from({ length: n }, (_, i) => at(i));

// Fails if the interval rounding is removed (jitter would score 55 fps) or if a skipped refresh
// every 10th frame is not counted (it would score 60).
test("vsync fps ignores jitter within a refresh and counts skipped refreshes", () => {
  const cases = [
    ["jitter only", run(300, (i) => (i % 10 === 0 ? 18 : 16.7)), (v) => assert.ok(v >= 58, String(v))],
    ["skipped refresh every 10th frame", run(300, (i) => (i % 10 === 0 ? 33.4 : 16.7)), (v) => assert.ok(v < 58, String(v))],
  ];
  for (const [, intervals, expect] of cases) expect(vsyncFpsP5(intervals));
});
