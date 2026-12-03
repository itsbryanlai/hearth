import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  THREAD_EVENT_CHANNEL,
  type Ipc,
  type ThreadEventPayload,
} from "./contract";

export function createTauriIpc(): Ipc {
  return {
    listAgents: () => invoke("list_agents"),
    usageSummary: () => invoke("usage_summary"),
    diagnosticsPreview: () => invoke("diagnostics_preview"),
    diagnosticsSave: () => invoke("diagnostics_save"),
    dataSummary: () => invoke("data_summary"),
    deleteAllData: () => invoke("delete_all_data"),
    listProjects: () => invoke("list_projects"),
    addProject: (path) => invoke("add_project", { path }),
    chooseFolder: () => invoke("choose_folder"),
    projectRemovalSummary: (projectId) => invoke("project_removal_summary", { projectId }),
    removeProject: (projectId) => invoke("remove_project", { projectId }),
    listThreads: (projectId) => invoke("list_threads", { projectId }),
    worktreeInfo: (projectId) => invoke("worktree_info", { projectId }),
    createThread: (projectId, agent, base, parent, profileId) =>
      invoke("create_thread", { projectId, agent, base, parent, profileId }),
    loadThread: (threadId) => invoke("load_thread", { threadId }),
    reviewTurns: (threadId) => invoke("review_turns", { threadId }),
    startWorktreeReview: (threadId) => invoke("start_worktree_review", { threadId }),
    worktreeDiffStat: (threadId) => invoke("worktree_diff_stat", { threadId }),
    worktreeDiffFiles: (threadId, reviewId) => invoke("worktree_diff_files", { threadId, reviewId }),
    worktreeDiffFile: (threadId, reviewId, fileId) => invoke("worktree_diff_file", { threadId, reviewId, fileId }),
    releaseWorktreeReview: (threadId, reviewId) => invoke("release_worktree_review", { threadId, reviewId }),
    turnDiffFiles: (threadId, turnId) => invoke("turn_diff_files", { threadId, turnId }),
    turnDiffFile: (threadId, turnId, fileId) => invoke("turn_diff_file", { threadId, turnId, fileId }),
    archiveThread: (threadId) => invoke("archive_thread", { threadId }),
    restoreThread: (threadId) => invoke("restore_thread", { threadId }),
    cleanupState: (threadId) => invoke("cleanup_state", { threadId }),
    removeThreadWorktree: (threadId, discard) => invoke("remove_thread_worktree", { threadId, discard }),
    deleteThreadBranch: (threadId, discard) => invoke("delete_thread_branch", { threadId, discard }),
    stagedReview: (threadId) => invoke("staged_review", { threadId }),
    commitStaged: (threadId, review, message) => invoke("commit_staged", { threadId, review, message }),
    pendingPushReview: (threadId) => invoke("pending_push_review", { threadId }),
    confirmPushReview: (threadId, commit) => invoke("confirm_push_review", { threadId, commit }),
    pushBranch: (threadId) => invoke("push_branch", { threadId }),
    prDraft: (threadId) => invoke("pr_draft", { threadId }),
    draftCommitMessage: (threadId) => invoke("draft_commit_message", { threadId }),
    draftPullRequest: (threadId) => invoke("draft_pull_request", { threadId }),
    cancelShipDraft: (threadId) => invoke("cancel_ship_draft", { threadId }),
    openPr: (threadId, title, body) => invoke("open_pr", { threadId, title, body }),
    openPullRequest: (threadId) => invoke("open_pull_request", { threadId }),
    listThreadModels: (threadId) => invoke("list_thread_models", { threadId }),
    setThreadModel: (threadId, modelId) => invoke("set_thread_model", { threadId, modelId }),
    agentProfiles: (agent) => invoke("agent_profiles", { agent }),
    saveAgentProfiles: (agent, profiles, defaultProfile) => invoke("save_agent_profiles", { agent, profiles, defaultProfile }),
    draftProfileSwitch: (threadId, profileId) => invoke("draft_profile_switch", { threadId, profileId }),
    startProfileSwitch: (threadId, profileId, text) => invoke("start_profile_switch", { threadId, profileId, text }),
    draftHandoff: (threadId, target) => invoke("draft_handoff", { threadId, target }),
    startHandoff: (threadId, target, text) => invoke("start_handoff", { threadId, target, text }),
    sendMessage: (threadId, input) =>
      invoke("send_message", { threadId, input }),
    answerApproval: (threadId, approvalId, decision) =>
      invoke("answer_approval", { threadId, approvalId, decision }),
    cancelTurn: (threadId) => invoke("cancel_turn", { threadId }),
    onThreadEvent(handler) {
      let live = true;
      let unlisten: (() => void) | undefined;
      void listen<ThreadEventPayload>(THREAD_EVENT_CHANNEL, (e) =>
        handler(e.payload),
      ).then((fn) => {
        if (live) unlisten = fn;
        else fn();
      });
      return () => {
        live = false;
        unlisten?.();
      };
    },
  };
}
