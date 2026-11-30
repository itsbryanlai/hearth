/* Sample data for the prototype. Names mirror Hearth's real model: projects, threads, turns, blocks, approvals.
   Figures and code below are illustrative, not real usage. */
(function () {
  const agents = [
    { id: "claude", label: "Claude Code", glyph: "C", remembersApprovals: true, models: [
      { id: "opus", label: "Opus" }, { id: "sonnet", label: "Sonnet" }, { id: "haiku", label: "Haiku" } ] },
    { id: "qwen", label: "Qwen Code", glyph: "Q", remembersApprovals: false, models: [
      { id: "qwen3-coder", label: "Qwen3 Coder" }, { id: "qwen3-coder-flash", label: "Qwen3 Coder Flash" } ] },
  ];

  const projects = [
    { id: "api", name: "api", path: "~/code/api", base: "main", open: true },
    { id: "web", name: "web", path: "~/code/web", base: "main", open: true },
  ];

  const apiblocks = [
    { id: "b1", kind: "user", text: "The auth session test fails about one run in ten on CI. Find out why and fix it without adding sleeps.", replyModel: "Opus" },
    { id: "b2", kind: "reasoning", text: "The test waits 60ms of real time for a 50ms TTL. Under load the timer can fire late or early relative to Date.now(), so the assertion races the clock. The fix is to inject a clock instead of relying on wall time." },
    { id: "b3", kind: "tool", title: "Read src/auth/session.ts", status: "done", output: "export class SessionStore {\n  constructor(private opts: { ttlMs: number }) {}\n  get(id) { … Date.now() - s.createdAt > this.opts.ttlMs … }\n}" },
    { id: "b4", kind: "text", text: "Found it. `SessionStore` reads `Date.now()` directly, and the test sleeps for real time, so the expiry check races the timer. I'll add a small `Clock` interface, default it to the system clock, and let the test drive time by hand." },
    { id: "b5", kind: "fileEdit", editKind: "create", path: "src/auth/clock.ts" },
    { id: "b6", kind: "fileEdit", editKind: "edit", path: "src/auth/session.ts" },
    { id: "b7", kind: "fileEdit", editKind: "edit", path: "src/auth/session.test.ts" },
    { id: "b8", kind: "command", command: "pnpm --filter api test src/auth", exitCode: 0 },
    { id: "b9", kind: "text", text: "The expiry test now advances a fake clock instead of sleeping, and the auth suite passes. I ran it 200 times in a loop locally with no failures." },
    { id: "b10", kind: "user", text: "Good. Run the whole api suite once before I commit." },
    { id: "b11", kind: "approval", request: { id: "ap1", tool: "Bash", title: "Run the full api test suite", detail: "pnpm --filter api test" } },
  ];

  const threads = [
    { id: "t1", project: "api", title: "Fix flaky auth test", agent: "claude", model: "opus", branch: "hearth/fix-flaky-auth", base: "main", status: "approval", archived: false, blocks: apiblocks, stat: { a: 42, d: 7 } },
    { id: "t1c", project: "api", parent: "t1", title: "Review the clock change", agent: "qwen", model: "qwen3-coder", branch: "hearth/fix-flaky-auth", base: "main", status: "idle", archived: false, stat: { a: 0, d: 0 }, blocks: [
      { id: "c1", kind: "user", text: "Hand-off from Claude Code. Goal: fix the flaky auth test without sleeps. Latest ask: review the new Clock interface for API consistency.", replyModel: "Qwen3 Coder" },
      { id: "c2", kind: "text", text: "`Clock` has one method, `now()`, which matches how `SessionStore` uses it. `fakeClock().advance()` is test-only, which is the right place for it." } ] },
    { id: "t2", project: "api", title: "Add rate limiting middleware", agent: "qwen", model: "qwen3-coder", branch: null, base: "main", status: "idle", archived: false, stat: { a: 0, d: 0 }, blocks: [
      { id: "d1", kind: "user", text: "Add a token-bucket rate limiter to the public routes. 60 requests per minute per API key." },
      { id: "d2", kind: "tool", title: "Search routes/", status: "failed", output: "rg: routes/: No such file or directory" },
      { id: "d3", kind: "error", message: "Qwen Code exited before finishing this turn (exit 1). Your message is kept; send it again to retry." } ] },
    { id: "t3", project: "api", title: "Bump TypeScript to 5.9", agent: "claude", model: "sonnet", branch: "hearth/bump-ts", base: "main", status: "idle", archived: true, stat: { a: 3, d: 3 }, blocks: [
      { id: "e1", kind: "user", text: "Bump TypeScript to 5.9 and fix whatever breaks." },
      { id: "e2", kind: "text", text: "Done. Three type annotations needed tightening; the build and tests pass." } ] },
    { id: "t4", project: "web", title: "Migrate nav to server components", agent: "claude", model: "sonnet", branch: "hearth/server-nav", base: "main", status: "idle", archived: false, stat: { a: 0, d: 0 }, blocks: [
      { id: "f1", kind: "user", text: "Move the top nav to a server component. Keep the mobile menu client-side." } ] },
  ];

  /* Diff rows: [kind, text]; line numbers are derived. kind: c context, a add, d delete. */
  const D = (header, o, n, rows) => ({ header, o, n, rows });
  const files = {
    test: { path: "src/auth/session.test.ts", status: "M", hunks: [ D("@@ -1,12 +1,13 @@", 1, 1, [
      ["c", 'import { describe, expect, it } from "vitest";'], ["c", 'import { SessionStore } from "./session";'], ["a", 'import { fakeClock } from "./clock";'], ["c", ""],
      ["c", 'describe("SessionStore", () => {'],
      ["d", '  it("expires a session after the ttl", async () => {'], ["d", "    const store = new SessionStore({ ttlMs: 50 });"], ["d", '    const id = store.create("u_1");'], ["d", "    await new Promise((r) => setTimeout(r, 60));"],
      ["a", '  it("expires a session after the ttl", () => {'], ["a", "    const clock = fakeClock();"], ["a", "    const store = new SessionStore({ ttlMs: 50, clock });"], ["a", '    const id = store.create("u_1");'], ["a", "    clock.advance(51);"],
      ["c", "    expect(store.get(id)).toBeUndefined();"], ["c", "  });"], ["c", "});"] ]) ] },
    clock: { path: "src/auth/clock.ts", status: "A", hunks: [ D("@@ -0,0 +1,14 @@", 0, 1, [
      ["a", "export interface Clock {"], ["a", "  now(): number;"], ["a", "}"], ["a", ""],
      ["a", "export const systemClock: Clock = { now: () => Date.now() };"], ["a", ""],
      ["a", "/** Test clock: time only moves when you say so. */"], ["a", "export function fakeClock(start = 0) {"], ["a", "  let t = start;"],
      ["a", "  return { now: () => t, advance: (ms: number) => { t += ms; } };"], ["a", "}"] ]) ] },
    session: { path: "src/auth/session.ts", status: "M", hunks: [ D("@@ -1,16 +1,19 @@ export class SessionStore", 1, 1, [
      ["c", 'import type { Session } from "./types";'], ["a", 'import { systemClock, type Clock } from "./clock";'], ["c", ""],
      ["c", "export class SessionStore {"], ["c", "  private sessions = new Map<string, Session>();"],
      ["d", "  constructor(private opts: { ttlMs: number }) {}"],
      ["a", "  private clock: Clock;"], ["a", "  constructor(private opts: { ttlMs: number; clock?: Clock }) {"], ["a", "    this.clock = opts.clock ?? systemClock;"], ["a", "  }"],
      ["c", ""], ["c", "  create(userId: string) {"], ["c", "    const id = crypto.randomUUID();"],
      ["d", "    this.sessions.set(id, { userId, createdAt: Date.now() });"], ["a", "    this.sessions.set(id, { userId, createdAt: this.clock.now() });"],
      ["c", "    return id;"], ["c", "  }"], ["c", ""], ["c", "  get(id: string) {"], ["c", "    const s = this.sessions.get(id);"],
      ["d", "    if (s && Date.now() - s.createdAt > this.opts.ttlMs) return undefined;"], ["a", "    if (s && this.clock.now() - s.createdAt > this.opts.ttlMs) return undefined;"],
      ["c", "    return s;"], ["c", "  }"], ["c", "}"] ]) ] },
  };
  const turns = [
    { id: "turn1", label: "Turn 1 · Reproduce the flake", available: true, files: ["test"] },
    { id: "turn2", label: "Turn 2 · Inject a clock", available: true, files: ["clock", "session"] },
    { id: "turn3", label: "Turn 3 · Full suite", available: false, files: [] },
  ];
  const worktreeFiles = ["session", "clock", "test"];

  const usage = [
    { agent: "Claude Code", model: "Opus", turns: 31, input: 412000, output: 58000, cacheRead: 2310000, cacheWrite: 190000 },
    { agent: "Claude Code", model: "Sonnet", turns: 54, input: 640000, output: 91000, cacheRead: 3900000, cacheWrite: 260000 },
    { agent: "Qwen Code", model: "Qwen3 Coder", turns: 17, input: 150000, output: 36000, cacheRead: 0, cacheWrite: 0 },
  ];

  window.HD = { agents, projects, threads, files, turns, worktreeFiles, usage };
})();
