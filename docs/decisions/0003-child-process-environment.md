# 0003. Environment for child processes

Status: accepted (maintainer decision, 2026-12-01). Date: 2026-12-01.

## Context

Hearth starts `claude`, `qwen`, `git` and `gh` as child processes. A child that inherits the whole environment of the app can pick up credentials the user never meant it to use. ADR 0001 found that `claude` reads `ANTHROPIC_API_KEY` from its environment and then bills the API instead of the user's own login. ADR 0001 proposed an allowlist and ADR 0002 decided one for Qwen Code. This record states what the code passes for every child, so the rule is in one place (`docs/spec.md` §6.2).

## Decision

Every child gets a cleared environment plus the variables below, and nothing else. A variable that is unset is skipped. Hearth never logs, stores or emits an environment value.

**Claude** (`crates/engine/src/agents/claude.rs`, `spawn_env`):

- From Hearth's own environment, only if present: `USER`, `LOGNAME`, `SHELL`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TERM`, `TMPDIR`.
- `HOME`, set to the user's home folder.
- `PATH`, built from the login shell's `PATH` (a GUI app does not inherit the shell's), then Hearth's own `PATH`, then `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin` and `/bin`. Only absolute entries from the first two are kept. The login shell runs with a cleared environment holding only `HOME`, `SHELL`, `USER` and `LOGNAME`, with a 10-second limit.
- Telemetry off: `DISABLE_TELEMETRY=1`, `DO_NOT_TRACK=1`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`.
- `ANTHROPIC_API_KEY` and every other provider or credential variable are not passed. There is no setting to pass one for Claude, so `claude` uses the user's own login.
- `CLAUDE_CONFIG_DIR`, only for a session that runs under a profile: the folder from that profile's setting (`agents.claude-code.profiles`), never from Hearth's own environment. Each folder holds its own `claude` login, so a profile selects which of the user's logins the session uses. Hearth passes the path as text and never opens, lists or checks the folder.

**Qwen Code** (`crates/engine/src/agents/qwen.rs`, `spawn_env`):

- From Hearth's own environment, only if present: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TMPDIR`, `TERM`.
- `PATH` is then replaced by the login shell's `PATH` when that is non-empty.
- The variable names in the per-agent setting `agents.qwen-code.envPassthrough` (default `OPENAI_API_KEY`, `OPENAI_BASE_URL`, `OPENAI_MODEL`, as decided in ADR 0002). Values come from the login shell, never from Hearth's own environment. A name that is not a plain identifier, or that would override a privacy switch, is ignored.
- Privacy switches, always set and not overridable: `QWEN_USAGE_STATISTICS_ENABLED=false`, `QWEN_TELEMETRY_ENABLED=false`, `QWEN_CODE_MODELS_DEV_REFRESH=off`, `QWEN_CODE_SKIP_UPDATE_CHECK_ONCE=true` (`crates/adapter-qwen/src/client.rs`).

**git** (`crates/core/src/git.rs`):

- Local commands (status, diff, worktree, snapshots): `PATH`, `HOME`, `GIT_TERMINAL_PROMPT=0`, and `GIT_CONFIG_COUNT=1`, `GIT_CONFIG_KEY_0=core.fsmonitor`, `GIT_CONFIG_VALUE_0=false`, plus `-c core.fsmonitor=false` on the command line. Both switch off a repo-configured fsmonitor program: the repo config is writable by the agent, and git would run the program on status and diff. The command-line form works on every git; the `GIT_CONFIG_*` form needs git 2.31 or newer, and is what reaches `gh` and the gits it starts. Other programs a repo config can name (hooks, `core.sshCommand`, credential helpers, filters on add) stay git's normal behaviour on the user's own commit and push, and diffs already pass `--no-ext-diff` and `--no-textconv`; they are out of scope here.
- Snapshots (`crates/core/src/snapshot.rs`) set their own environment instead (no `HOME`): `PATH`, `GIT_TERMINAL_PROMPT=0`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_NO_LAZY_FETCH=1`, `GIT_OBJECT_DIRECTORY`, `GIT_INDEX_FILE`, optional `GIT_ALTERNATE_OBJECT_DIRECTORIES`, plus the three fsmonitor variables.
- Commands that may touch the network (push): the same, plus `USER` and `SSH_AUTH_SOCK` if present (and the fsmonitor variables above), so an already signed-in `git` can reach its agent. Hearth never reads those values.
- Which `git` runs: on macOS `/usr/bin/git` is the developer-tools shim, so Hearth asks it once, with an empty environment, for `--exec-path` and spawns the real binary found there. On any surprise it falls back to `git` on `PATH`. The environment above is the same either way.

**gh** (`crates/core/src/github.rs`): the network set above (`PATH`, `HOME`, `GIT_TERMINAL_PROMPT=0`, `USER`, `SSH_AUTH_SOCK`) plus `GH_PROMPT_DISABLED=1`. No other variable is set. The three fsmonitor `GIT_CONFIG_*` variables above are part of that network set, so a git that `gh` starts gets them too.

**MCP helper**: the `hearth-mcp` helper is started by the agent. The one-time session token reaches it in an environment variable and is never stored or logged (`docs/spec.md` §4.4).

## Consequences

- A key exported in the user's shell does not reach `claude`. A user who wants API-key billing for Claude has no switch for it in v1.
- A profile gives the session another of the user's own logins, not an API key; the line above still holds.
- Qwen Code authenticates with provider keys only if the variable name is in the pass-through setting. A name that is unset in the login shell is skipped.
- A proxy or certificate variable (`HTTPS_PROXY`, `SSL_CERT_FILE` and similar) is not passed to Claude or Qwen Code. A setup that needs one has no way to set it in v1 for Claude; for Qwen Code the user can add the name to the pass-through setting.
- A new variable for any child is an edit to this record and to the code in the same pull request.
