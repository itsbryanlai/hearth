#!/usr/bin/env bash
# Native window benchmarks (macOS only): spec section 7 window budgets measured on the real
# release app, rendering in its own window, with the network denied and a stub agent.
#
# What it does: builds the frontend, adds the probe (scripts/bench/probe.js) to the built copy
# only, builds the release binary, seeds a throwaway HOME with a project, a 2,000-turn thread,
# a worktree thread with a 5,000-line change and five ordinary threads (the store's own API,
# crates/core/examples/bench_seed.rs), then launches the app under sandbox-exec. The probe drives
# the UI and sends its numbers as messages into a seeded "bench results" thread; the app stores them
# in its database, which this script reads (the app has no hook and no file writer). Launches 1-7 measure cold start, thread open and
# diff render (the first two are warm-ups, discarded); one more launch measures idle memory,
# scroll, keystroke latency and the streamed frames.
#
# Gates (scripts/bench/native.json): cold start, thread open, diff render, idle memory (footprint). Reported
# only: scroll fps (vsync-rounded p5, late frames, raw jitter rate), late stream frames, keystroke
# latency. Scroll and streaming are certified on a Mac with Instruments.
#
# Usage: scripts/bench/native-run.sh [out-dir]   (default: target/bench/native; results go to
# <out-dir>/../native.jsonl)
# Env: BENCH_STREAM_SECONDS (default 15), BENCH_LAUNCHES (default 7), BENCH_WARMUPS (default 2).
set -euo pipefail
[ "$(uname -s)" = Darwin ] || { echo "native-run: macOS only" >&2; exit 2; }

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-$root/target/bench/native}
mkdir -p "$out"
out=$(cd "$out" && pwd)
results="$(dirname "$out")/native.jsonl"
launches=${BENCH_LAUNCHES:-7}
warmups=${BENCH_WARMUPS:-2}
stream_seconds=${BENCH_STREAM_SECONDS:-15}
work=$(mktemp -d "${TMPDIR:-/tmp}/hearth-native.XXXXXX")
app_pid=""
cleanup() {
  [ -n "$app_pid" ] && kill "$app_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
target=${CARGO_TARGET_DIR:-$root/target}
now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'; }

echo "== seed binary"
(cd "$root" && cargo build --release -p hearth-core --example bench_seed)
seed="$target/release/examples/bench_seed"

echo "== frontend with the probe"
(cd "$root" && pnpm --filter desktop build)
dist="$root/apps/desktop/dist"
cp "$root/scripts/bench/probe.js" "$dist/probe.js"
python3 - "$dist/index.html" <<'PY'
import sys
p = sys.argv[1]
html = open(p).read()
tag = '<script src="/probe.js"></script>'
if tag not in html:
    html = html.replace("</body>", tag + "</body>", 1)
open(p, "w").write(html)
PY
grep -q probe.js "$dist/index.html" || { echo "probe was not added to index.html" >&2; exit 2; }

echo "== release binary (frontend already built, so the build hook is skipped)"
(cd "$root" && pnpm --filter desktop tauri build --no-bundle \
  --config '{"build":{"beforeBuildCommand":""}}')
bin="$target/release/hearth-desktop"
[ -x "$bin" ] || { echo "no binary at $bin" >&2; exit 2; }

cat > "$work/deny-network.sb" <<'SB'
(version 1)
(allow default)
(deny network-outbound (remote ip) (with send-signal SIGKILL))
SB
cat > "$work/agent.sh" <<STUB
#!/bin/sh
exec python3 "$root/scripts/bench/stream-stub.py" "$root/fixtures/qwen/acp-approval-allowed.jsonl" $stream_seconds
STUB
chmod +x "$work/agent.sh"

# The probe reports by sending messages into the app's own database (the app has no hook, no
# file writer, and does not mirror document.title to the window title). Read them from outside.
db_of() { echo "$1/Library/Application Support/dev.hearth.app/hearth.db"; }

reports() { # reports <home>: every probe message, one JSON object per line
  local db
  db=$(db_of "$1")
  [ -f "$db" ] || return 0
  sqlite3 -readonly "$db" \
    "select json_extract(input_json, '\$.text') from turns where input_json like '%HEARTH_BENCH %' order by rowid" \
    2>/dev/null | sed -n 's/^HEARTH_BENCH //p' || true
}

report_of() { # report_of <home> <phase>: the last report of that phase
  reports "$1" | grep "\"phase\":\"$2\"" | tail -1 || true
}

# launch <n>: seeds a fresh HOME and starts the app. Sets $app_pid, $t0, $home.
launch() {
  local n=$1
  home="$work/run-$n/home"
  mkdir -p "$home" "$work/run-$n/work"
  "$seed" "$home" "$work/run-$n/work" "$(dirname "$(db_of "$home")")" > /dev/null
  t0=$(now_ms)
  HOME="$home" HEARTH_QWEN_PROGRAM="$work/agent.sh" \
    sandbox-exec -f "$work/deny-network.sb" "$bin" > "$out/app-$n.log" 2>&1 &
  app_pid=$!
}

# await_report <phase> <timeout-s>: waits for a report of that phase (or an error report); prints it.
await_report() {
  local phase=$1 limit=$(($2 * 5)) got=""
  for _ in $(seq 1 "$limit"); do
    got=$(report_of "$home" "$phase")
    [ -n "$got" ] && { echo "$got"; return 0; }
    got=$(report_of "$home" error)
    [ -n "$got" ] && { echo "probe error: $got" >&2; return 1; }
    kill -0 "$app_pid" 2>/dev/null || { echo "the app exited before reporting $phase" >&2; return 1; }
    sleep 0.2
  done
  echo "NO READ-OUT: no '$phase' report from the probe within $2 s (see $out/app-*.log)" >&2
  screencapture -x "$out/no-readout-screen.png" 2>/dev/null || true
  return 1
}

# webkit_pids: sorted pids of the launchd-parented WebKit helper processes on the machine.
webkit_pids() {
  ps -axo pid=,ppid=,command= | awk '/com\.apple\.WebKit\.(WebContent|Networking|GPU)/ && $2 == 1 {print $1}' | sort
}

# descendants <pid>: every child, grandchild and so on of a process, skipping the stub agent
# (agent.sh / stream-stub.py) and anything under it: agent processes are excluded from the budget.
descendants() {
  local p c cmd
  for c in $(pgrep -P "$1" || true); do
    cmd=$(ps -o command= -p "$c" 2>/dev/null || true)
    case "$cmd" in *agent.sh*|*stream-stub.py*) continue ;; esac
    echo "$c"
    descendants "$c"
  done
}

stop_app() {
  kill "$app_pid" 2>/dev/null || true
  wait "$app_pid" 2>/dev/null || true
  app_pid=""
}

echo "== $launches launches for cold start, thread open and diff render ($warmups warm-ups discarded)"
: > "$out/core.jsonl"
for n in $(seq 1 "$launches"); do
  launch "$n"
  core=$(await_report core 90) || { stop_app; exit 1; }
  stop_app
  echo "launch $n: $core"
  if [ "$n" -gt "$warmups" ]; then
    node -e '
      const [core, t0] = process.argv.slice(1);
      const c = JSON.parse(core);
      console.log(JSON.stringify({ cold_ms: c.cold_wall_ms - Number(t0), open_thread_ms: c.open_thread_ms, diff_ms: c.diff_ms }));
    ' "$core" "$t0" >> "$out/core.jsonl"
  fi
done

echo "== one long launch: idle memory, scroll, keystrokes, stream (${stream_seconds}s)"
webkit_before=$(webkit_pids)
launch extended
# Memory is sampled while the probe sits idle (after it has opened five threads and said so).
await_report idle5 90 > /dev/null || { stop_app; exit 1; }
# Idle memory is the app's own footprint (phys_footprint, what Activity Monitor's Memory column
# shows; RSS double-counts shared pages): the app, its children and the WebKit helper processes that
# appeared between the snapshot taken just before launch and now. launchd parents those helpers, so
# the set difference is what ties them to this app; if another WebKit app started in the same window
# the sample is invalid. The summed RSS is kept as a report-only comparison. Agent processes (the stub
# and anything it spawns) are excluded.
webkit_after=$(webkit_pids)
new_webkit=$(comm -13 <(echo "$webkit_before") <(echo "$webkit_after") | tr '\n' ' ')
app_children=$(descendants "$app_pid")
for kind in WebContent Networking GPU; do
  n_kind=0
  for web in $new_webkit; do
    ps -o command= -p "$web" 2>/dev/null | grep -q "com\.apple\.WebKit\.$kind" && n_kind=$((n_kind + 1))
  done
  if [ "$n_kind" -gt 1 ]; then
    echo "INVALID SAMPLE: $n_kind new WebKit $kind processes appeared; another WebKit app started during the launch window" >&2
    stop_app; exit 1
  fi
done
counted="$app_pid $app_children $new_webkit"
footprint_samples=""; rss_samples=""
for sample in 1 2 3; do
  fp_total=0; rss_kb=0
  for pid in $counted; do
    fp=$(footprint --noCategories -f bytes -p "$pid" 2>/dev/null | sed -n 's/^ *phys_footprint: \([0-9]*\) B.*/\1/p')
    [ -n "$fp" ] || { echo "footprint gave nothing for pid $pid (exited, or not readable)" >&2; stop_app; exit 1; }
    fp_total=$((fp_total + fp))
    rss_kb=$((rss_kb + $(ps -o rss= -p "$pid" | tr -d ' ')))
  done
  footprint_samples="$footprint_samples $((fp_total / 1048576))"
  rss_samples="$rss_samples $((rss_kb / 1024))"
  echo "idle memory sample $sample: footprint $((fp_total / 1048576)) MB, rss $((rss_kb / 1024)) MB ($(echo $counted | wc -w | tr -d ' ') processes)"
  [ "$sample" -lt 3 ] && sleep 2
done
# The set must not have changed while sampling (a late WebKit process from elsewhere would be counted).
webkit_end=$(webkit_pids)
if [ "$(comm -13 <(echo "$webkit_before") <(echo "$webkit_end") | tr '\n' ' ')" != "$new_webkit" ]; then
  echo "INVALID SAMPLE: the set of new WebKit processes changed while sampling" >&2
  stop_app; exit 1
fi
done_json=$(await_report done $((150 + stream_seconds * 2))) || { stop_app; exit 1; }
stop_app
node -e '
  const d = JSON.parse(process.argv[1]);
  const nums = (s) => s.trim().split(/\s+/).map(Number);
  console.log(JSON.stringify({ done: d, footprint_mb: nums(process.argv[2]), rss_mb: nums(process.argv[3]) }));
' "$done_json" "$footprint_samples" "$rss_samples" > "$out/extended.json"

node "$root/scripts/bench/native-collect.mjs" "$out/core.jsonl" "$out/extended.json" > "$results"
echo "== results ($results)"
cat "$results"
