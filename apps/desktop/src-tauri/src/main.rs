use hearth_core::git::{CommitResult, PrDraft, PushResult, PushReview, StagedReview};
use hearth_engine::agents::Registration;
use hearth_engine::agents::claude::ClaudeAdapter;
use hearth_engine::agents::qwen::{QwenAdapter, QwenLauncher};
use hearth_engine::{
    DataSummary, DiffFile, DiffStat, Engine, EngineConfig, EventSink, FileDiff, HandoffDraft,
    InstalledAgent, Project, PullRequest, ReviewTurn, ShipConfig, ShipDraft, ThreadEventPayload,
    ThreadModels, ThreadSnapshot, ThreadSummary, UsageRow, WorktreeReview,
};
use hearth_protocol::{
    AgentId, ApprovalDecision, ApprovalId, ProjectId, ThreadId, TurnId, UserInput,
};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

/// The channel the UI listens on (`THREAD_EVENT_CHANNEL` in `ipc/contract.ts`).
const THREAD_EVENT_CHANNEL: &str = "thread-event";

struct TauriSink(tauri::AppHandle);

impl EventSink for TauriSink {
    fn emit(&self, payload: ThreadEventPayload) {
        let _ = self.0.emit(THREAD_EVENT_CHANNEL, payload);
    }
}

fn show<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[tauri::command]
async fn usage_summary(engine: State<'_, Engine>) -> Result<Vec<UsageRow>, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.usage_summary())
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn diagnostics_preview(engine: State<'_, Engine>) -> Result<String, String> {
    engine.diagnostics_preview().await.map_err(show)
}

#[tauri::command]
async fn diagnostics_save(engine: State<'_, Engine>) -> Result<String, String> {
    engine.diagnostics_save().await.map_err(show)
}

#[tauri::command]
async fn data_summary(engine: State<'_, Engine>) -> Result<DataSummary, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.data_summary())
        .await
        .map_err(show)?
        .map_err(show)
}

/// Removes Hearth's data folder, then quits; the next launch starts empty. A
/// refusal (nothing changed) is shown; once the checks passed the app quits
/// whether or not the removal finished, and the next launch starts from what is left.
#[tauri::command]
async fn delete_all_data(app: tauri::AppHandle, engine: State<'_, Engine>) -> Result<(), String> {
    engine.check_delete_all_data().map_err(show)?;
    let _ = engine.delete_all_data().await;
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn list_agents(engine: State<'_, Engine>) -> Result<Vec<InstalledAgent>, String> {
    Ok(engine.list_agents().await)
}

#[tauri::command]
fn list_projects(engine: State<'_, Engine>) -> Result<Vec<Project>, String> {
    engine.list_projects().map_err(show)
}

#[tauri::command]
fn add_project(engine: State<'_, Engine>, path: String) -> Result<Project, String> {
    engine.add_project(&path).map_err(show)
}

#[tauri::command]
fn project_removal_summary(
    engine: State<'_, Engine>,
    project_id: ProjectId,
) -> Result<hearth_engine::ProjectRemovalSummary, String> {
    engine.project_removal_summary(&project_id).map_err(show)
}

#[tauri::command]
async fn remove_project(engine: State<'_, Engine>, project_id: ProjectId) -> Result<(), String> {
    engine.remove_project(&project_id).await.map_err(show)
}

#[tauri::command]
fn list_threads(
    engine: State<'_, Engine>,
    project_id: ProjectId,
) -> Result<Vec<ThreadSummary>, String> {
    engine.list_threads(&project_id).map_err(show)
}

#[tauri::command]
async fn worktree_info(
    engine: State<'_, Engine>,
    project_id: ProjectId,
) -> Result<hearth_engine::WorktreeInfo, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.worktree_info(&project_id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(show)
}

#[tauri::command]
async fn create_thread(
    engine: State<'_, Engine>,
    project_id: ProjectId,
    agent: AgentId,
    base: Option<String>,
    parent: Option<String>,
    profile_id: Option<String>,
) -> Result<ThreadSummary, String> {
    engine
        .create_thread_in_parent(&project_id, agent, base, parent, profile_id)
        .await
        .map_err(show)
}

#[tauri::command]
fn load_thread(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<ThreadSnapshot, String> {
    engine.load_thread(&thread_id).map_err(show)
}

#[tauri::command]
fn review_turns(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<Vec<ReviewTurn>, String> {
    engine.review_turns(&thread_id).map_err(show)
}

#[tauri::command]
async fn turn_diff_files(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    turn_id: TurnId,
) -> Result<Option<Vec<DiffFile>>, String> {
    engine
        .turn_diff_files(&thread_id, &turn_id)
        .await
        .map_err(show)
}

#[tauri::command]
async fn turn_diff_file(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    turn_id: TurnId,
    file_id: String,
) -> Result<Option<FileDiff>, String> {
    engine
        .turn_diff_file(&thread_id, &turn_id, &file_id)
        .await
        .map_err(show)
}

#[tauri::command]
fn start_worktree_review(engine: State<'_, Engine>, thread_id: ThreadId) -> String {
    engine.start_worktree_review(&thread_id)
}

#[tauri::command]
async fn worktree_diff_stat(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<Option<DiffStat>, String> {
    engine.worktree_diff_stat(&thread_id).await.map_err(show)
}

#[tauri::command]
async fn worktree_diff_files(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    review_id: String,
) -> Result<Option<WorktreeReview>, String> {
    engine
        .worktree_diff_files(&thread_id, &review_id)
        .await
        .map_err(show)
}

#[tauri::command]
async fn worktree_diff_file(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    review_id: String,
    file_id: String,
) -> Result<Option<FileDiff>, String> {
    engine
        .worktree_diff_file(&thread_id, &review_id, &file_id)
        .await
        .map_err(show)
}

#[tauri::command]
async fn release_worktree_review(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    review_id: String,
) -> Result<(), String> {
    engine.release_worktree_review(&thread_id, &review_id).await;
    Ok(())
}

#[tauri::command]
async fn archive_thread(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<ThreadSummary, String> {
    engine.archive_thread(&thread_id).await.map_err(show)
}

#[tauri::command]
async fn restore_thread(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<ThreadSummary, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.restore_thread(&thread_id))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn staged_review(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<StagedReview, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.staged_review(&thread_id))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
fn cleanup_state(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<Option<hearth_engine::CleanupState>, String> {
    engine.cleanup_state(&thread_id).map_err(show)
}

#[tauri::command]
async fn remove_thread_worktree(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    discard: bool,
) -> Result<hearth_engine::RemoveWorktreeOutcome, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.remove_thread_worktree(&thread_id, discard))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn delete_thread_branch(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    discard: bool,
) -> Result<hearth_engine::DeleteBranchOutcome, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.delete_thread_branch(&thread_id, discard))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn commit_staged(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    review: StagedReview,
    message: String,
) -> Result<CommitResult, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.commit_staged(&thread_id, &review, &message)
    })
    .await
    .map_err(show)?
    .map_err(show)
}

#[tauri::command]
async fn pending_push_review(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<Option<PushReview>, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.pending_push_review(&thread_id))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn confirm_push_review(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    commit: String,
) -> Result<(), String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.confirm_push_review(&thread_id, &commit))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn push_branch(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<PushResult, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.push_branch(&thread_id))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn pr_draft(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<PrDraft, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.pr_draft(&thread_id))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn draft_commit_message(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<ShipDraft, String> {
    let engine = engine.inner().clone();
    engine.draft_commit_message(&thread_id).await.map_err(show)
}

#[tauri::command]
async fn draft_pull_request(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<ShipDraft, String> {
    let engine = engine.inner().clone();
    engine.draft_pull_request(&thread_id).await.map_err(show)
}

#[tauri::command]
async fn cancel_ship_draft(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<(), String> {
    engine.cancel_ship_draft(&thread_id);
    Ok(())
}

/// Shows the native folder panel and returns the choice, or None on cancel.
/// The panel grants nothing: the path still goes through `add_project` and its guard.
#[tauri::command]
async fn choose_folder(window: tauri::WebviewWindow) -> Result<Option<String>, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .pick_folder()
        .await;
    Ok(picked.map(|folder| folder.path().to_string_lossy().into_owned()))
}

#[tauri::command]
async fn open_pull_request(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<(), String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.open_pull_request(&thread_id))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn open_pr(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    title: String,
    body: String,
) -> Result<PullRequest, String> {
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || engine.open_pr(&thread_id, &title, &body))
        .await
        .map_err(show)?
        .map_err(show)
}

#[tauri::command]
async fn list_thread_models(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
) -> Result<ThreadModels, String> {
    engine.list_thread_models(&thread_id).await.map_err(show)
}

#[tauri::command]
async fn set_thread_model(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    model_id: String,
) -> Result<ThreadSummary, String> {
    engine
        .set_thread_model(&thread_id, &model_id)
        .await
        .map_err(show)
}

#[tauri::command]
fn agent_profiles(
    engine: State<'_, Engine>,
    agent: AgentId,
) -> Result<hearth_engine::AgentProfiles, String> {
    engine.agent_profiles(&agent).map_err(show)
}

#[tauri::command]
fn save_agent_profiles(
    engine: State<'_, Engine>,
    agent: AgentId,
    profiles: Vec<hearth_engine::AgentProfile>,
    default_profile: Option<String>,
) -> Result<hearth_engine::AgentProfiles, String> {
    engine
        .save_agent_profiles(&agent, profiles, default_profile)
        .map_err(show)
}

#[tauri::command]
async fn draft_profile_switch(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    profile_id: Option<String>,
) -> Result<hearth_engine::HandoffDraft, String> {
    engine
        .draft_profile_switch(&thread_id, profile_id)
        .await
        .map_err(show)
}

#[tauri::command]
async fn start_profile_switch(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    profile_id: Option<String>,
    text: String,
) -> Result<ThreadSummary, String> {
    engine
        .start_profile_switch(&thread_id, profile_id, text)
        .await
        .map_err(show)
}

#[tauri::command]
async fn draft_handoff(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    target: AgentId,
) -> Result<HandoffDraft, String> {
    engine.draft_handoff(&thread_id, target).await.map_err(show)
}

#[tauri::command]
async fn start_handoff(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    target: AgentId,
    text: String,
) -> Result<ThreadSummary, String> {
    engine
        .start_handoff(&thread_id, target, text)
        .await
        .map_err(show)
}

#[tauri::command]
async fn send_message(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    input: UserInput,
) -> Result<ThreadSummary, String> {
    engine.send_message(&thread_id, input).await.map_err(show)
}

#[tauri::command]
async fn answer_approval(
    engine: State<'_, Engine>,
    thread_id: ThreadId,
    approval_id: ApprovalId,
    decision: ApprovalDecision,
) -> Result<(), String> {
    engine
        .answer_approval(&thread_id, &approval_id, decision)
        .await
        .map_err(show)
}

#[tauri::command]
async fn cancel_turn(engine: State<'_, Engine>, thread_id: ThreadId) -> Result<(), String> {
    engine.cancel_turn(&thread_id).await.map_err(show)
}

/// Registers the agents and opens the local database.
fn start_engine(app: &tauri::App) -> Result<Engine, Box<dyn std::error::Error>> {
    let data_dir = app.path().app_data_dir()?;
    std::fs::create_dir_all(&data_dir)?;
    let home = app.path().home_dir()?;
    // Dev hook, read from Hearth's own environment (not a user setting): when
    // set, this program replaces detecting `qwen`, so a replay stub can stand in.
    let program_override = std::env::var_os("HEARTH_QWEN_PROGRAM").map(PathBuf::from);
    let shell = std::env::var_os("SHELL").map(PathBuf::from);
    let launcher = Arc::new(QwenLauncher::new(
        home.clone(),
        shell.clone(),
        program_override,
    ));
    let claude_override = std::env::var_os("HEARTH_CLAUDE_PROGRAM").map(PathBuf::from);
    let agents = vec![
        Registration {
            id: AgentId::QwenCode,
            label: "Qwen Code",
            adapter: Arc::new(QwenAdapter(launcher)),
        },
        Registration {
            id: AgentId::ClaudeCode,
            label: "Claude Code",
            adapter: Arc::new(ClaudeAdapter::new(home.clone(), shell, claude_override)),
        },
    ];
    let engine = Engine::new(
        EngineConfig {
            db_path: Some(data_dir.join("hearth.db")),
            home,
            roots: vec![data_dir],
            agents,
        },
        Arc::new(TauriSink(app.handle().clone())),
    )?;
    // Dev hook, like the agent programs above: a stub `gh` for replay runs.
    engine.set_ship_config(ShipConfig {
        gh_program: std::env::var_os("HEARTH_GH_PROGRAM").map(PathBuf::from),
        ..ShipConfig::default()
    });
    // Agents start this same binary as their local MCP helper (see `main`).
    engine.set_mcp_helper(std::env::current_exe()?, vec!["--hearth-mcp".into()]);
    Ok(engine)
}

/// `hearth-desktop --hearth-mcp --socket <path>`, with the token in `HEARTH_MCP_TOKEN`: the stdio MCP
/// helper an agent launches. It never opens a window.
fn run_mcp_helper(args: &[String]) -> ! {
    let value = |flag: &str| {
        args.windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1].clone())
    };
    let (Some(socket), Some(token)) = (value("--socket"), hearth_mcp_local::take_token()) else {
        eprintln!("usage: hearth-desktop --hearth-mcp --socket <path> (token in HEARTH_MCP_TOKEN)");
        std::process::exit(2);
    };
    let code = match hearth_mcp_local::run_stdio(std::path::Path::new(&socket), &token) {
        Ok(()) => 0,
        Err(_) => 1,
    };
    std::process::exit(code)
}

#[tauri::command]
fn app_version() -> &'static str {
    hearth_core::version()
}

/// Test-only (feature `egress-selftest`): `HEARTH_EGRESS_SELFTEST=rust=<host:port>` opens a TCP
/// connection from this process; `=webview=<url>` navigates the webview there, so the WebKit
/// networking helper makes it. The target comes from the environment, never from the source.
#[cfg(feature = "egress-selftest")]
fn plant_egress(app: &tauri::App) {
    use tauri::Manager;
    let Ok(spec) = std::env::var("HEARTH_EGRESS_SELFTEST") else {
        return;
    };
    if let Some(addr) = spec.strip_prefix("rust=") {
        let addr = addr.to_owned();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let _held = std::net::TcpStream::connect(addr);
            std::thread::sleep(std::time::Duration::from_secs(60));
        });
    } else if let Some(url) = spec.strip_prefix("webview=") {
        let (url, window) = (url.to_owned(), app.get_webview_window("main"));
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if let (Some(window), Ok(url)) = (window, url.parse()) {
                let _ = window.navigate(url);
            }
        });
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--hearth-mcp") {
        run_mcp_helper(&args);
    }
    tauri::Builder::default()
        .setup(|app| {
            app.manage(start_engine(app)?);
            #[cfg(feature = "egress-selftest")]
            plant_egress(app);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_version,
            list_agents,
            usage_summary,
            diagnostics_preview,
            diagnostics_save,
            data_summary,
            project_removal_summary,
            remove_project,
            delete_all_data,
            list_projects,
            add_project,
            choose_folder,
            list_threads,
            worktree_info,
            create_thread,
            load_thread,
            review_turns,
            start_worktree_review,
            worktree_diff_stat,
            worktree_diff_files,
            worktree_diff_file,
            release_worktree_review,
            turn_diff_files,
            turn_diff_file,
            archive_thread,
            restore_thread,
            cleanup_state,
            remove_thread_worktree,
            delete_thread_branch,
            staged_review,
            commit_staged,
            pending_push_review,
            confirm_push_review,
            push_branch,
            pr_draft,
            draft_commit_message,
            draft_pull_request,
            cancel_ship_draft,
            open_pr,
            open_pull_request,
            list_thread_models,
            set_thread_model,
            agent_profiles,
            save_agent_profiles,
            draft_profile_switch,
            start_profile_switch,
            draft_handoff,
            start_handoff,
            send_message,
            answer_approval,
            cancel_turn
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Hearth")
        .run(|app, event| {
            // Close the agents' local MCP sockets.
            if let tauri::RunEvent::Exit = event
                && let Some(engine) = app.try_state::<Engine>()
            {
                tauri::async_runtime::block_on(engine.shutdown());
            }
        });
}
