import type { AgentEvent, ApprovalDecision } from "@hearth/protocol";
import type {
  AgentProfiles,
  Ipc,
  ModelChoice,
  Project,
  ThreadEventPayload,
  ThreadSnapshot,
  ThreadSummary,
  TurnSnapshot,
} from "./contract";

type Options = {
  /** Runs `step` later. Default: a short real timer; tests pass a manual queue. */
  schedule?: (step: () => void) => void;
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
  let nextId = 1;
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

  return {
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
    cleanupPath: async () => null,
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
}
