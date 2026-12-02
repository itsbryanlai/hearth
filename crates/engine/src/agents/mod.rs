//! Per-agent detection and spawn policy.

pub mod claude;
pub mod qwen;

use crate::api::{AgentStatus, ModelChoice};

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use hearth_protocol::{AgentEvent, AgentId, ApprovalDecision, ApprovalRequest, UserInput};
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub type AgentFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub struct AgentItem {
    pub event: AgentEvent,
    pub raw: Value,
}

pub enum StreamItem {
    Event(AgentItem),
    Session { external_id: String, model: String },
    Failed(String),
}

pub trait AgentStream: Send {
    fn poll_next(&mut self, cx: &mut std::task::Context<'_>)
    -> std::task::Poll<Option<StreamItem>>;
}

pub struct Registration {
    pub id: AgentId,
    pub label: &'static str,
    pub adapter: Arc<dyn AgentAdapter>,
}

pub struct EnvPassthrough {
    pub key: &'static str,
    pub defaults: &'static [&'static str],
}

pub struct OpenSession {
    pub session: Arc<dyn AgentSession>,
    pub external_id: Option<String>,
    pub model: Option<String>,
}

/// The tools of Hearth's own MCP server; an agent auto-allows exactly these.
pub const HEARTH_MCP_TOOLS: [&str; 2] = ["handoff", "thread_info"];

/// A local stdio MCP server the agent is told about for one session.
#[derive(Clone, PartialEq, Eq)]
pub struct McpServerSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Environment for the helper process. Carries the session token, which must
    /// never appear in `args` (any same-user process can read argv).
    pub env: Vec<(String, String)>,
    /// A file in the bridge's private (0700) folder where an adapter may write its
    /// MCP config when that config carries `env`. The bridge removes it with the session.
    pub config_path: std::path::PathBuf,
}

pub trait AgentAdapter: Send + Sync {
    fn availability(&self) -> AgentFuture<'_, AgentStatus>;

    fn passthrough(&self) -> Option<EnvPassthrough> {
        None
    }

    fn remembers_approvals(&self) -> bool {
        false
    }

    /// The environment variable this agent reads its config folder from, if it
    /// can run under a profile. The name stays inside the adapter's own
    /// spawn code; the engine only learns that profiles are supported.
    fn profile_env(&self) -> Option<&'static str> {
        None
    }

    fn open_session<'a>(
        &'a self,
        cwd: &'a Path,
        resume_id: Option<&'a str>,
        passthrough: &'a [String],
        mcp: Option<&'a McpServerSpec>,
        profile_dir: Option<&'a Path>,
    ) -> AgentFuture<'a, Result<OpenSession, String>>;
}

pub trait AgentSession: Send + Sync {
    fn prompt(&self, input: UserInput) -> AgentFuture<'_, Result<Box<dyn AgentStream>, String>>;

    fn models(&self) -> &[ModelChoice] {
        &[]
    }

    fn set_model<'a>(
        &'a self,
        _choice: &'a ModelChoice,
    ) -> AgentFuture<'a, Result<String, String>> {
        Box::pin(async { Err("This agent does not support changing models.".into()) })
    }

    fn reopen_after_forced_end(&self) -> bool {
        false
    }

    fn turn_completed(&self);

    /// Whether this permission request is the agent asking to call a tool of
    /// Hearth's own MCP server (`server`, one of `HEARTH_MCP_TOOLS`), in the agent's own naming. Hearth
    /// answers those itself, so the user sees only Hearth's single prompt. An
    /// agent that cannot tell reliably says no and keeps its own prompt.
    fn is_own_mcp_request(&self, _request: &ApprovalRequest, _server: &str) -> bool {
        false
    }

    fn answer_approval<'a>(
        &'a self,
        request: &'a ApprovalRequest,
        decision: ApprovalDecision,
    ) -> AgentFuture<'a, Result<(), String>>;
    fn cancel(&self) -> AgentFuture<'_, Result<(), String>>;
}

fn login_shell_output(shell: &Path, home: &Path, script: &str) -> Option<String> {
    let mut cmd = Command::new(shell);
    cmd.args(["-lc", script])
        .env_clear()
        .env("HOME", home)
        .env("SHELL", shell);
    for name in ["USER", "LOGNAME"] {
        if let Ok(v) = std::env::var(name) {
            cmd.env(name, v);
        }
    }
    run_limited(cmd, Duration::from_secs(10))
}

/// Runs a command with a time limit; stdout on success, `None` otherwise.
fn run_limited(cmd: Command, limit: Duration) -> Option<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async move {
        let mut command = tokio::process::Command::from(cmd);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(limit, command.output())
            .await
            .ok()?
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    })
}

/// Env values can hold the session token, so they never print.
impl std::fmt::Debug for McpServerSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<_> = self.env.iter().map(|(k, _)| (k, "<redacted>")).collect();
        f.debug_struct("McpServerSpec")
            .field("name", &self.name)
            .field("command", &self.command)
            .field("args", &self.args)
            .field("env", &names)
            .field("config_path", &self.config_path)
            .finish()
    }
}
