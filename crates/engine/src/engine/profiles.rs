//! Agent profiles: a user-named label plus the agent's config folder.
//!
//! Privacy: a folder path is only ever text here. It is validated as a string,
//! stored as the user typed it (a leading `~/` expanded against Hearth's home
//! as text) and handed to the adapter as a path value. Nothing opens, stats,
//! lists, canonicalizes or watches it.

use super::{Engine, RunningTurn, ThreadWork, lock};
use crate::api::{
    AgentProfile, AgentProfiles, EngineError, HandoffDraft, ProfileRef, ThreadSummary,
};
use hearth_core::store::{self, Store, ThreadStatus};
use hearth_protocol::{AgentId, ProjectId, ThreadId, UserInput};
use serde_json::{Value, json};
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const REMOVED_LABEL: &str = "Removed profile";
fn removed_message(label: &str) -> String {
    format!("This thread used a {label} profile that was removed. Choose a profile to continue.")
}

fn agent_key(agent: &AgentId) -> String {
    String::from(agent.clone())
}

fn profiles_key(agent: &AgentId) -> String {
    format!("agents.{}.profiles", agent_key(agent))
}

fn default_key(agent: &AgentId) -> String {
    format!("agents.{}.defaultProfile", agent_key(agent))
}

fn last_key(project: &ProjectId, agent: &AgentId) -> String {
    format!("project.{}.lastProfile.{}", project.0, agent_key(agent))
}

pub(super) fn load_profiles(store: &Store, agent: &AgentId) -> Vec<AgentProfile> {
    store
        .get_setting(&profiles_key(agent))
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

fn load_default(store: &Store, agent: &AgentId) -> Option<String> {
    match store.get_setting(&default_key(agent)) {
        Ok(Some(Value::String(id))) => Some(id),
        _ => None,
    }
}

/// The profile a session row names, as a thread shows it.
pub(super) fn profile_ref(
    store: &Store,
    session: Option<&store::AgentSession>,
) -> Option<ProfileRef> {
    let session = session?;
    let id = session.profile_id.as_ref()?;
    let found = load_profiles(store, &session.agent)
        .into_iter()
        .find(|p| &p.id == id);
    Some(ProfileRef {
        id: id.clone(),
        removed: found.is_none(),
        label: found.map_or_else(|| REMOVED_LABEL.to_owned(), |p| p.label),
    })
}

/// `resolve_new` with a preference: the profile an earlier session of the same
/// agent ran under (`Some(None)` = the default login), if it still exists.
pub(super) fn resolve_preferred(
    store: &Store,
    supports: bool,
    project: &ProjectId,
    agent: &AgentId,
    preferred: Option<Option<String>>,
) -> Result<Option<String>, EngineError> {
    if supports {
        match preferred {
            Some(None) => return Ok(None),
            Some(Some(id)) if load_profiles(store, agent).iter().any(|p| p.id == id) => {
                return Ok(Some(id));
            }
            _ => {}
        }
    }
    resolve_new(store, supports, project, agent, None)
}

/// The profile a new session runs under. `requested`: `None` = the project's
/// last choice for this agent, else the agent's default; `Some("")` = the
/// agent's own default login; `Some(id)` = that profile. Agents without the
/// capability always get `None`.
pub(super) fn resolve_new(
    store: &Store,
    supports: bool,
    project: &ProjectId,
    agent: &AgentId,
    requested: Option<&str>,
) -> Result<Option<String>, EngineError> {
    if !supports {
        return match requested {
            None | Some("") => Ok(None),
            Some(_) => Err("This agent does not support profiles.".into()),
        };
    }
    let profiles = load_profiles(store, agent);
    let known = |id: &str| profiles.iter().any(|p| p.id == id);
    match requested {
        Some("") => Ok(None),
        Some(id) if known(id) => Ok(Some(id.to_owned())),
        Some(_) => Err("That profile no longer exists.".into()),
        None => {
            let last = match store.get_setting(&last_key(project, agent)) {
                Ok(Some(Value::String(id))) => Some(id),
                _ => None,
            };
            Ok(match last {
                Some(id) if id.is_empty() => None,
                Some(id) if known(&id) => Some(id),
                _ => load_default(store, agent).filter(|id| known(id)),
            })
        }
    }
}

/// The folder a session's profile names. A profile that was deleted refuses
/// with a plain message; no agent is started.
pub(super) fn dir_for_session(
    store: &Store,
    session: &store::AgentSession,
    agent_label: &str,
) -> Result<Option<PathBuf>, EngineError> {
    let Some(id) = session.profile_id.as_deref() else {
        return Ok(None);
    };
    load_profiles(store, &session.agent)
        .into_iter()
        .find(|p| p.id == id)
        .map(|p| Some(PathBuf::from(p.config_dir)))
        .ok_or_else(|| EngineError(removed_message(agent_label)))
}

fn validate(home: &Path, profiles: Vec<AgentProfile>) -> Result<Vec<AgentProfile>, EngineError> {
    let mut out: Vec<AgentProfile> = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let label = profile.label.trim().to_owned();
        if label.is_empty() {
            return Err("Enter a name for the profile.".into());
        }
        if out
            .iter()
            .any(|p| p.label.to_lowercase() == label.to_lowercase())
        {
            return Err(format!("Another profile is already named {label}.").into());
        }
        let dir = profile.config_dir.trim();
        if dir.chars().any(char::is_control) {
            return Err("The folder path is not valid.".into());
        }
        let dir = if let Some(rest) = dir.strip_prefix("~/") {
            // Text only: the home folder's path joined with what follows.
            format!("{}/{}", home.to_string_lossy().trim_end_matches('/'), rest)
        } else if dir.starts_with('/') {
            dir.to_owned()
        } else {
            return Err("The folder must be a full path, starting with / or ~/.".into());
        };
        let home_text = home.to_string_lossy();
        let home_text = home_text.trim_end_matches('/');
        let bare = dir.trim_end_matches('/');
        if bare.is_empty()
            || bare == "~"
            || bare == home_text
            || dir.split('/').any(|part| part == "..")
        {
            return Err("Choose a separate folder for the profile, with no .. in it.".into());
        }
        let id = if profile.id.is_empty() {
            uuid::Uuid::new_v4().simple().to_string()
        } else {
            profile.id
        };
        if out.iter().any(|p| p.id == id) {
            return Err("Two profiles share an id.".into());
        }
        out.push(AgentProfile {
            id,
            label,
            config_dir: dir,
        });
    }
    Ok(out)
}

impl Engine {
    fn supports_profiles(&self, agent: &AgentId) -> Result<bool, EngineError> {
        Ok(self.registration(agent)?.adapter.profile_env().is_some())
    }

    pub fn agent_profiles(&self, agent: &AgentId) -> Result<AgentProfiles, EngineError> {
        self.registration(agent)?;
        let store = lock(&self.inner.store);
        let profiles = load_profiles(&store, agent);
        let default_profile =
            load_default(&store, agent).filter(|id| profiles.iter().any(|p| &p.id == id));
        Ok(AgentProfiles {
            profiles,
            default_profile,
        })
    }

    /// Replaces the agent's profiles and default. Deleting a profile that
    /// sessions use is allowed: those threads refuse to resume until another
    /// profile is chosen. Returns what was saved (ids filled in).
    pub fn save_agent_profiles(
        &self,
        agent: &AgentId,
        profiles: Vec<AgentProfile>,
        default_profile: Option<String>,
    ) -> Result<AgentProfiles, EngineError> {
        if !self.supports_profiles(agent)? {
            return Err("This agent does not support profiles.".into());
        }
        let profiles = validate(&self.inner.home, profiles)?;
        {
            let store = lock(&self.inner.store);
            for old in load_profiles(&store, agent) {
                if let Some(new) = profiles.iter().find(|p| p.id == old.id)
                    && new.config_dir != old.config_dir
                    && store.profile_in_use(agent, &old.id)?
                {
                    return Err(format!(
                        "Profile {} is used by threads; add a new profile for another folder.",
                        old.label
                    )
                    .into());
                }
            }
        }
        let default_profile = default_profile.filter(|id| !id.is_empty());
        if let Some(id) = &default_profile
            && !profiles.iter().any(|p| &p.id == id)
        {
            return Err("The default profile is not in the list.".into());
        }
        let mut store = lock(&self.inner.store);
        let list = serde_json::to_value(&profiles).map_err(|e| EngineError(e.to_string()))?;
        store.set_setting(&profiles_key(agent), &list)?;
        store.set_setting(
            &default_key(agent),
            &default_profile.clone().map_or(Value::Null, Value::String),
        )?;
        Ok(AgentProfiles {
            profiles,
            default_profile,
        })
    }

    /// Records the choice a new thread made, so the project's next thread starts there.
    pub(super) fn remember_profile(
        &self,
        project: &ProjectId,
        agent: &AgentId,
        profile_id: Option<&str>,
    ) -> Result<(), EngineError> {
        if !self.supports_profiles(agent)? {
            return Ok(());
        }
        lock(&self.inner.store)
            .set_setting(&last_key(project, agent), &json!(profile_id.unwrap_or("")))?;
        Ok(())
    }

    pub(super) fn resolve_profile(
        &self,
        project: &ProjectId,
        agent: &AgentId,
        requested: Option<&str>,
    ) -> Result<Option<String>, EngineError> {
        let supports = self.supports_profiles(agent)?;
        resolve_new(
            &lock(&self.inner.store),
            supports,
            project,
            agent,
            requested,
        )
    }

    /// The profile a switch would move the thread to, or a refusal when it is
    /// the session's own profile already.
    fn switch_target(
        &self,
        thread: &store::Thread,
        session: &store::AgentSession,
        profile_id: Option<&str>,
    ) -> Result<Option<String>, EngineError> {
        if thread.status == ThreadStatus::Archived {
            return Err("This thread is archived.".into());
        }
        let target = self.resolve_profile(
            &thread.project_id,
            &session.agent,
            Some(profile_id.unwrap_or("")),
        )?;
        if target == session.profile_id {
            return Err("This thread already uses that agent and profile.".into());
        }
        Ok(target)
    }

    /// An editable preamble for continuing the thread under another profile of
    /// the same agent; starts nothing.
    pub async fn draft_profile_switch(
        &self,
        id: &ThreadId,
        profile_id: Option<String>,
    ) -> Result<HandoffDraft, EngineError> {
        let (thread, session, _) = self.thread_session(id)?;
        self.switch_target(&thread, &session, profile_id.as_deref())?;
        self.handoff_draft(id, &session, session.agent.clone())
            .await
    }

    /// Starts a new session of the same agent under `profile_id` (`""`/`None`:
    /// the agent's own default login) and sends `text` as its first turn. The
    /// transcript stays; the old session is dropped, never silently reused.
    pub async fn start_profile_switch(
        &self,
        id: &ThreadId,
        profile_id: Option<String>,
        text: String,
    ) -> Result<ThreadSummary, EngineError> {
        if text.trim().is_empty() {
            return Err("The hand-off message is empty.".into());
        }
        let running = Arc::new(RunningTurn::default());
        match lock(&self.inner.work).entry(id.clone()) {
            Entry::Occupied(_) => {
                return Err("Wait for the current turn or model operation to finish.".into());
            }
            Entry::Vacant(entry) => entry.insert(ThreadWork::Turn(running.clone())),
        };
        let started = self
            .switch_profile_and_send(id, profile_id, text, running)
            .await;
        if started.is_err() {
            lock(&self.inner.work).remove(id);
        }
        started
    }

    async fn switch_profile_and_send(
        &self,
        id: &ThreadId,
        profile_id: Option<String>,
        text: String,
        running: Arc<RunningTurn>,
    ) -> Result<ThreadSummary, EngineError> {
        let (thread, session, _) = self.thread_session(id)?;
        let target = self.switch_target(&thread, &session, profile_id.as_deref())?;
        lock(&self.inner.store).switch_profile(id, target.as_deref())?;
        let previous = self.inner.sessions.lock().await.remove(id);
        drop(previous);
        self.remember_profile(&thread.project_id, &session.agent, target.as_deref())?;
        self.start_turn(id, UserInput::Text { text }, running).await
    }
}

impl Engine {
    /// Every saved profile folder, as text, for redaction.
    pub(super) fn profile_dirs(&self) -> Vec<String> {
        let store = lock(&self.inner.store);
        self.inner
            .agents
            .iter()
            .flat_map(|a| load_profiles(&store, &a.id))
            .map(|p| p.config_dir)
            .collect()
    }
}
