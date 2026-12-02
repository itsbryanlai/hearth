//! Agent-drafted commit messages and pull request text (spec 4.5).
//!
//! A draft runs in its own disposable session of the thread's agent: nothing
//! reaches the transcript or the store, every permission request is denied,
//! and the session ends with the call.

use super::{Engine, Inner, lock};
use crate::agents::{AgentSession, StreamItem};
use crate::api::{EngineError, ShipDraft};
use hearth_protocol::{AgentEvent, ApprovalDecision, ThreadId, UserInput};
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// What an agent is shown of the diff or the branch, in bytes.
const CONTEXT_LIMIT: usize = 24 * 1024;
const DRAFT_TIMEOUT: Duration = Duration::from_secs(120);
const RECENT_REQUESTS: usize = 5;

#[derive(Clone, Copy)]
enum Kind {
    Commit,
    PullRequest,
}

/// The thread's draft slot; freed on every exit path.
struct Slot<'a>(&'a Inner, &'a ThreadId);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        lock(&self.0.drafts).remove(self.1);
    }
}

impl Engine {
    /// A commit message for what is staged, drafted by the thread's agent.
    pub async fn draft_commit_message(&self, thread: &ThreadId) -> Result<ShipDraft, EngineError> {
        self.draft_ship_text(thread, Kind::Commit).await
    }

    /// A pull request title and description for the commits ahead of the base.
    pub async fn draft_pull_request(&self, thread: &ThreadId) -> Result<ShipDraft, EngineError> {
        self.draft_ship_text(thread, Kind::PullRequest).await
    }

    /// Stops the thread's draft in flight, if any; its call then fails.
    pub fn cancel_ship_draft(&self, thread: &ThreadId) {
        if let Some(stop) = lock(&self.inner.drafts).get(thread) {
            stop.notify_one();
        }
    }

    async fn draft_ship_text(&self, id: &ThreadId, kind: Kind) -> Result<ShipDraft, EngineError> {
        let (thread, session, selected) = self.thread_session(id)?;
        if lock(&self.inner.work).contains_key(id) {
            return Err("Wait for the current turn or model operation to finish.".into());
        }
        let stop = Arc::new(Notify::new());
        match lock(&self.inner.drafts).entry(id.clone()) {
            Entry::Occupied(_) => {
                return Err("A draft is already in progress for this thread.".into());
            }
            Entry::Vacant(entry) => entry.insert(stop.clone()),
        };
        let _slot = Slot(&self.inner, id);

        let cwd = self.git_checkout(id)?;
        let requests = self.recent_requests(id)?;
        let home = self.inner.home.clone();
        let base = thread.base_ref.clone();
        let context = tokio::task::spawn_blocking(move || match kind {
            Kind::Commit => hearth_core::git::staged_context(&cwd, &home, CONTEXT_LIMIT),
            Kind::PullRequest => {
                hearth_core::git::branch_context(&cwd, &home, base.as_deref(), CONTEXT_LIMIT)
            }
        })
        .await
        .map_err(|e| EngineError(e.to_string()))?
        .map_err(EngineError)?;
        let prompt = prompt_for(kind, &requests, &context);

        let registered = self.registration(&session.agent)?;
        let passthrough = self.passthrough_names(registered.adapter.passthrough())?;
        let profile_dir = self.profile_dir(registered, &session)?;
        let cwd = std::path::PathBuf::from(&thread.cwd);
        let work = async {
            let opened = tokio::time::timeout(
                Duration::from_secs(30),
                registered.adapter.open_session(
                    &cwd,
                    None,
                    &passthrough,
                    None,
                    profile_dir.as_deref(),
                ),
            )
            .await
            .map_err(|_| EngineError("The agent did not open a session.".into()))?
            .map_err(EngineError)?;
            let process = opened.session;
            if let Some(choice) = selected
                .as_deref()
                .and_then(|id| process.models().iter().find(|choice| choice.id == id))
            {
                // A model that cannot be applied just means the agent's default is used.
                let _ =
                    tokio::time::timeout(Duration::from_secs(20), process.set_model(choice)).await;
            }
            collect_text(process.as_ref(), prompt).await
        };
        // Dropping the work ends the session's process, on timeout and stop alike.
        let text = tokio::select! {
            done = tokio::time::timeout(DRAFT_TIMEOUT, work) => done
                .map_err(|_| EngineError("The agent did not finish the draft.".into()))??,
            () = stop.notified() => return Err("The draft was stopped.".into()),
        };
        parse_draft(&text).ok_or_else(|| "The agent returned no draft.".into())
    }

    /// First lines of the thread's latest user messages, oldest first.
    fn recent_requests(&self, id: &ThreadId) -> Result<Vec<String>, EngineError> {
        let snapshot = self.load_thread(id)?;
        let mut titles: Vec<String> = snapshot
            .turns
            .iter()
            .filter_map(|turn| {
                let UserInput::Text { text } = &turn.input;
                let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
                Some(line.chars().take(120).collect())
            })
            .collect();
        let skip = titles.len().saturating_sub(RECENT_REQUESTS);
        Ok(titles.split_off(skip))
    }
}

/// Sends the prompt and gathers the assistant's prose. Every permission
/// request is denied: the answer must come from the supplied context.
async fn collect_text(process: &dyn AgentSession, prompt: String) -> Result<String, EngineError> {
    let mut stream = process
        .prompt(UserInput::Text { text: prompt })
        .await
        .map_err(EngineError)?;
    let mut text = String::new();
    loop {
        match std::future::poll_fn(|cx| stream.poll_next(cx)).await {
            Some(StreamItem::Event(item)) => match item.event {
                AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                AgentEvent::ApprovalRequest { request } => {
                    process
                        .answer_approval(&request, ApprovalDecision::Deny)
                        .await
                        .map_err(EngineError)?;
                }
                AgentEvent::Error { message } => return Err(EngineError(message)),
                AgentEvent::TurnEnd { .. } => break,
                _ => {}
            },
            Some(StreamItem::Failed(message)) => return Err(EngineError(message)),
            Some(StreamItem::Session { .. }) => {}
            None => break,
        }
    }
    Ok(text)
}

fn prompt_for(kind: Kind, requests: &[String], context: &str) -> String {
    let (task, shape) = match kind {
        Kind::Commit => (
            "Write the Git commit message for the staged changes below.",
            "The first line is the subject: at most 72 characters, Conventional Commits style such as `fix(scope): summary`.",
        ),
        Kind::PullRequest => (
            "Write the pull request title and description for the commits below.",
            "The first line is the title: at most 72 characters, Conventional Commits style such as `fix(scope): summary`.",
        ),
    };
    let mut prompt = format!(
        "{task} Answer from the context below only. Do not use any tools or read any files.\n\
         Reply with plain text only. {shape} Then a blank line, then a short body that says what changed and why. \
         No code fences, no quotation marks around the text, no preamble.\n\n"
    );
    if !requests.is_empty() {
        prompt.push_str("What the user asked for in this thread (latest last):\n");
        for request in requests {
            prompt.push_str(&format!("- {request}\n"));
        }
        prompt.push('\n');
    }
    prompt.push_str(context);
    prompt
}

/// The agent's plain text as a subject and body: surrounding code fences and
/// quotes are dropped, the first line is the subject.
fn parse_draft(raw: &str) -> Option<ShipDraft> {
    let mut text = raw.trim();
    if let Some(rest) = text.strip_prefix("```") {
        let rest = rest.split_once('\n').map_or("", |(_, rest)| rest);
        text = rest.trim_end().strip_suffix("```").unwrap_or(rest).trim();
    }
    for quote in ['"', '\'', '`'] {
        if text.len() > 1 && text.starts_with(quote) && text.ends_with(quote) {
            text = text[1..text.len() - 1].trim();
            break;
        }
    }
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    let title = title.trim();
    (!title.is_empty()).then(|| ShipDraft {
        title: title.to_owned(),
        body: body.trim().to_owned(),
    })
}
