#!/usr/bin/env bash
# Spike (macOS only, not a gate): does the release app open a window that renders and animates
# on this machine?
#
# Builds the frontend, adds a small frame-timing probe page script, builds the release binary
# with the Tauri CLI, then runs it with the network denied (sandbox-exec) and the qwen replay
# stub standing in for the agent. After the probe has run it saves a screenshot of the window
# (or the screen when the window id is unknown) and the app's own output.
#
# What it can show: the window exists and paints, and the frame-timing summary the probe draws
# into the page. What it cannot show: presented-frame timing (that needs Instruments) or any
# result as a number in a file, since the app has no write path and the CSP is closed. The
# summary is read from the screenshot.
#
# Usage: scripts/bench/native-spike.sh [out-dir]   (default: target/bench/native)
set -euo pipefail
[ "$(uname -s)" = Darwin ] || { echo "native-spike: macOS only" >&2; exit 2; }

root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-$root/target/bench/native}
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/hearth-spike.XXXXXX")
app_pid=""
cleanup() {
  [ -n "$app_pid" ] && kill "$app_pid" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

target=${CARGO_TARGET_DIR:-$root/target}

echo "== stub agent"
(cd "$root" && cargo build --release -p hearth-adapter-qwen --bin qwen-replay)
cat > "$work/qwen-stub.sh" <<STUB
#!/bin/sh
exec "$target/release/qwen-replay" "$root/fixtures/qwen/acp-approval-allowed.jsonl"
STUB
chmod +x "$work/qwen-stub.sh"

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

echo "== run with the network denied"
cat > "$work/deny-network.sb" <<'SB'
(version 1)
(allow default)
(deny network-outbound (remote ip) (with send-signal SIGKILL))
SB
HEARTH_QWEN_PROGRAM="$work/qwen-stub.sh" sandbox-exec -f "$work/deny-network.sb" "$bin" \
  > "$out/app.log" 2>&1 &
app_pid=$!

sleep 6
win=$(python3 - "$app_pid" <<'PY' 2>/dev/null || true
import sys
try:
    import Quartz
    pid = int(sys.argv[1])
    for w in Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionAll, Quartz.kCGNullWindowID):
        if w.get("kCGWindowOwnerPID") == pid and w.get("kCGWindowLayer") == 0:
            print(w["kCGWindowNumber"]); break
except Exception:
    pass
PY
)
sleep 8 # the probe runs 10 s from page load
if [ -n "$win" ]; then
  echo "window id $win"
  screencapture -x -o -l "$win" "$out/window.png" || true
fi
screencapture -x "$out/screen.png" || true

if kill -0 "$app_pid" 2>/dev/null; then
  echo "app still running after the probe: yes" | tee "$out/result.txt"
else
  wait "$app_pid" || true
  echo "app still running after the probe: NO (see app.log)" | tee "$out/result.txt"
fi
ls -l "$out"
