//! Hearth's engine: owns the store, the file-access guard and one live agent
//! session per thread, and exposes the UI's operations. It has no UI
//! framework dependency; the app supplies an [`EventSink`].

pub mod agents;
mod api;
mod coalesce;
mod engine;

pub use api::{
    AgentProfile, AgentProfiles, AgentStatus, ApprovalAnswer, CleanupState, DataSummary,
    DeleteBranchOutcome, EngineError, EventSink, HandoffDraft, InstalledAgent, ProfileRef, Project,
    ProjectRemovalSummary, PullRequest, RemoveWorktreeOutcome, ReviewTurn, ShipDraft,
    ThreadEventPayload, ThreadModels, ThreadSnapshot, ThreadSummary, TurnSnapshot, UsageRow,
    WorktreeInfo, WorktreeReview,
};
pub use engine::{DiagnosticsConfig, Engine, EngineConfig, ShipConfig};

pub use hearth_core::snapshot::{
    DiffFile, DiffHunk, DiffRow, DiffRowKind, DiffStat, FileDiff, SplitRow,
};
