import type { AgentEvent, ApprovalDecision } from "@hearth/protocol";
import type {
  AgentProfiles,
  DiffFile,
  DiffRow,
  FileDiff,
  Ipc,
  ModelChoice,
  Project,
  PushReview,
  StagedReview,
  ThreadEventPayload,
  ThreadSnapshot,
  ThreadSummary,
  TurnSnapshot,
} from "./contract";

type Options = {
  /** Runs `step` later. Default: a short real timer; tests pass a manual queue. */
  schedule?: (step: () => void) => void;
  /** Seeds a fuller demo (agents, profiles, a git project, a worktree thread, diffs, ship, usage) for the browser preview and UI checks. */
  demo?: boolean;
};

const REPLY =
  "The flaky test races the token refresh against the session clock. " +
  "I moved the refresh behind the same lock the clock uses and added a regression test that " +
  "advances time by one second between the two calls. The suite now passes ten runs in a row.";

function words(text: string): string[] {
  return text.match(/\S+\s*/g) ?? [];
}

/** Events before the approval, then (after it) the events that follow. */
function scriptedTurn(): { before: AgentEvent[]; after: (d: ApprovalDecision) => AgentEvent[] } {
  const before: AgentEvent[] = [
    ...words("Looking at how the refresh path is called before changing anything.").map(
      (text): AgentEvent => ({ kind: "reasoning.delta", text }),
    ),
    {
      kind: "tool.start",
      toolCallId: "t1",
      tool: "Read",
      toolKind: "read",
      title: "Read src/auth/session.rs",
    },
    { kind: "tool.output", toolCallId: "t1", text: "pub fn refresh(&mut self) {\n" },
    { kind: "tool.output", toolCallId: "t1", text: "    self.token = self.mint();\n}\n" },
    { kind: "tool.end", toolCallId: "t1", status: "completed" },
    { kind: "file.edit", toolCallId: "t2", path: "src/auth/session.rs", editKind: "modify" },
    {
      kind: "approval.request",
      request: {
        id: "a1",
        tool: "Bash",
        title: "Run the auth tests",
        detail: "cargo test -p auth session",
        options: [
          { optionId: "allow", label: "Allow", kind: "allowOnce" },
          { optionId: "reject", label: "Reject", kind: "rejectOnce" },
        ],
      },
    },
  ];
  const after = (decision: ApprovalDecision): AgentEvent[] => [
    ...(decision === "deny"
      ? ([{ kind: "error", message: "Command was denied; not running the tests." }] as AgentEvent[])
      : ([
          { kind: "command.run", toolCallId: "t3", command: "cargo test -p auth session", exitCode: 0 },
        ] as AgentEvent[])),
    ...words(REPLY).map((text): AgentEvent => ({ kind: "text.delta", text })),
    { kind: "usage", usage: { inputTokens: 1200, outputTokens: 180 } },
    { kind: "turn.end", stopReason: "endTurn" },
  ];
  return { before, after };
}

/** In-memory backend for `pnpm dev` in a browser and for tests. */
export function createMockIpc(options: Options = {}): Ipc {
  const schedule = options.schedule ?? ((step) => void setTimeout(step, 15));
  // The demo seeds th1-th3; its new ids start past them so a created thread never opens a seeded one.
  let nextId = options.demo ? 100 : 1;
  const id = (prefix: string) => `${prefix}${nextId++}`;

  const projects: Project[] = [{ id: "p1", name: "demo", path: "/work/demo" }];
  const threads: ThreadSummary[] = [
    { id: "th1", projectId: "p1", title: "Fix flaky auth test", agent: "claude-code", model: "opus", branch: null, archived: false },
    { id: "th2", projectId: "p1", title: "Add retry to the sync job", agent: "qwen-code", model: "qwen3-coder", branch: null, archived: false },
  ];
  const selections = new Map<string, string>();
  const profileStore = new Map<string, AgentProfiles>();
  const lastProfile = new Map<string, string>();
  const turns = new Map<string, TurnSnapshot[]>([
    [
      "th1",
      [
        {
          turnId: "turn0",
          agent: "claude-code",
          model: "opus",
          input: { kind: "text", text: "The auth test fails about one run in five. Can you find out why?" },
          events: [
            { kind: "text.delta", text: "It is a timing race in the session refresh." },
            { kind: "turn.end", stopReason: "endTurn" },
          ],
          approvals: [],
        },
      ],
    ],
  ]);
  const listeners = new Set<(p: ThreadEventPayload) => void>();
  const seqs = new Map<string, number>();
  const running = new Map<string, { cancelled: boolean; resume?: (d: ApprovalDecision) => void }>();

  function emit(threadId: string, turnId: string, event: AgentEvent) {
    const seq = (seqs.get(threadId) ?? 0) + 1;
    seqs.set(threadId, seq);
    const turn = turns.get(threadId)?.find((t) => t.turnId === turnId);
    turn?.events.push(event);
    const model = turn?.events.length === 1 ? turn.model : undefined;
    for (const l of listeners) l({ threadId, turnId, seq, model, event });
  }

  function play(threadId: string, turnId: string, queue: AgentEvent[], done: () => void) {
    const run = running.get(threadId);
    const step = () => {
      if (!run || run.cancelled) return;
      const event = queue.shift();
      if (!event) return done();
      emit(threadId, turnId, event);
      if (event.kind === "approval.request") return; // wait for the answer
      if (event.kind === "turn.end") return void running.delete(threadId);
      schedule(step);
    };
    schedule(step);
  }

  function choicesFor(thread: ThreadSummary): ModelChoice[] {
    const models = thread.agent === "claude-code" ? ["opus", "sonnet"] : ["qwen3-coder", "qwen3"];
    return models.map((id) => ({ id, label: id, resolvedId: null }));
  }

  const ipc: Ipc = {
    async listAgents() {
      return [{ id: "qwen-code", label: "Qwen Code", status: { kind: "ready" }, remembersApprovals: true, supportsProfiles: false }];
    },
    usageSummary: async () => [],
    diagnosticsPreview: async () => "Hearth diagnostics\nProjects: 1\n",
    diagnosticsSave: async () => "/demo/exports/hearth-diagnostics.txt",
    dataSummary: async () => ({ dataDir: "/demo/data", sizeBytes: 4096, projects: projects.map((p) => p.path), worktrees: [] }),
    deleteAllData: async () => {},
    listProjects: async () => [...projects],
    async addProject(path) {
      const name = path.split("/").filter(Boolean).pop() ?? path;
      const project = { id: id("p"), name, path };
      projects.push(project);
      return project;
    },
    projectRemovalSummary: async (projectId) => {
      const project = projects.find((p) => p.id === projectId);
      if (!project) throw new Error("unknown project");
      const own = threads.filter((t) => t.projectId === projectId);
      return { name: project.name, path: project.path, threadCount: own.length, worktrees: [] };
    },
    async removeProject(projectId) {
      if (threads.some((t) => t.projectId === projectId && running.has(t.id))) throw new Error("Stop the running thread first.");
      for (let i = threads.length - 1; i >= 0; i--) if (threads[i]?.projectId === projectId) threads.splice(i, 1);
      const at = projects.findIndex((p) => p.id === projectId);
      if (at >= 0) projects.splice(at, 1);
    },
    listThreads: async (projectId) => threads.filter((t) => t.projectId === projectId),
    worktreeInfo: async () => ({ isGit: false, base: null, reason: null }),
    cleanupState: async () => null,
    removeThreadWorktree: async () => { throw new Error("This thread has no worktree."); },
    deleteThreadBranch: async () => { throw new Error("This thread has no worktree."); },
    async createThread(projectId, agent, _base, _parent, profileId) {
      const saved = profileStore.get(agent);
      const chosen =
        profileId === undefined || profileId === null
          ? (lastProfile.get(`${projectId}:${agent}`) ?? saved?.defaultProfile ?? "")
          : profileId;
      const found = saved?.profiles.find((p) => p.id === chosen);
      if (chosen !== "" && !found) throw new Error("That profile no longer exists.");
      const thread: ThreadSummary = {
        id: id("th"),
        projectId,
        title: "New thread",
        agent,
        model: agent === "qwen-code" ? "qwen3-coder" : "opus",
        branch: null,
        archived: false,
        profile: found ? { id: found.id, label: found.label, removed: false } : null,
      };
      if (saved) lastProfile.set(`${projectId}:${agent}`, chosen);
      threads.push(thread);
      return thread;
    },
    async loadThread(threadId): Promise<ThreadSnapshot> {
      const thread = threads.find((t) => t.id === threadId);
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      return {
        thread,
        turns: (turns.get(threadId) ?? []).map((t) => ({ ...t, events: [...t.events] })),
        lastSeq: seqs.get(threadId) ?? 0,
      };
    },
    reviewTurns: async (threadId) => (turns.get(threadId) ?? []).map((t) => ({ turnId: t.turnId, label: t.input.kind === "text" ? t.input.text : "Turn", available: false })),
    startWorktreeReview: async () => "mock-review",
    worktreeDiffStat: async (threadId) => (threads.find((t) => t.id === threadId)?.branch != null ? { files: 3, added: 42, deleted: 7 } : null),
    worktreeDiffFiles: async () => null,
    worktreeDiffFile: async () => null,
    releaseWorktreeReview: async () => {},
    turnDiffFiles: async () => null,
    turnDiffFile: async () => null,
    async archiveThread(threadId) {
      const index = threads.findIndex((t) => t.id === threadId);
      const thread = threads[index];
      if (!thread || running.has(threadId)) throw new Error("Thread unavailable.");
      const updated = { ...thread, archived: true };
      threads[index] = updated;
      return updated;
    },
    async restoreThread(threadId) {
      const index = threads.findIndex((t) => t.id === threadId);
      const thread = threads[index];
      if (!thread || running.has(threadId)) throw new Error("Thread unavailable.");
      const updated = { ...thread, archived: false };
      threads[index] = updated;
      return updated;
    },
    async listThreadModels(threadId) {
      const thread = threads.find((t) => t.id === threadId);
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      return { choices: choicesFor(thread), selected: selections.get(threadId) ?? null, current: thread.model };
    },
    async stagedReview() {
      return { branch: "demo", head: null, files: [], stagedIdentity: [] };
    },
    async commitStaged() {
      throw new Error("No staged files to commit.");
    },
    async pendingPushReview() {
      return null;
    },
    async confirmPushReview() {},
    async pushBranch() {
      throw new Error("The demo has no remote to push to.");
    },
    async prDraft() {
      return { title: "", body: "" };
    },
    async draftCommitMessage() {
      await Promise.resolve();
      return { title: "chore: demo commit message", body: "A canned draft; the demo has no agent." };
    },
    async draftPullRequest() {
      await Promise.resolve();
      return { title: "chore: demo pull request", body: "A canned draft; the demo has no agent." };
    },
    async cancelShipDraft() {},
    async openPr() {
      throw new Error("The demo cannot open a pull request.");
    },
    async openPullRequest() {},
    async chooseFolder() {
      return null;
    },
    async setThreadModel(threadId, modelId) {
      const index = threads.findIndex((t) => t.id === threadId);
      const thread = threads[index];
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      if (running.has(threadId)) throw new Error("Wait for the current turn to finish.");
      if (!choicesFor(thread).some((choice) => choice.id === modelId)) throw new Error("This model is no longer available.");
      const updated = { ...thread, model: modelId };
      threads[index] = updated;
      selections.set(threadId, modelId);
      return updated;
    },
    async agentProfiles(agent) {
      return profileStore.get(agent) ?? { profiles: [], defaultProfile: null };
    },
    async saveAgentProfiles(agent, profiles, defaultProfile) {
      const labels = new Set<string>();
      const rows = profiles.map((p) => {
        const label = p.label.trim();
        if (!label) throw new Error("Enter a name for the profile.");
        if (labels.has(label.toLowerCase())) throw new Error(`Another profile is already named ${label}.`);
        labels.add(label.toLowerCase());
        if (!p.configDir.startsWith("/") && !p.configDir.startsWith("~/")) throw new Error("The folder must be a full path, starting with / or ~/.");
        return { id: p.id || id("prof"), label, configDir: p.configDir };
      });
      if (defaultProfile && !rows.some((p) => p.id === defaultProfile)) throw new Error("The default profile is not in the list.");
      const saved = { profiles: rows, defaultProfile: defaultProfile || null };
      profileStore.set(agent, saved);
      return saved;
    },
    async draftProfileSwitch(threadId, profileId) {
      const thread = threads.find((t) => t.id === threadId);
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      const found = profileStore.get(thread.agent)?.profiles.find((p) => p.id === profileId);
      if (profileId && !found) throw new Error("That profile no longer exists.");
      if ((thread.profile?.id ?? null) === (found?.id ?? null)) throw new Error("This thread already uses that agent and profile.");
      return { threadId, sourceAgent: thread.agent, targetAgent: thread.agent, text: `Original goal:\n${thread.title}\n\nWorking tree:\nGit context is unavailable for this thread.\n` };
    },
    async startProfileSwitch(threadId, profileId, text) {
      const index = threads.findIndex((t) => t.id === threadId);
      const thread = threads[index];
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      if (running.has(threadId)) throw new Error("Wait for the current turn to finish.");
      if (text.trim() === "") throw new Error("The hand-off message is empty.");
      await this.draftProfileSwitch(threadId, profileId);
      const found = profileStore.get(thread.agent)?.profiles.find((p) => p.id === profileId);
      lastProfile.set(`${thread.projectId}:${thread.agent}`, found?.id ?? "");
      const updated = { ...thread, profile: found ? { id: found.id, label: found.label, removed: false } : null };
      threads[index] = updated;
      return this.sendMessage(threadId, { kind: "text", text }).then(() => updated);
    },
    async draftHandoff(threadId, target) {
      const thread = threads.find((t) => t.id === threadId);
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      if (thread.agent === target) throw new Error("This thread already uses that agent.");
      return { threadId, sourceAgent: thread.agent, targetAgent: target, text: `Original goal:\n${thread.title}\n\nWorking tree:\nGit context is unavailable for this thread.\n` };
    },
    async startHandoff(threadId, target, text) {
      const index = threads.findIndex((t) => t.id === threadId);
      const thread = threads[index];
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      if (running.has(threadId)) throw new Error("Wait for the current turn to finish.");
      if (thread.agent === target) throw new Error("This thread already uses that agent.");
      if (text.trim() === "") throw new Error("The hand-off message is empty.");
      const updated = { ...thread, agent: target, model: "" };
      threads[index] = updated;
      selections.delete(threadId);
      return this.sendMessage(threadId, { kind: "text", text }).then(() => updated);
    },
    async sendMessage(threadId, input) {
      const thread = threads.find((t) => t.id === threadId);
      if (!thread) throw new Error(`unknown thread ${threadId}`);
      if (thread.archived) throw new Error("Restore this thread before sending.");
      if (running.has(threadId)) throw new Error("a turn is already running");
      const turnId = id("turn");
      const list = turns.get(threadId) ?? [];
      list.push({ turnId, agent: thread.agent, model: thread.model, input, events: [], approvals: [] });
      turns.set(threadId, list);
      const script = scriptedTurn();
      const run: { cancelled: boolean; resume?: (d: ApprovalDecision) => void } = { cancelled: false };
      running.set(threadId, run);
      run.resume = (decision) => play(threadId, turnId, script.after(decision), () => undefined);
      play(threadId, turnId, script.before, () => undefined);
      return thread;
    },
    async answerApproval(threadId, _approvalId, decision) {
      const run = running.get(threadId);
      const resume = run?.resume;
      if (run) run.resume = undefined;
      resume?.(decision);
    },
    async cancelTurn(threadId) {
      const run = running.get(threadId);
      if (!run) return;
      run.cancelled = true;
      running.delete(threadId);
      const turnId = turns.get(threadId)?.at(-1)?.turnId;
      if (turnId) emit(threadId, turnId, { kind: "turn.end", stopReason: "cancelled" });
    },
    onThreadEvent(handler) {
      listeners.add(handler);
      return () => void listeners.delete(handler);
    },
  };
  if (!options.demo) return ipc;
  return { ...ipc, ...demoLayer({ ipc, projects, threads, turns, profileStore, id }) };
}

const bytes = (text: string): number[] => Array.from(new TextEncoder().encode(text));

type Spec = ["c" | "d" | "a", string];

/** Rows and split rows for one hunk; line numbers count up from the given starts. */
function hunk(header: string, oldStart: number, newStart: number, specs: Spec[]): FileDiff["hunks"][number] {
  let o = oldStart;
  let n = newStart;
  const rows: DiffRow[] = specs.map(([k, text]) =>
    k === "c" ? { kind: "context", text, oldLine: o++, newLine: n++ }
    : k === "d" ? { kind: "delete", text, oldLine: o++, newLine: null }
    : { kind: "add", text, oldLine: null, newLine: n++ },
  );
  const splitRows: FileDiff["hunks"][number]["splitRows"] = [];
  for (let i = 0; i < rows.length; ) {
    if (rows[i]?.kind === "context") {
      splitRows.push({ left: i, right: i, notice: null });
      i++;
      continue;
    }
    const dels: number[] = [];
    const adds: number[] = [];
    while (rows[i]?.kind === "delete") dels.push(i++);
    while (rows[i]?.kind === "add") adds.push(i++);
    for (let j = 0; j < Math.max(dels.length, adds.length); j++) splitRows.push({ left: dels[j] ?? null, right: adds[j] ?? null, notice: null });
  }
  return { header, rows, splitRows };
}

const DEMO_FILES: DiffFile[] = [
  { id: "f1", path: "src/sync/job.rs", oldPath: null, status: "modify" },
  { id: "f2", path: "src/sync/backoff.rs", oldPath: null, status: "add" },
  { id: "f3", path: "src/sync/legacy_retry.rs", oldPath: null, status: "delete" },
  { id: "f4", path: "src/sync/config.rs", oldPath: "src/sync/settings.rs", status: "rename" },
  { id: "f5", path: "assets/sync-diagram.png", oldPath: null, status: "modify" },
];

const DEMO_DIFFS = new Map<string, FileDiff>([
  ["f1", { binary: false, hunks: [hunk("@@ -10,6 +10,9 @@ impl SyncJob", 10, 10, [
    ["c", "    pub fn run(&mut self) -> Result<()> {"],
    ["d", "        self.push_once()?;"],
    ["a", "        for attempt in 0..self.config.max_attempts {"],
    ["a", "            if self.push_once().is_ok() { break; }"],
    ["a", "            sleep(backoff(attempt));"],
    ["a", "        }"],
    ["c", "        Ok(())"],
    ["c", "    }"],
  ])] }],
  ["f2", { binary: false, hunks: [hunk("@@ -0,0 +1,5 @@", 1, 1, [
    ["a", "use std::time::Duration;"],
    ["a", ""],
    ["a", "pub fn backoff(attempt: u32) -> Duration {"],
    ["a", "    Duration::from_millis(100 * 2u64.pow(attempt))"],
    ["a", "}"],
  ])] }],
  ["f3", { binary: false, hunks: [hunk("@@ -1,4 +0,0 @@", 1, 1, [
    ["d", "// Retries once, then gives up."],
    ["d", "pub fn retry_once<T>(f: impl Fn() -> Result<T>) -> Result<T> {"],
    ["d", "    f().or_else(|_| f())"],
    ["d", "}"],
  ])] }],
  ["f4", { binary: false, hunks: [hunk("@@ -3,4 +3,4 @@", 3, 3, [
    ["c", "pub struct Config {"],
    ["d", "    pub retries: u32,"],
    ["a", "    pub max_attempts: u32,"],
    ["c", "    pub endpoint: String,"],
    ["c", "}"],
  ])] }],
  ["f5", { binary: true, hunks: [] }],
]);

const DEMO_STAGED: StagedReview["files"] = [
  { status: "M", path: bytes("src/sync/job.rs") },
  { status: "A", path: bytes("src/sync/backoff.rs") },
];

type Worktree = { worktree: boolean; branch: string; branchLive: boolean; staged: StagedReview["files"]; push: PushReview | null; pushed: boolean };

type DemoDeps = {
  ipc: Ipc;
  projects: Project[];
  threads: ThreadSummary[];
  turns: Map<string, TurnSnapshot[]>;
  profileStore: Map<string, AgentProfiles>;
  id: (prefix: string) => string;
};

/** The demo seed: overrides on top of the plain mock, in memory only. */
function demoLayer({ ipc, projects, threads, turns, profileStore, id }: DemoDeps): Partial<Ipc> {
  projects.push({ id: "p2", name: "notes", path: "/work/notes" });
  profileStore.set("claude-code", {
    profiles: [
      { id: "prof-work", label: "Work", configDir: "~/.claude-work" },
      { id: "prof-personal", label: "Personal", configDir: "~/.claude-personal" },
    ],
    defaultProfile: "prof-work",
  });
  const seeded: ThreadSummary = { id: "th3", projectId: "p1", title: "Add retry with backoff to sync", agent: "qwen-code", model: "qwen3-coder", branch: "hearth/th3", archived: false };
  threads.push(seeded);
  turns.set("th3", [
    {
      turnId: "turn-wt",
      agent: "qwen-code",
      model: "qwen3-coder",
      input: { kind: "text", text: "Retry the sync push with exponential backoff." },
      events: [
        { kind: "file.edit", toolCallId: "e1", path: "src/sync/job.rs", editKind: "modify" },
        { kind: "file.edit", toolCallId: "e2", path: "src/sync/backoff.rs", editKind: "create" },
        { kind: "text.delta", text: "The push now retries with exponential backoff." },
        { kind: "turn.end", stopReason: "endTurn" },
      ],
      approvals: [],
    },
  ]);
  const state = new Map<string, Worktree>([
    ["th3", { worktree: true, branch: "hearth/th3", branchLive: true, staged: [...DEMO_STAGED], push: null, pushed: false }],
  ]);
  const stat = { files: DEMO_FILES.length, added: 10, deleted: 8 };
  const noWorktree = () => new Error("This thread has no worktree.");
  const live = (threadId: string) => state.get(threadId);
  const hasDiff = (threadId: string) => live(threadId)?.worktree === true;
  const head = "a1b2c3d";

  return {
    async listAgents() {
      return [
        ...(await ipc.listAgents()),
        { id: "claude-code", label: "Claude Code", status: { kind: "ready" }, remembersApprovals: true, supportsProfiles: true },
        { id: "other-agent", label: "Other agent", status: { kind: "missing" }, remembersApprovals: false, supportsProfiles: false },
      ];
    },
    usageSummary: async () => [
      { agent: "claude-code", model: "opus", turns: 14, inputTokens: 182_400, outputTokens: 24_100, cacheReadTokens: 640_000, cacheWriteTokens: 58_000 },
      { agent: "claude-code", model: "sonnet", turns: 31, inputTokens: 96_300, outputTokens: 18_700, cacheReadTokens: 410_000, cacheWriteTokens: 33_500 },
      { agent: "qwen-code", model: "qwen3-coder", turns: 9, inputTokens: 41_200, outputTokens: 9_800, cacheReadTokens: 12_000, cacheWriteTokens: 0 },
    ],
    worktreeInfo: async (projectId) =>
      projectId === "p2" ? { isGit: false, base: null, reason: "This folder is not a git repository." } : { isGit: true, base: "main", reason: null },
    async createThread(projectId, agent, base, parent, profileId) {
      const thread = await ipc.createThread(projectId, agent, base, parent, profileId);
      if (base === null) return thread;
      thread.branch = `hearth/${thread.id}`;
      state.set(thread.id, { worktree: true, branch: thread.branch, branchLive: true, staged: [...DEMO_STAGED], push: null, pushed: false });
      return thread;
    },
    chooseFolder: async () => "/Users/demo/projects/site",
    reviewTurns: async (threadId) => (await ipc.reviewTurns(threadId)).map((t) => ({ ...t, available: threadId === "th3" })),
    worktreeDiffStat: async (threadId) => (hasDiff(threadId) ? stat : ipc.worktreeDiffStat(threadId)),
    worktreeDiffFiles: async (threadId, reviewId) => (threadId === "th3" ? { id: reviewId, files: DEMO_FILES } : null),
    worktreeDiffFile: async (threadId, _reviewId, fileId) => (threadId === "th3" ? (DEMO_DIFFS.get(fileId) ?? null) : null),
    turnDiffFiles: async (threadId) => (threadId === "th3" ? DEMO_FILES : null),
    turnDiffFile: async (threadId, _turnId, fileId) => (threadId === "th3" ? (DEMO_DIFFS.get(fileId) ?? null) : null),
    cleanupState: async (threadId) => {
      const wt = live(threadId);
      return wt ? { path: `/work/demo-worktrees/${threadId}`, worktreeRemoved: !wt.worktree, branchDeleted: !wt.branchLive } : null;
    },
    async removeThreadWorktree(threadId, discard) {
      const wt = live(threadId);
      if (!wt?.worktree) throw noWorktree();
      if (!discard) return { kind: "needsConfirm", files: ["src/sync/job.rs", "src/sync/backoff.rs", "target/debug/.fingerprint"], more: 0, hidden: 1 };
      wt.worktree = false;
      const index = threads.findIndex((t) => t.id === threadId);
      const thread = threads[index];
      if (thread) threads[index] = { ...thread, branch: null };
      return { kind: "done" };
    },
    async deleteThreadBranch(threadId, discard) {
      const wt = live(threadId);
      if (!wt?.branchLive) throw noWorktree();
      if (wt.worktree) throw new Error("No successful worktree removal was recorded.");
      if (!discard) return { kind: "needsConfirm", unmergedCommits: 2, tip: head };
      wt.branchLive = false;
      return { kind: "done", tip: head };
    },
    async stagedReview(threadId) {
      const wt = live(threadId);
      if (!wt) return ipc.stagedReview(threadId);
      return { branch: wt.branch, head: wt.push?.commit ?? head, files: [...wt.staged], stagedIdentity: bytes(wt.staged.map((f) => f.status).join("")) };
    },
    async commitStaged(threadId, review, message) {
      const wt = live(threadId);
      if (!wt || wt.staged.length === 0 || review.files.length === 0) return ipc.commitStaged(threadId, review, message);
      const commit = id("c");
      // th3 shows the hook-changed path (review before push); other worktree threads commit plainly.
      const hooksChanged = threadId === "th3";
      wt.push = hooksChanged ? { commit, files: wt.staged } : null;
      wt.staged = [];
      return { branch: wt.branch, id: commit, hooksChanged };
    },
    async pendingPushReview(threadId) {
      return live(threadId)?.push ?? null;
    },
    async confirmPushReview(threadId) {
      const wt = live(threadId);
      if (wt) wt.push = null;
    },
    async pushBranch(threadId) {
      const wt = live(threadId);
      if (!wt) return ipc.pushBranch(threadId);
      wt.pushed = true;
      return { remote: "origin", branch: wt.branch, head };
    },
    async prDraft(threadId) {
      return live(threadId) ? { title: "feat(sync): retry the push with backoff", body: "Retries the sync push with exponential backoff and removes the one-shot retry helper." } : ipc.prDraft(threadId);
    },
    async openPr(threadId, title, body) {
      return live(threadId) ? { url: "https://example.invalid/pr/1", created: true } : ipc.openPr(threadId, title, body);
    },
  };
}
