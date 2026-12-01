#!/usr/bin/env node
// Turns the native run's raw samples into result lines for check.mjs (same line format as the
// Rust benches).
//   node scripts/bench/native-collect.mjs <core.jsonl> <extended.json> > native.jsonl
// core.jsonl: one object per measured launch { cold_ms, open_thread_ms, diff_ms }.
// extended.json: { done: <the probe's final result>, footprint_mb: [3 samples], rss_mb: [3 samples] }.
import { readFileSync } from "node:fs";

const rank = (sorted, q) => sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(q * sorted.length) - 1))];
const round3 = (x) => Math.round(x * 1000) / 1000;

export function line(metric, unit, samples) {
  const sorted = samples.slice().sort((a, b) => a - b);
  return { metric, unit, median: round3(rank(sorted, 0.5)), p95: round3(rank(sorted, 0.95)), runs: samples.length };
}

// fps of the slowest 5% of frames, with each interval rounded to a whole number of refresh periods
// (the median interval): callback jitter inside a refresh counts as on time, a skipped refresh
// counts as the frames it took.
export function vsyncFpsP5(intervals) {
  const sorted = intervals.slice().sort((a, b) => a - b);
  const median = rank(sorted, 0.5);
  const binned = intervals.map((i) => Math.max(1, Math.round(i / median)) * median).sort((a, b) => a - b);
  return 1000 / rank(binned, 0.95);
}

export function collect(core, extended) {
  const col = (key) => core.map((r) => r[key]);
  const { done, footprint_mb, rss_mb } = extended;
  return [
    line("native.cold_start_ms", "ms", col("cold_ms")),
    line("native.open_thread_2000_turns_ms", "ms", col("open_thread_ms")),
    line("native.diff_render_5000_lines_ms", "ms", col("diff_ms")),
    line("native.idle_memory_5_threads_mb", "MB", footprint_mb),
    line("native.idle_memory_rss_mb", "MB", rss_mb),
    line("native.scroll_2000_turns_fps_p5_vsync", "fps", [vsyncFpsP5(done.scroll.intervals)]),
    line("native.scroll_frames_late", "frames", [done.scroll.late]),
    line("native.scroll_raw_fps_p5", "fps", [done.scroll.fps_p5]),
    line("native.stream_frames_late", "frames", [done.stream.late]),
    line("native.keystroke_to_frame_ms", "ms", [done.key.median_ms, done.key.p95_ms]),
  ];
}

if (process.argv[1] && import.meta.url === new URL(`file://${process.argv[1]}`).href) {
  const [corePath, extPath] = process.argv.slice(2);
  const core = readFileSync(corePath, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
  const extended = JSON.parse(readFileSync(extPath, "utf8"));
  for (const row of collect(core, extended)) console.log(JSON.stringify(row));
}
