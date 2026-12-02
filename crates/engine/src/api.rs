//! The engine's public types. Field names match `apps/desktop/src/ipc/contract.ts`.

use hearth_core::store::StoreError;
pub use hearth_core::store::UsageRow;
use hearth_protocol::{AgentEvent, AgentId, ProjectId, ThreadId, TurnId, UserInput};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummary {
    pub id: ThreadId,
    pub project_id: ProjectId,
    pub title: String,
    pub agent: AgentId,
    pub model: String,
    pub branch: Option<String>,
    pub archived: bool,
    /// The thread whose hand-off created this one.
    pub parent_thread_id: Option<ThreadId>,
    /// The profile the current session runs under; `None` is the agent's own
    /// default login.
    pub profile: Option<ProfileRef>,
}

/// A profile as a thread shows it. A deleted profile keeps its id and reads
/// "Removed profile".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRef {
    pub id: String,
    pub label: String,
    /// True when the profile is no longer in settings; `label` is then display text only.
    pub removed: bool,
}

/// One saved profile: a user-chosen label and the agent's config folder, kept
/// as typed (a `~/` start is expanded as text). Hearth never opens the folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    /// A random local row key; empty on a new row (the engine fills it in).
    #[serde(default)]
    pub id: String,
    pub label: String,
    pub config_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfiles {
    pub profiles: Vec<AgentProfile>,
    /// `None` is the agent's own default login.
    pub default_profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    pub is_git: bool,
    pub base: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AgentStatus {
    Ready,
    Missing,
    Unsupported { version: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledAgent {
    pub id: AgentId,
    pub label: &'static str,
    pub status: AgentStatus,
    pub remembers_approvals: bool,
    /// Whether the agent can run under a profile (a separate login folder).
    pub supports_profiles: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    pub resolved_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadModels {
    pub choices: Vec<ModelChoice>,
    pub selected: Option<String>,
    pub current: Option<String>,
}

/// An assistant turn available for review, including turns without retained snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewTurn {
    pub turn_id: TurnId,
    pub label: String,
    pub available: bool,
}

/// A subject line and body an agent drafted for a commit or a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShipDraft {
    pub title: String,
    pub body: String,
}

/// An editable hand-off preamble for switching a thread to another agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffDraft {
    pub thread_id: ThreadId,
    pub source_agent: AgentId,
    pub target_agent: AgentId,
    pub text: String,
}

/// A captured review of a thread's current working copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeReview {
    pub id: String,
    pub files: Vec<hearth_core::snapshot::DiffFile>,
}

/// One user message and the agent events it produced, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSnapshot {
    pub turn_id: TurnId,
    pub agent: AgentId,
    pub model: String,
    pub input: UserInput,
    pub events: Vec<AgentEvent>,
    /// The approvals of this turn that have an answer (the user's, or Hearth's own).
    pub approvals: Vec<ApprovalAnswer>,
}

/// An answered approval: what the UI shows in place of the Allow / Deny buttons.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalAnswer {
    pub approval_id: hearth_protocol::ApprovalId,
    pub decision: hearth_protocol::ApprovalDecision,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSnapshot {
    pub thread: ThreadSummary,
    pub turns: Vec<TurnSnapshot>,
    /// The `seq` of the newest event in `turns`; the UI drops live events at or below it.
    pub last_seq: u64,
}

/// Payload of the `thread-event` channel. `seq` increases per thread.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEventPayload {
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    pub seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub event: AgentEvent,
    /// Set on an approval request that Hearth answered itself (its own tool, or a rule
    /// for this thread): the UI marks the block answered without a click.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_answer: Option<ApprovalAnswer>,
}

/// Where live events go (the app turns them into `thread-event` emits).
pub trait EventSink: Send + Sync {
    fn emit(&self, payload: ThreadEventPayload);
}

/// A message safe to show the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineError(pub String);

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

impl From<StoreError> for EngineError {
    fn from(e: StoreError) -> Self {
        Self(e.to_string())
    }
}

impl From<&str> for EngineError {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<String> for EngineError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub url: String,
    /// False when the branch already had a pull request that was reused.
    pub created: bool,
}

/// How far an archived thread's cleanup has got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupState {
    pub path: String,
    pub worktree_removed: bool,
    pub branch_deleted: bool,
}

/// Result of removing a thread's worktree. `NeedsConfirm` means nothing was removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RemoveWorktreeOutcome {
    Done,
    NeedsConfirm {
        files: Vec<String>,
        more: usize,
        hidden: usize,
    },
}

/// Result of deleting a thread's branch. `NeedsConfirm` means nothing was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DeleteBranchOutcome {
    Done {
        tip: String,
    },
    NeedsConfirm {
        unmerged_commits: usize,
        tip: String,
    },
}

/// What removing a project from Hearth deletes and leaves on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRemovalSummary {
    pub name: String,
    pub path: String,
    pub thread_count: usize,
    /// Thread worktrees that stay on disk.
    pub worktrees: Vec<String>,
}

/// What "Delete all Hearth data" removes and what it leaves in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSummary {
    pub data_dir: String,
    pub size_bytes: u64,
    /// Project folders Hearth does not remove.
    pub projects: Vec<String>,
    /// Worktrees Hearth made and does not remove.
    pub worktrees: Vec<String>,
}
