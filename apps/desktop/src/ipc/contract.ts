import type {
  AgentEvent,
  AgentId,
  ApprovalDecision,
  ApprovalId,
  ProjectId,
  ThreadId,
  TurnId,
  UserInput,
} from "@hearth/protocol";

export type AgentStatus =
  | { kind: "ready" }
  | { kind: "missing" }
  | { kind: "unsupported"; version: string };

export type InstalledAgent = {
  id: AgentId;
  label: string;
  status: AgentStatus;
  remembersApprovals: boolean;
  /** The agent can run under a profile (a separate login folder). */
  supportsProfiles?: boolean;
};

/** A saved profile: a label and the agent's config folder (a full path, or `~/…`). Never opened by Hearth. */
export type AgentProfile = {
  /** Empty on a new row; the engine fills it in. */
  id: string;
  label: string;
  configDir: string;
};

export type AgentProfiles = {
  profiles: AgentProfile[];
  /** null = the agent's own default login. */
  defaultProfile: string | null;
};

/** A thread's profile; a deleted profile reads "Removed profile". */
export type ProfileRef = { id: string; label: string; /** True when the profile is gone from settings; the label is display text only. */ removed?: boolean };

export type HandoffDraft = {
  threadId: ThreadId;
  sourceAgent: AgentId;
  targetAgent: AgentId;
  text: string;
};

export type Project = { id: ProjectId; name: string; path: string };

export type ThreadSummary = {
  id: ThreadId;
  projectId: ProjectId;
  title: string;
  agent: AgentId;
  model: string;
  branch: string | null;
  archived: boolean;
  /** Set on a hand-off sub-thread: the thread that asked for it. */
  parentThreadId?: ThreadId | null;
  /** The profile the current session runs under; null/absent = the agent's own default login. */
  profile?: ProfileRef | null;
};

export type ModelChoice = { id: string; label: string; resolvedId: string | null };

export type ThreadModels = { choices: ModelChoice[]; selected: string | null; current: string | null };

/** One user message and the agent events it produced, in order. */
export type TurnSnapshot = {
  turnId: TurnId;
  agent: AgentId;
  model: string;
  input: UserInput;
  events: AgentEvent[];
  /** The approvals of this turn that have an answer (the user's, or Hearth's own). */
  approvals: ApprovalAnswer[];
};

export type ApprovalAnswer = { approvalId: string; decision: ApprovalDecision };

export type ThreadSnapshot = {
  thread: ThreadSummary;
  turns: TurnSnapshot[];
  /** The `seq` of the newest event in `turns`: live events at or below it are already shown. */
  lastSeq: number;
};

/** Payload of the `thread-event` channel. `seq` increases per thread. */
export type ThreadEventPayload = {
  threadId: ThreadId;
  turnId: TurnId;
  seq: number;
  model?: string;
  event: AgentEvent;
  /** On an approval request Hearth answered itself: the block shows answered without a click. */
  approvalAnswer?: ApprovalAnswer;
};

export const THREAD_EVENT_CHANNEL = "thread-event";

export type UsageRow = {
  agent: AgentId;
  model: string;
  turns: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
};
export type ReviewTurn = { turnId: TurnId; label: string; available: boolean };
/** Changed files and lines of a worktree against its saved base. */
export type DiffStat = { files: number; added: number; deleted: number };
export type WorktreeReview = { id: string; files: DiffFile[] };
export type DiffFile = { id: string; path: string; oldPath: string | null; status: string };
export type DiffRow = { kind: "context" | "delete" | "add" | "notice"; text: string; oldLine: number | null; newLine: number | null };
export type FileDiff = { binary: boolean; hunks: { header: string; rows: DiffRow[]; splitRows: { left: number | null; right: number | null; notice: number | null }[] }[] };

/**
 * The backend as the UI sees it. Each method is one Tauri command of the same
 * name in snake_case (`listProjects` is `list_projects`).
 */
export interface StagedReview { branch: string; head: string | null; files: { status: string; path: number[] }[]; stagedIdentity: number[] }
export interface CommitResult { branch: string; id: string; hooksChanged: boolean }
export interface PushReview { commit: string; files: StagedReview["files"] }
export interface PushResult { remote: string; branch: string; head: string }
export interface PrDraft { title: string; body: string }
/** A subject line and body an agent drafted for a commit or a pull request. */
export interface ShipDraft { title: string; body: string }
export interface PullRequest { url: string; created: boolean }

/** What removing a project from Hearth deletes (its records) and leaves on disk. */
export interface ProjectRemovalSummary {
  name: string;
  path: string;
  threadCount: number;
  /** Thread worktrees that stay on disk. */
  worktrees: string[];
}

/** What "Delete all Hearth data" removes (the data folder) and leaves in place. */
export interface DataSummary {
  dataDir: string;
  sizeBytes: number;
  /** Project folders Hearth does not remove. */
  projects: string[];
  /** Worktrees Hearth made and does not remove. */
  worktrees: string[];
}

export interface CleanupState {
  path: string;
  worktreeRemoved: boolean;
  branchDeleted: boolean;
}

export type RemoveWorktreeOutcome =
  | { kind: "done" }
  | { kind: "needsConfirm"; files: string[]; more: number; hidden: number };

export type DeleteBranchOutcome =
  | { kind: "done"; tip: string }
  | { kind: "needsConfirm"; unmergedCommits: number; tip: string };

export interface Ipc {
  listAgents(): Promise<InstalledAgent[]>;
  /** Tokens and turns per agent and model, computed from the local database. */
  usageSummary(): Promise<UsageRow[]>;
  /** A redacted report of versions, counts and recent failures, kept so a save writes exactly this text. */
  diagnosticsPreview(): Promise<string>;
  /** Writes the previewed report under the data folder and shows it in Finder; resolves to its path. */
  diagnosticsSave(): Promise<string>;
  dataSummary(): Promise<DataSummary>;
  /** Removes the data folder and quits Hearth. */
  deleteAllData(): Promise<void>;
  listProjects(): Promise<Project[]>;
  addProject(path: string): Promise<Project>;
  /** Shows the native folder panel; the path, or null when the user cancels. Grants no access by itself: the path still goes through addProject. */
  chooseFolder(): Promise<string | null>;
  projectRemovalSummary(projectId: ProjectId): Promise<ProjectRemovalSummary>;
  /** Deletes Hearth's records of the project and its threads; the folder and worktrees stay on disk. */
  removeProject(projectId: ProjectId): Promise<void>;
  listThreads(projectId: ProjectId): Promise<ThreadSummary[]>;
  worktreeInfo(projectId: ProjectId): Promise<{ isGit: boolean; base: string | null; reason: string | null }>;
  createThread(projectId: ProjectId, agent: AgentId, base: string | null, parent?: string | null, profileId?: string | null): Promise<ThreadSummary>;
  loadThread(threadId: ThreadId): Promise<ThreadSnapshot>;
  reviewTurns(threadId: ThreadId): Promise<ReviewTurn[]>;
  startWorktreeReview(threadId: ThreadId): Promise<string>;
  /** Counts only; `null` for a thread without a worktree. Holds no review. */
  worktreeDiffStat(threadId: ThreadId): Promise<DiffStat | null>;
  worktreeDiffFiles(threadId: ThreadId, reviewId: string): Promise<WorktreeReview | null>;
  worktreeDiffFile(threadId: ThreadId, reviewId: string, fileId: string): Promise<FileDiff | null>;
  releaseWorktreeReview(threadId: ThreadId, reviewId: string): Promise<void>;
  turnDiffFiles(threadId: ThreadId, turnId: TurnId): Promise<DiffFile[] | null>;
  turnDiffFile(threadId: ThreadId, turnId: TurnId, fileId: string): Promise<FileDiff | null>;
  archiveThread(threadId: ThreadId): Promise<ThreadSummary>;
  restoreThread(threadId: ThreadId): Promise<ThreadSummary>;
  /** What cleanup has already done; null when the thread never had a worktree. */
  cleanupState(threadId: ThreadId): Promise<CleanupState | null>;
  /** Without `discard`, a worktree with uncommitted or ignored files is not removed and `needsConfirm` lists them. */
  removeThreadWorktree(threadId: ThreadId, discard: boolean): Promise<RemoveWorktreeOutcome>;
  /** Without `discard`, a branch with unmerged commits is not deleted and `needsConfirm` counts them. */
  deleteThreadBranch(threadId: ThreadId, discard: boolean): Promise<DeleteBranchOutcome>;
  stagedReview(threadId: ThreadId): Promise<StagedReview>;
  commitStaged(threadId: ThreadId, review: StagedReview, message: string): Promise<CommitResult>;
  /** The hook-changed commit that must be looked at before pushing, if any. */
  pendingPushReview(threadId: ThreadId): Promise<PushReview | null>;
  confirmPushReview(threadId: ThreadId, commit: string): Promise<void>;
  pushBranch(threadId: ThreadId): Promise<PushResult>;
  prDraft(threadId: ThreadId): Promise<PrDraft>;
  /** Asks the thread's agent (a disposable session, nothing stored) to draft the message for all uncommitted changes. */
  draftCommitMessage(threadId: ThreadId): Promise<ShipDraft>;
  /** Asks the thread's agent to draft the pull request title and description. */
  draftPullRequest(threadId: ThreadId): Promise<ShipDraft>;
  /** Stops the draft in flight for the thread, if any. */
  cancelShipDraft(threadId: ThreadId): Promise<void>;
  /** Reuses the branch's pull request or creates one, then shows it in the browser. */
  openPr(threadId: ThreadId, title: string, body: string): Promise<PullRequest>;
  /** Opens, in the browser, the pull request link openPr returned for this thread; the URL never comes from the page. */
  openPullRequest(threadId: ThreadId): Promise<void>;
  listThreadModels(threadId: ThreadId): Promise<ThreadModels>;
  setThreadModel(threadId: ThreadId, modelId: string): Promise<ThreadSummary>;
  agentProfiles(agent: AgentId): Promise<AgentProfiles>;
  /** Replaces the agent's profiles and default (validated; an empty id gets a new one). Returns what was saved. */
  saveAgentProfiles(agent: AgentId, profiles: AgentProfile[], defaultProfile: string | null): Promise<AgentProfiles>;
  /** Builds an editable preamble for continuing under another profile of the same agent (null or "" = the default login); starts nothing. Refused when the thread already runs under that profile. */
  draftProfileSwitch(threadId: ThreadId, profileId: string | null): Promise<HandoffDraft>;
  /** Starts a new session under that profile and sends `text` as its first turn. The transcript stays. */
  startProfileSwitch(threadId: ThreadId, profileId: string | null, text: string): Promise<ThreadSummary>;
  /** Builds an editable preamble locally; starts nothing. */
  draftHandoff(threadId: ThreadId, target: AgentId): Promise<HandoffDraft>;
  /** Switches the thread to `target` and sends `text` as its first turn there. */
  startHandoff(threadId: ThreadId, target: AgentId, text: string): Promise<ThreadSummary>;
  /** Resolves with the thread as it is once the turn started (title, model). */
  sendMessage(threadId: ThreadId, input: UserInput): Promise<ThreadSummary>;
  answerApproval(
    threadId: ThreadId,
    approvalId: ApprovalId,
    decision: ApprovalDecision,
  ): Promise<void>;
  cancelTurn(threadId: ThreadId): Promise<void>;
  /** Subscribe to the `thread-event` channel; returns the unsubscribe function. */
  onThreadEvent(handler: (payload: ThreadEventPayload) => void): () => void;
}
