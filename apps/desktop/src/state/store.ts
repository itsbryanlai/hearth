import type { AgentId, ApprovalDecision } from "@hearth/protocol";
import { createStore, type StoreApi } from "zustand/vanilla";
import type {
  CommitResult,
  DeleteBranchOutcome,
  CleanupState,
  RemoveWorktreeOutcome,
  DiffStat,
  PrDraft,
  ShipDraft,
  PullRequest,
  PushResult,
  PushReview,
  StagedReview,
  InstalledAgent,
  Ipc,
  Project,
  ThreadEventPayload,
  ThreadModels,
  ThreadSummary,
} from "../ipc/contract";
import {
  addUserMessage,
  answerApprovalBlock,
  applyEvent,
  emptyTranscript,
  labelActiveReply,
  transcriptFromTurns,
  type Transcript,
} from "./transcript";

type ModelPickerState =
  | { kind: "loading" }
  | { kind: "failed"; message: string }
  | { kind: "ready" | "switching"; models: ThreadModels };

export function modelPickerBusy(state: ModelPickerState | undefined): boolean {
  return state?.kind === "loading" || state?.kind === "switching";
}

export type AppState = {
  agents: InstalledAgent[];
  projects: Project[];
  threads: Record<string, ThreadSummary[]>;
  transcripts: Record<string, Transcript>;
  modelPickers: Record<string, ModelPickerState>;
  archivePending: Record<string, boolean>;
  /** Per thread: changed files and lines against the worktree base; null when it has no worktree or the count failed. */
  diffStats: Record<string, DiffStat | null>;
  activeThreadId: string | null;
  /** Asks the changes panel to show `path` as of a turn; `seq` rises on every call so a repeat still registers. */
  changesRequest: { threadId: string; turnIndex: number; path: string; seq: number } | null;
  error: string | null;
  usageSummary: Ipc["usageSummary"];
  diagnosticsPreview: Ipc["diagnosticsPreview"];
  diagnosticsSave: Ipc["diagnosticsSave"];
  dataSummary: Ipc["dataSummary"];
  deleteAllData: Ipc["deleteAllData"];
  reviewTurns: Ipc["reviewTurns"];
  startWorktreeReview: Ipc["startWorktreeReview"];
  worktreeDiffFiles: Ipc["worktreeDiffFiles"];
  worktreeDiffFile: Ipc["worktreeDiffFile"];
  releaseWorktreeReview: Ipc["releaseWorktreeReview"];
  turnDiffFiles: Ipc["turnDiffFiles"];
  turnDiffFile: Ipc["turnDiffFile"];
  draftHandoff: Ipc["draftHandoff"];
  agentProfiles: Ipc["agentProfiles"];
  saveAgentProfiles: Ipc["saveAgentProfiles"];
  draftProfileSwitch: Ipc["draftProfileSwitch"];
  openChangesAt(threadId: string, turnIndex: number, path: string): void;
  /** Recounts the thread's changes; one request at a time per thread, and a result older than a newer request is dropped. */
  refreshDiffStat(threadId: string): Promise<void>;
  init(): Promise<void>;
  /** Resolves to the project for the path (rejects when the folder is missing); an already-known project is returned unchanged, not added twice. */
  addProject(path: string): Promise<Project>;
  chooseFolder(): Promise<string | null>;
  projectRemovalSummary: Ipc["projectRemovalSummary"];
  /** Removes the project from Hearth and drops it, its threads and their transcripts from the sidebar. Throws on refusal. */
  removeProject(projectId: string): Promise<void>;
  worktreeInfo(projectId: string): Promise<{ isGit: boolean; base: string | null; reason: string | null }>;
  /** `profileId`: undefined = the project's last or the default, "" = the agent's own login, else a profile id. */
  createThread(projectId: string, agent: AgentId, base: string | null, parent?: string | null, profileId?: string): Promise<string | null>;
  selectThread(threadId: string): Promise<void>;
  setArchived(threadId: string, archived: boolean): Promise<void>;
  cleanupState(threadId: string): Promise<CleanupState | null>;
  removeThreadWorktree(threadId: string, discard: boolean): Promise<RemoveWorktreeOutcome>;
  deleteThreadBranch(threadId: string, discard: boolean): Promise<DeleteBranchOutcome>;
  stagedReview(threadId: string): Promise<StagedReview>;
  commitStaged(threadId: string, review: StagedReview, message: string): Promise<CommitResult>;
  pendingPushReview(threadId: string): Promise<PushReview | null>;
  confirmPushReview(threadId: string, commit: string): Promise<void>;
  pushBranch(threadId: string): Promise<PushResult>;
  prDraft(threadId: string): Promise<PrDraft>;
  draftCommitMessage(threadId: string): Promise<ShipDraft>;
  draftPullRequest(threadId: string): Promise<ShipDraft>;
  cancelShipDraft(threadId: string): Promise<void>;
  openPr(threadId: string, title: string, body: string): Promise<PullRequest>;
  openPullRequest(threadId: string): Promise<void>;
  loadModels(threadId: string): Promise<void>;
  setModel(threadId: string, modelId: string): Promise<void>;
  send(text: string): Promise<void>;
  /** Switches the active thread to `target` with the edited preamble; true once started. */
  startHandoff(target: AgentId, text: string): Promise<boolean>;
  /** Continues the active thread under another profile (null = the default login) with the edited preamble; true once started. */
  startProfileSwitch(profileId: string | null, text: string): Promise<boolean>;
  answerApproval(approvalId: string, decision: ApprovalDecision): Promise<void>;
  cancel(): Promise<void>;
  /** Applies every buffered event now. The frame callback calls this; tests may too. */
  flush(): void;
  dispose(): void;
};

export type AppStore = StoreApi<AppState>;

type Options = {
  /** Schedules one callback for the next animation frame. */
  raf?: (cb: () => void) => void;
};

/**
 * Runs `cb` once, on the next animation frame or after 100 ms, whichever comes
 * first. WebKit pauses animation frames while the window is hidden or covered,
 * and events must still be applied then.
 */
export function nextFrame(cb: () => void): void {
  let done = false;
  const run = () => {
    if (done) return;
    done = true;
    cb();
  };
  requestAnimationFrame(run);
  setTimeout(run, 100);
}

export function createAppStore(ipc: Ipc, options: Options = {}): AppStore {
  const raf = options.raf ?? nextFrame;

  // Events wait here and are applied together, once per frame, however many arrive.
  let buffer: ThreadEventPayload[] = [];
  let frameScheduled = false;
  const loading = new Set<string>();
  const reviewStarts = new Map<string, Promise<void>>();
  const pendingAnswers = new Set<string>();
  const archiveVersions = new Map<string, number>();
  const pendingCommits = new Set<string>();
  const statsInFlight = new Set<string>();
  const statsQueued = new Set<string>();
  const pendingSends = new Map<string, { modelUpdated: boolean }>();
  let unsubscribe: (() => void) | undefined;

  // Every thread id the sidebar lists; rebuilt only when `threads` changes.
  let listed = new Set<string>();
  const store = createStore<AppState>()((set, get) => {
    const setTranscript = (threadId: string, f: (t: Transcript) => Transcript) =>
      set((s) => ({
        transcripts: { ...s.transcripts, [threadId]: f(s.transcripts[threadId] ?? emptyTranscript) },
      }));
    const fail = (e: unknown) => set({ error: e instanceof Error ? e.message : String(e) });

    const refreshModelChoices = async (threadId: string) => {
      let picker: ModelPickerState;
      try {
        const models = await ipc.listThreadModels(threadId);
        picker = { kind: "ready", models };
      } catch (e) {
        picker = { kind: "failed", message: e instanceof Error ? e.message : String(e) };
      }
      set((s) => ({ modelPickers: { ...s.modelPickers, [threadId]: picker } }));
    };

    // A thread the app has not listed (a hand-off sub-thread the engine just
    // made) shows up in the sidebar once, after its first event.
    const reloadedFor = new Set<string>();
    const reloadThreads = async () => {
      try {
        const projects = get().projects;
        const lists = await Promise.all(projects.map((p) => ipc.listThreads(p.id)));
        // Add what is missing; threads the user changed meanwhile stay as they are.
        set((s) => ({
          threads: Object.fromEntries(
            projects.map((p, i) => {
              const have = s.threads[p.id] ?? [];
              const ids = new Set(have.map((t) => t.id));
              return [p.id, [...have, ...(lists[i] ?? []).filter((t) => !ids.has(t.id))]];
            }),
          ),
        }));
      } catch (e) {
        fail(e);
      }
    };

    // After profiles are saved the engine may report a thread's profile as
    // renamed or removed; take only that field so other local changes stay.
    const refreshThreadProfiles = async () => {
      try {
        const projects = get().projects;
        const lists = await Promise.all(projects.map((p) => ipc.listThreads(p.id)));
        const fresh = new Map(lists.flat().map((t) => [t.id, t.profile]));
        set((s) => ({
          threads: Object.fromEntries(
            Object.entries(s.threads).map(([pid, ts]) => [
              pid,
              ts.map((t) => (fresh.has(t.id) ? { ...t, profile: fresh.get(t.id) ?? null } : t)),
            ]),
          ),
        }));
      } catch (e) {
        fail(e);
      }
    };

    const flush = () => {
      frameScheduled = false;
      if (buffer.length === 0) return;
      const batch = buffer;
      buffer = [];
      const fresh = batch.find((p) => !listed.has(p.threadId) && !reloadedFor.has(p.threadId));
      if (fresh && get().projects.length > 0) {
        reloadedFor.add(fresh.threadId);
        void reloadThreads();
      }
      set((s) => {
        const transcripts = { ...s.transcripts };
        let models: Map<string, string> | undefined;
        for (const p of batch) {
          // Events for a thread that is not loaded yet are covered by its snapshot.
          if (p.model !== undefined) {
            (models ??= new Map()).set(p.threadId, p.model);
            const pending = pendingSends.get(p.threadId);
            if (pending) pending.modelUpdated = true;
          }
          const t = transcripts[p.threadId];
          if (t) {
            const labeled = p.model === undefined ? t : labelActiveReply(t, p.model);
            const applied = applyEvent(labeled, p.event);
            transcripts[p.threadId] = p.approvalAnswer
              ? answerApprovalBlock(applied, p.approvalAnswer.approvalId, p.approvalAnswer.decision)
              : applied;
          }
        }
        const updatedModels = models;
        if (!updatedModels) return { transcripts };
        const threads = Object.fromEntries(
          Object.entries(s.threads).map(([project, list]) => [
            project,
            list.map((thread) => {
              const model = updatedModels.get(thread.id);
              return model === undefined || model === thread.model ? thread : { ...thread, model };
            }),
          ]),
        );
        return { transcripts, threads };
      });
    };

    const enqueue = (p: ThreadEventPayload) => {
      buffer.push(p);
      if (!frameScheduled) {
        frameScheduled = true;
        raf(flush);
      }
    };

    return {
      agents: [],
      projects: [],
      threads: {},
      archivePending: {},
      diffStats: {},
      transcripts: {},
      modelPickers: {},
      activeThreadId: null,
      error: null,
      changesRequest: null,
      openChangesAt(threadId, turnIndex, path) {
        set((s) => ({ changesRequest: { threadId, turnIndex, path, seq: (s.changesRequest?.seq ?? 0) + 1 } }));
      },
      async refreshDiffStat(threadId) {
        if (statsInFlight.has(threadId)) {
          // The running count may predate this request: count again once it returns.
          statsQueued.add(threadId);
          return;
        }
        const thread = Object.values(get().threads).flat().find((t) => t.id === threadId);
        if (thread && thread.branch === null) {
          set((s) => (s.diffStats[threadId] === null ? s : { diffStats: { ...s.diffStats, [threadId]: null } }));
          return;
        }
        statsInFlight.add(threadId);
        let stat: DiffStat | null | undefined;
        try {
          stat = await ipc.worktreeDiffStat(threadId);
        } catch {
          stat = undefined; // The counts are a convenience; keep what is shown.
        } finally {
          statsInFlight.delete(threadId);
        }
        if (statsQueued.delete(threadId)) return get().refreshDiffStat(threadId);
        if (stat !== undefined) set((s) => ({ diffStats: { ...s.diffStats, [threadId]: stat } }));
      },
      flush,
      dispose() {
        unsubscribe?.();
        unsubscribe = undefined;
      },
      async init() {
        unsubscribe ??= ipc.onThreadEvent(enqueue);
        const detection = ipc.listAgents().then((agents) => set({ agents }), fail);
        try {
          const projects = await ipc.listProjects();
          const lists = await Promise.all(projects.map((p) => ipc.listThreads(p.id)));
          set({
            projects,
            threads: Object.fromEntries(projects.map((p, i) => [p.id, lists[i] ?? []])),
          });
        } catch (e) {
          fail(e);
        }
        await detection;
      },
      async addProject(path) {
        const project = await ipc.addProject(path);
        const known = get().projects.find((p) => p.id === project.id);
        if (known) return known;
        set((s) => ({
          projects: [...s.projects, project],
          threads: { ...s.threads, [project.id]: [] },
        }));
        return project;
      },
      projectRemovalSummary: (projectId) => ipc.projectRemovalSummary(projectId),
      async removeProject(projectId) {
        await ipc.removeProject(projectId);
        set((s) => {
          const gone = new Set((s.threads[projectId] ?? []).map((t) => t.id));
          const threads = { ...s.threads };
          delete threads[projectId];
          return {
            error: null,
            projects: s.projects.filter((p) => p.id !== projectId),
            threads,
            transcripts: Object.fromEntries(Object.entries(s.transcripts).filter(([id]) => !gone.has(id))),
            activeThreadId: s.activeThreadId && gone.has(s.activeThreadId) ? null : s.activeThreadId,
          };
        });
      },
      usageSummary: () => ipc.usageSummary(),
      diagnosticsPreview: () => ipc.diagnosticsPreview(),
      diagnosticsSave: () => ipc.diagnosticsSave(),
      dataSummary: () => ipc.dataSummary(),
      deleteAllData: () => ipc.deleteAllData(),
      reviewTurns: (threadId) => ipc.reviewTurns(threadId),
      startWorktreeReview: (threadId) => {
        const previous = reviewStarts.get(threadId) ?? Promise.resolve();
        const result = previous.then(() => ipc.startWorktreeReview(threadId));
        const tail = result.then(() => {}, () => {});
        reviewStarts.set(threadId, tail);
        void tail.then(() => {
          if (reviewStarts.get(threadId) === tail) reviewStarts.delete(threadId);
        });
        return result;
      },
      worktreeDiffFiles: (threadId, reviewId) => ipc.worktreeDiffFiles(threadId, reviewId),
      worktreeDiffFile: (threadId, reviewId, fileId) => ipc.worktreeDiffFile(threadId, reviewId, fileId),
      releaseWorktreeReview: (threadId, reviewId) => ipc.releaseWorktreeReview(threadId, reviewId),
      turnDiffFiles: (threadId, turnId) => ipc.turnDiffFiles(threadId, turnId),
      turnDiffFile: (threadId, turnId, fileId) => ipc.turnDiffFile(threadId, turnId, fileId),
      draftHandoff: (threadId, target) => ipc.draftHandoff(threadId, target),
      agentProfiles: (agent) => ipc.agentProfiles(agent),
      saveAgentProfiles: async (agent, profiles, defaultProfile) => {
        const saved = await ipc.saveAgentProfiles(agent, profiles, defaultProfile);
        await refreshThreadProfiles();
        return saved;
      },
      draftProfileSwitch: (threadId, profileId) => ipc.draftProfileSwitch(threadId, profileId),
      worktreeInfo: (projectId) => ipc.worktreeInfo(projectId),
      cleanupState: (threadId) => ipc.cleanupState(threadId),
      removeThreadWorktree: (threadId, discard) => ipc.removeThreadWorktree(threadId, discard),
      deleteThreadBranch: (threadId, discard) => ipc.deleteThreadBranch(threadId, discard),
      stagedReview: (threadId) => ipc.stagedReview(threadId),
      async commitStaged(threadId, review, message) {
        if (pendingCommits.has(threadId)) throw new Error("A commit is already in progress for this thread.");
        pendingCommits.add(threadId);
        try {
          const result = await ipc.commitStaged(threadId, review, message);
          void get().refreshDiffStat(threadId);
          return result;
        } finally { pendingCommits.delete(threadId); }
      },
      pendingPushReview: (threadId) => ipc.pendingPushReview(threadId),
      confirmPushReview: (threadId, commit) => ipc.confirmPushReview(threadId, commit),
      pushBranch: (threadId) => ipc.pushBranch(threadId),
      prDraft: (threadId) => ipc.prDraft(threadId),
      draftCommitMessage: (threadId) => ipc.draftCommitMessage(threadId),
      draftPullRequest: (threadId) => ipc.draftPullRequest(threadId),
      cancelShipDraft: (threadId) => ipc.cancelShipDraft(threadId),
      openPr: (threadId, title, body) => ipc.openPr(threadId, title, body),
      openPullRequest: (threadId) => ipc.openPullRequest(threadId),
      chooseFolder: () => ipc.chooseFolder(),
      async createThread(projectId, agent, base, parent, profileId) {
        try {
          const thread = await (profileId === undefined ? ipc.createThread(projectId, agent, base, parent) : ipc.createThread(projectId, agent, base, parent, profileId));
          set((s) => ({
            threads: { ...s.threads, [projectId]: [...(s.threads[projectId] ?? []), thread] },
            transcripts: { ...s.transcripts, [thread.id]: emptyTranscript },
            activeThreadId: thread.id,
          }));
          return null;
        } catch (e) {
          return e instanceof Error ? e.message : String(e);
        }
      },
      async selectThread(threadId) {
        set({ activeThreadId: threadId });
        void get().refreshDiffStat(threadId);
        if (get().transcripts[threadId] || loading.has(threadId)) return;
        loading.add(threadId);
        const archiveVersion = archiveVersions.get(threadId);
        try {
          const snapshot = await ipc.loadThread(threadId);
          // Events that arrived while loading are already in the snapshot.
          buffer = buffer.filter((p) => p.threadId !== threadId);
          set((s) => ({
            transcripts: { ...s.transcripts, [threadId]: transcriptFromTurns(snapshot.turns) },
            threads: {
              ...s.threads,
              [snapshot.thread.projectId]: (s.threads[snapshot.thread.projectId] ?? []).map(
                (thread) => thread.id === threadId ? { ...snapshot.thread, archived: archiveVersions.get(threadId) === archiveVersion ? snapshot.thread.archived : thread.archived } : thread,
              ),
            },
          }));
        } catch (e) {
          fail(e);
        } finally {
          loading.delete(threadId);
        }
      },
      async setArchived(threadId, archived) {
        if (get().archivePending[threadId]) return;
        archiveVersions.set(threadId, (archiveVersions.get(threadId) ?? 0) + 1);
        set((s) => ({ archivePending: { ...s.archivePending, [threadId]: true } }));
        try {
          const summary = await (archived ? ipc.archiveThread(threadId) : ipc.restoreThread(threadId));
          archiveVersions.set(threadId, (archiveVersions.get(threadId) ?? 0) + 1);
          set((s) => ({ error: null, threads: { ...s.threads, [summary.projectId]: (s.threads[summary.projectId] ?? []).map((t) => t.id === summary.id ? summary : t) } }));
        } catch (e) { fail(e); }
        finally { set((s) => ({ archivePending: { ...s.archivePending, [threadId]: false } })); }
      },
      async loadModels(threadId) {
        const state = get();
        if (state.transcripts[threadId]?.running || modelPickerBusy(state.modelPickers[threadId])) return;
        set((s) => ({ modelPickers: { ...s.modelPickers, [threadId]: { kind: "loading" } } }));
        await refreshModelChoices(threadId);
      },
      async setModel(threadId, modelId) {
        const state = get();
        const picker = state.modelPickers[threadId];
        if (picker?.kind !== "ready" || state.transcripts[threadId]?.running) return;
        const { models } = picker;
        set((s) => ({
          error: null,
          modelPickers: { ...s.modelPickers, [threadId]: { kind: "switching", models } },
        }));
        try {
          const summary = await ipc.setThreadModel(threadId, modelId);
          const pending = pendingSends.get(threadId);
          if (pending) pending.modelUpdated = true;
          set((s) => ({
            modelPickers: {
              ...s.modelPickers,
              [threadId]: { kind: "ready", models: { ...models, selected: modelId } },
            },
            threads: {
              ...s.threads,
              [summary.projectId]: (s.threads[summary.projectId] ?? []).map(
                (thread) => (thread.id === summary.id ? summary : thread),
              ),
            },
          }));
        } catch (e) {
          fail(e);
          await refreshModelChoices(threadId);
        }
      },
      async send(text) {
        const threadId = get().activeThreadId;
        const body = text.trim();
        if (!threadId || get().archivePending[threadId] || Object.values(get().threads).flat().find((t) => t.id === threadId)?.archived || body === "" || get().transcripts[threadId]?.running || modelPickerBusy(get().modelPickers[threadId])) return;
        const pending = { modelUpdated: false };
        pendingSends.set(threadId, pending);
        setTranscript(threadId, (t) => addUserMessage(t, body));
        try {
          const summary = await ipc.sendMessage(threadId, { kind: "text", text: body });
          if (pendingSends.get(threadId) !== pending) return;
          set((s) => ({
            threads: Object.fromEntries(
              Object.entries(s.threads).map(([project, list]) => [
                project,
                list.map((t) =>
                  t.id === summary.id ? { ...summary, model: pending.modelUpdated ? t.model : summary.model || t.model } : t,
                ),
              ]),
            ),
          }));
        } catch (e) {
          if (pendingSends.get(threadId) !== pending) return;
          setTranscript(threadId, (t) => ({ ...t, running: false }));
          fail(e);
        } finally {
          if (pendingSends.get(threadId) === pending) pendingSends.delete(threadId);
        }
      },
      async startHandoff(target, text) {
        const threadId = get().activeThreadId;
        const body = text.trim();
        if (!threadId || get().archivePending[threadId] || Object.values(get().threads).flat().find((t) => t.id === threadId)?.archived || body === "" || get().transcripts[threadId]?.running || modelPickerBusy(get().modelPickers[threadId])) return false;
        setTranscript(threadId, (t) => addUserMessage(t, body));
        try {
          const summary = await ipc.startHandoff(threadId, target, body);
          set((s) => {
            const modelPickers = { ...s.modelPickers };
            delete modelPickers[threadId];
            return {
              modelPickers,
              threads: {
                ...s.threads,
                [summary.projectId]: (s.threads[summary.projectId] ?? []).map((t) => (t.id === summary.id ? summary : t)),
              },
            };
          });
          return true;
        } catch (e) {
          setTranscript(threadId, (t) => ({ ...t, running: false }));
          fail(e);
          return false;
        }
      },
      async startProfileSwitch(profileId, text) {
        const threadId = get().activeThreadId;
        const body = text.trim();
        if (!threadId || get().archivePending[threadId] || Object.values(get().threads).flat().find((t) => t.id === threadId)?.archived || body === "" || get().transcripts[threadId]?.running || modelPickerBusy(get().modelPickers[threadId])) return false;
        setTranscript(threadId, (t) => addUserMessage(t, body));
        try {
          const summary = await ipc.startProfileSwitch(threadId, profileId, body);
          set((s) => {
            const modelPickers = { ...s.modelPickers };
            delete modelPickers[threadId];
            return {
              modelPickers,
              threads: {
                ...s.threads,
                [summary.projectId]: (s.threads[summary.projectId] ?? []).map((t) => (t.id === summary.id ? summary : t)),
              },
            };
          });
          return true;
        } catch (e) {
          setTranscript(threadId, (t) => ({ ...t, running: false }));
          fail(e);
          return false;
        }
      },
      async answerApproval(approvalId, decision) {
        const threadId = get().activeThreadId;
        if (!threadId) return;
        const pending = JSON.stringify([threadId, approvalId]);
        if (pendingAnswers.has(pending)) return;
        pendingAnswers.add(pending);
        try {
          await ipc.answerApproval(threadId, approvalId, decision);
          setTranscript(threadId, (t) => answerApprovalBlock(t, approvalId, decision));
        } catch (e) {
          fail(e);
        } finally {
          pendingAnswers.delete(pending);
        }
      },
      async cancel() {
        const threadId = get().activeThreadId;
        if (!threadId || !get().transcripts[threadId]?.running) return;
        try {
          await ipc.cancelTurn(threadId);
        } catch (e) {
          fail(e);
        }
      },
    };
  });
  store.subscribe((state, previous) => {
    if (state.transcripts !== previous.transcripts) {
      // A turn that just ended changed files: recount. Runs after the frame's set, never inside flush.
      for (const [id, transcript] of Object.entries(state.transcripts)) {
        if (previous.transcripts[id]?.running && !transcript.running) void state.refreshDiffStat(id);
      }
    }
    if (state.threads === previous.threads) return;
    listed = new Set(Object.values(state.threads).flatMap((list) => list.map((t) => t.id)));
  });
  return store;
}
