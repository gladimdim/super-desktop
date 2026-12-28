#!/usr/bin/env bash
# Isolated bubblewrap container E2E test for SUPER DESKTOP + Code Graph MCP.
#
# Runs SUPER DESKTOP on a private Broadway display inside a clean $HOME with
# separate PID/IPC/UTS namespaces, and verifies the full lifecycle:
#   Phase A: Fresh install (Code Graph OFF by default, 0 tools, no .codegraphtool)
#   Phase B: Global enable --wire (Codex env_vars, conditional rules, no spurious
#            ~/.claude.json, card OFF / red badge, 0 tools, isError on call)
#   Phase C: Card opt-in ON (yellow badge, .codegraphtool + .gitignore + AGENTS.md,
#            8 tools, real query -> green badge + stats attributed to codex)
#
# Usage:
#   tests/code_graph_container_e2e.sh [--offline|--live] [--repo PATH] [--bin-dir PATH]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

MODE="auto"
CUSTOM_REPO=""
BIN_DIR=""

usage() {
  cat <<'EOF'
Usage: tests/code_graph_container_e2e.sh [OPTIONS]

Options:
  --offline       Run deterministic stdio MCP protocol + daemon assertions only
  --live          Run live Codex CLI calls inside the container (requires codex + ~/.codex/auth.json)
  --repo PATH     Clone PATH (read-only) inside the container instead of generating a sample Rust repo
  --bin-dir PATH  Directory containing super-desktop and super-desktop-client
  -h, --help      Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --offline) MODE="offline"; shift ;;
    --live) MODE="live"; shift ;;
    --repo)
      [[ $# -ge 2 ]] || { echo "Missing value for --repo" >&2; exit 2; }
      CUSTOM_REPO="$2"; shift 2 ;;
    --bin-dir)
      [[ $# -ge 2 ]] || { echo "Missing value for --bin-dir" >&2; exit 2; }
      BIN_DIR="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

command -v bwrap >/dev/null 2>&1 || { echo "Error: bwrap (bubblewrap) is required" >&2; exit 1; }
command -v gtk4-broadwayd >/dev/null 2>&1 || { echo "Error: gtk4-broadwayd is required" >&2; exit 1; }
command -v tmux >/dev/null 2>&1 || { echo "Error: tmux is required" >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "Error: python3 is required" >&2; exit 1; }

if [[ -z "$BIN_DIR" ]]; then
  if [[ -x "$REPO_ROOT/target/release/super-desktop" && -x "$REPO_ROOT/target/release/super-desktop-client" ]]; then
    BIN_DIR="$REPO_ROOT/target/release"
  elif [[ -x "$REPO_ROOT/target/debug/super-desktop" && -x "$REPO_ROOT/target/debug/super-desktop-client" ]]; then
    BIN_DIR="$REPO_ROOT/target/debug"
  else
    echo "Error: super-desktop binaries not found in target/release or target/debug" >&2
    exit 1
  fi
fi
BIN_DIR="$(cd "$BIN_DIR" && pwd)"

if [[ -n "$CUSTOM_REPO" ]]; then
  CUSTOM_REPO="$(cd "$CUSTOM_REPO" && pwd)"
fi

CODEX_AUTH="$HOME/.codex/auth.json"
if [[ "$MODE" == "auto" ]]; then
  if [[ -x /usr/bin/codex && -f "$CODEX_AUTH" ]]; then
    MODE="live"
  else
    MODE="offline"
  fi
elif [[ "$MODE" == "live" ]]; then
  [[ -x /usr/bin/codex ]] || { echo "Error: --live requires /usr/bin/codex" >&2; exit 1; }
  [[ -f "$CODEX_AUTH" ]] || { echo "Error: --live requires $CODEX_AUTH" >&2; exit 1; }
fi

INNER_SCRIPT="$(mktemp /tmp/sd-cg-e2e-XXXXXX.sh)"
trap 'rm -f "$INNER_SCRIPT"' EXIT

cat > "$INNER_SCRIPT" <<'INNER'
#!/usr/bin/env bash
set -euo pipefail

MODE="$1"
HAS_SRC_REPO="$2"

fail() { echo "FAIL: $*" >&2; exit 1; }
pass() { echo "PASS: $*"; }

echo "================================================================"
echo "  SUPER DESKTOP + Code Graph MCP Container E2E ($MODE)"
echo "================================================================"

mkdir -p "$HOME/.local/bin" "$HOME/.codex" "$HOME/.config" "$HOME/.local/state" "$HOME/.cache" "$HOME/work" "$XDG_RUNTIME_DIR" "$TMUX_TMPDIR"
chmod 700 "$XDG_RUNTIME_DIR" "$TMUX_TMPDIR" "$HOME/.codex" "$HOME/.config" "$HOME/.local/state"
ln -sf /opt/sd/super-desktop-client "$HOME/.local/bin/super-desktop"

if [[ "$MODE" == "live" ]]; then
  cp /opt/creds/codex_auth.json "$HOME/.codex/auth.json"
  chmod 600 "$HOME/.codex/auth.json"
fi

echo "--- 1. Booting private Broadway display & SUPER DESKTOP daemon ---"
gtk4-broadwayd --address 127.0.0.1 -p 18055 :55 >/tmp/broadway.log 2>&1 &
BROADWAY_PID=$!
cleanup() {
  kill "${DAEMON_PID:-}" "$BROADWAY_PID" 2>/dev/null || true
  wait "${DAEMON_PID:-}" "$BROADWAY_PID" 2>/dev/null || true
}
trap cleanup EXIT

sleep 0.4
kill -0 "$BROADWAY_PID" 2>/dev/null || { cat /tmp/broadway.log >&2; fail "gtk4-broadwayd failed to start"; }

/opt/sd/super-desktop daemon >/tmp/sd-daemon.log 2>&1 &
DAEMON_PID=$!

READY=0
for _ in $(seq 1 30); do
  STATUS_OUT="$(super-desktop status 2>&1 || true)"
  if [[ -n "$STATUS_OUT" ]] && ! echo "$STATUS_OUT" | grep -qi "not running"; then
    READY=1
    break
  fi
  kill -0 "$DAEMON_PID" 2>/dev/null || break
  sleep 0.5
done
[[ "$READY" -eq 1 ]] || { cat /tmp/sd-daemon.log >&2; fail "super-desktop daemon did not become ready"; }
pass "daemon ready"

echo "--- 2. Preparing isolated Rust repository ---"
REPO="$HOME/work/sample-rust"
if [[ "$HAS_SRC_REPO" == "yes" ]]; then
  git clone --quiet /opt/src-repo "$REPO"
else
  mkdir -p "$REPO/src"
  cat > "$REPO/Cargo.toml" <<'TOML'
[package]
name = "sample-rust"
version = "0.1.0"
edition = "2021"
TOML
  cat > "$REPO/src/player.rs" <<'RS'
pub struct PlaybackController {
    pub playing: bool,
    pub position_ms: u64,
}

impl PlaybackController {
    pub fn new() -> Self {
        Self { playing: false, position_ms: 0 }
    }

    pub fn start_playback(&mut self) {
        self.playing = true;
    }

    pub fn seek_to(&mut self, position_ms: u64) {
        self.position_ms = position_ms;
    }
}
RS
  cat > "$REPO/src/main.rs" <<'RS'
mod player;

fn main() {
    let mut ctrl = player::PlaybackController::new();
    ctrl.start_playback();
    ctrl.seek_to(1250);
}
RS
  printf "target/\n" > "$REPO/.gitignore"
  printf "# Sample Rust Repo\n\nKeep code clean and tested.\n" > "$REPO/AGENTS.md"
  git -C "$REPO" init -q
  git -C "$REPO" config user.email "e2e@example.invalid"
  git -C "$REPO" config user.name "E2E"
  git -C "$REPO" add -A
  git -C "$REPO" commit -q -m "initial sample repo"
fi
[[ ! -e "$REPO/.codegraphtool" ]] || fail "repo already has .codegraphtool"
pass "isolated repo ready at $REPO"

echo "--- 3. Creating terminal card via CLI ---"
CARD_JSON="$(super-desktop terminal create --cwd "$REPO" --request-id e2e-card-1 --format json)"
CARD_ID="$(python3 -c 'import json,sys; print(json.loads(sys.argv[1]).get("data",{}).get("id",""))' "$CARD_JSON")"
[[ -n "$CARD_ID" ]] || fail "terminal create returned no card id: $CARD_JSON"
sleep 0.4

TMUX_S="$(tmux show-environment -t "$CARD_ID" SD_CODE_GRAPH_SESSION 2>/dev/null | cut -d= -f2- || true)"
TMUX_W="$(tmux show-environment -t "$CARD_ID" SD_CODE_GRAPH_WORKSPACE 2>/dev/null | cut -d= -f2- || true)"
TMUX_H="$(tmux show-environment -t "$CARD_ID" SD_CODE_GRAPH_HARNESS 2>/dev/null | cut -d= -f2- || true)"
[[ "$TMUX_S" == "$CARD_ID" ]] || fail "SD_CODE_GRAPH_SESSION mismatch: '$TMUX_S' != '$CARD_ID'"
[[ "$TMUX_W" == "$REPO" ]] || fail "SD_CODE_GRAPH_WORKSPACE mismatch: '$TMUX_W' != '$REPO'"
[[ -n "$TMUX_H" ]] || fail "SD_CODE_GRAPH_HARNESS missing on tmux session"
pass "tmux session exports SD_CODE_GRAPH_SESSION/WORKSPACE/HARNESS"

probe_mcp() {
  local sess="$1"
  local harness="$2"
  local do_call="$3"
  python3 - "$REPO" "$sess" "$harness" "$do_call" <<'PY'
import json, os, subprocess, sys

repo, sess, harness, do_call = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4] == "call"
env = os.environ.copy()
if sess:
    env["SD_CODE_GRAPH_SESSION"] = sess
else:
    env.pop("SD_CODE_GRAPH_SESSION", None)
env["SD_CODE_GRAPH_WORKSPACE"] = repo
env["SD_CODE_GRAPH_HARNESS"] = harness

msgs = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
]
if do_call:
    msgs.append({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {"name": "code_explore", "arguments": {"query": "PlaybackController", "mode": "outline"}},
    })

proc = subprocess.Popen(
    ["super-desktop", "code-graph", "serve"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    env=env, text=True,
)
out, err = proc.communicate("\n".join(json.dumps(m) for m in msgs) + "\n", timeout=30)
if proc.returncode != 0:
    raise SystemExit(f"serve failed rc={proc.returncode}: {err}")
replies = [json.loads(line) for line in out.splitlines() if line.strip()]
result = {
    "toolsCount": len(replies[1]["result"]["tools"]),
    "listChanged": bool(replies[0]["result"]["capabilities"]["tools"].get("listChanged")),
}
if do_call:
    result["isError"] = bool(replies[2]["result"].get("isError", False))
print(json.dumps(result))
PY
}

get_badge() {
  super-desktop code-graph sessions --json | python3 -c '
import json, sys
cid = sys.argv[1]
d = json.load(sys.stdin)
for s in d.get("sessions", []):
    if s.get("sessionId") == cid:
        print(":".join([
            str(s.get("badgeColor")),
            str(s.get("optedIn")),
            str(s.get("queries")),
            str(s.get("harness")),
        ]))
        sys.exit(0)
print("missing")
' "$CARD_ID"
}

run_codex() {
  local phase="$1"
  local prompt="$2"
  local out_file="/tmp/codex-${phase}.jsonl"
  set +e
  (
    cd "$REPO"
    SD_CODE_GRAPH_SESSION="$TMUX_S" \
    SD_CODE_GRAPH_WORKSPACE="$TMUX_W" \
    SD_CODE_GRAPH_HARNESS="codex" \
    timeout 120 /usr/bin/codex exec --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox --json "$prompt" >"$out_file" 2>"/tmp/codex-${phase}.err"
  )
  local rc=$?
  set -e
  [[ "$rc" -eq 0 ]] || { cat "/tmp/codex-${phase}.err" >&2; fail "codex ($phase) exited $rc"; }
  python3 - "$out_file" <<'PY'
import json, sys
mcp = []
with open(sys.argv[1]) as f:
    for line in f:
        line = line.strip()
        if not line:
            continue
        try:
            ev = json.loads(line)
        except Exception:
            continue
        if ev.get("type") == "item.completed":
            item = ev.get("item", {})
            if item.get("type") == "mcp_tool_call" and item.get("server") == "code-graph":
                mcp.append(item.get("tool", ""))
print(len(mcp))
PY
}

echo "--- 4. Phase A: Fresh install (Code Graph OFF by default) ---"
CFG_ENABLED="$(super-desktop code-graph config --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["enabled"])')"
[[ "$CFG_ENABLED" == "False" ]] || fail "expected enabled=False on fresh install, got $CFG_ENABLED"
[[ ! -e "$HOME/.codex/config.toml" ]] || fail ".codex/config.toml should not exist on fresh install"
[[ ! -e "$HOME/.codex/AGENTS.md" ]] || fail ".codex/AGENTS.md should not exist on fresh install"
[[ ! -e "$REPO/.codegraphtool" ]] || fail ".codegraphtool should not exist when OFF"

PA_PROBE="$(probe_mcp "$TMUX_S" "codex" "call")"
echo "Phase A probe: $PA_PROBE"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["toolsCount"]==0 and d["isError"] and d["listChanged"], d' "$PA_PROBE"
if [[ "$MODE" == "live" ]]; then
  PA_MCP="$(run_codex "phaseA" "In this Rust repo, list one struct or function name from Cargo.toml or src/. Under 3 lines.")"
  [[ "$PA_MCP" -eq 0 ]] || fail "Phase A codex made $PA_MCP code-graph MCP calls"
  [[ ! -e "$REPO/.codegraphtool" ]] || fail "Phase A created .codegraphtool"
fi
pass "Phase A (fresh install OFF)"

echo "--- 5. Phase B: Global enable --wire, card still OFF (Red) ---"
super-desktop code-graph enable --wire --json >/tmp/wire.json
[[ ! -e "$HOME/.claude.json" ]] || fail "enable --wire spuriously created ~/.claude.json without ~/.claude/"
grep -q 'env_vars = \["SD_CODE_GRAPH_SESSION", "SD_CODE_GRAPH_WORKSPACE", "SD_CODE_GRAPH_HARNESS"\]' "$HOME/.codex/config.toml" \
  || fail "Codex config.toml missing SD_CODE_GRAPH_* env_vars"
grep -q "not enabled for this terminal" "$HOME/.codex/AGENTS.md" \
  || fail "Global AGENTS.md missing conditional opt-in wording"

BADGE_B="$(get_badge)"
echo "Phase B badge: $BADGE_B"
[[ "$BADGE_B" == red:False:0:* ]] || fail "expected red:False:0:*, got $BADGE_B"

PB_PROBE="$(probe_mcp "$TMUX_S" "codex" "call")"
echo "Phase B probe: $PB_PROBE"
python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["toolsCount"]==0 and d["isError"], d' "$PB_PROBE"
[[ ! -e "$REPO/.codegraphtool" ]] || fail "Phase B created .codegraphtool for opted-out card"

if [[ "$MODE" == "live" ]]; then
  PB_MCP="$(run_codex "phaseB" "Find where playback or controller initialization lives in this Rust repo. Under 3 lines.")"
  [[ "$PB_MCP" -eq 0 ]] || fail "Phase B codex made $PB_MCP code-graph MCP calls while opted out"
  [[ ! -e "$REPO/.codegraphtool" ]] || fail "Phase B created .codegraphtool after live codex run"
fi
pass "Phase B (global ON, card OFF / red)"

echo "--- 6. Phase C: Enable Code Graph for card ---"
GEOM_JSON="$(super-desktop terminal geometry "$CARD_ID" --format json)"
EPOCH="$(python3 -c 'import json,sys; d=json.loads(sys.argv[1]); print(d.get("data",d).get("geometry",d.get("data",d)).get("epoch",""))' "$GEOM_JSON")"
REV="$(python3 -c 'import json,sys; d=json.loads(sys.argv[1]); print(d.get("data",d).get("geometry",d.get("data",d)).get("revision",""))' "$GEOM_JSON")"
super-desktop terminal code-graph "$CARD_ID" on --expect-epoch "$EPOCH" --expect-revision "$REV" --request-id e2e-cg-on --format json >/tmp/toggle.json

[[ -d "$REPO/.codegraphtool" ]] || fail "Phase C did not create .codegraphtool/"
grep -q "codegraphtool" "$REPO/.gitignore" || fail "Phase C did not add .codegraphtool to .gitignore"
grep -q "super-desktop-code-graph:start" "$REPO/AGENTS.md" || fail "Phase C did not inject AGENTS.md block"

BADGE_C_PRE="$(get_badge)"
echo "Phase C pre-query badge: $BADGE_C_PRE"
[[ "$BADGE_C_PRE" == yellow:True:0:* ]] || fail "expected yellow:True:0:*, got $BADGE_C_PRE"

if [[ "$MODE" == "live" ]]; then
  PC_PROBE="$(probe_mcp "$TMUX_S" "codex" "list")"
  python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["toolsCount"]==8, d' "$PC_PROBE"
  PC_MCP="$(run_codex "phaseC" "Find the main playback controller or player state struct and its key methods in this Rust codebase. Answer in under 4 lines.")"
  echo "Phase C live codex MCP calls: $PC_MCP"
  [[ "$PC_MCP" -ge 1 ]] || fail "Phase C codex made 0 code-graph MCP calls"
else
  PC_PROBE="$(probe_mcp "$TMUX_S" "codex" "call")"
  echo "Phase C probe: $PC_PROBE"
  python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d["toolsCount"]==8 and not d["isError"], d' "$PC_PROBE"
fi

BADGE_C_POST="$(get_badge)"
echo "Phase C post-query badge: $BADGE_C_POST"
[[ "$BADGE_C_POST" == green:True:*:codex ]] || fail "expected green:True:<n>:codex, got $BADGE_C_POST"
[[ -f "$REPO/.codegraphtool/index.sqlite" ]] || fail "missing .codegraphtool/index.sqlite"

STATS_JSON="$(super-desktop code-graph stats --json)"
python3 -c '
import json, sys
d = json.loads(sys.argv[1])
assert d["totals"]["queries"] >= 1, d["totals"]
harnesses = [h["harness"] for h in d.get("byHarness", [])]
assert "codex" in harnesses, harnesses
print("PASS: stats recorded codex queries:", d["totals"]["queries"], "saved:", d["totals"]["tokensSaved"])
' "$STATS_JSON"
pass "Phase C (card ON -> yellow -> query -> green + codex attribution)"
echo "ALL CODE GRAPH CONTAINER E2E CHECKS PASSED ($MODE)."
INNER
chmod +x "$INNER_SCRIPT"

BWRAP_ARGS=(
  --unshare-pid --unshare-ipc --unshare-uts --die-with-parent --hostname sd-code-graph-e2e
  --ro-bind /usr /usr
  --symlink usr/lib /lib
  --symlink usr/lib64 /lib64
  --symlink usr/bin /bin
  --symlink usr/sbin /sbin
  --ro-bind /etc /etc
  --proc /proc
  --dev /dev
  --tmpfs /tmp
  --tmpfs /run
  --tmpfs /home
  --dir /home/sandbox
  --dir /home/sandbox/.local
  --dir /home/sandbox/.local/bin
  --dir /home/sandbox/.codex
  --dir /run/user
  --dir /run/user/1000
  --ro-bind "$BIN_DIR" /opt/sd
  --ro-bind "$INNER_SCRIPT" /opt/e2e.sh
  --clearenv
  --setenv HOME /home/sandbox
  --setenv USER sandbox
  --setenv LOGNAME sandbox
  --setenv XDG_CONFIG_HOME /home/sandbox/.config
  --setenv XDG_STATE_HOME /home/sandbox/.local/state
  --setenv XDG_CACHE_HOME /home/sandbox/.cache
  --setenv XDG_RUNTIME_DIR /run/user/1000
  --setenv TMUX_TMPDIR /tmp/tmux-sandbox
  --setenv PATH /home/sandbox/.local/bin:/opt/sd:/usr/local/bin:/usr/bin:/bin
  --setenv TERM xterm-256color
  --setenv GDK_BACKEND broadway
  --setenv BROADWAY_DISPLAY :55
)

if [[ "$MODE" == "offline" ]]; then
  BWRAP_ARGS+=(--unshare-net)
fi

if [[ -d /run/systemd/resolve ]]; then
  BWRAP_ARGS+=(--ro-bind /run/systemd/resolve /run/systemd/resolve)
fi

HAS_SRC_REPO="no"
if [[ -n "$CUSTOM_REPO" ]]; then
  BWRAP_ARGS+=(--ro-bind "$CUSTOM_REPO" /opt/src-repo)
  HAS_SRC_REPO="yes"
fi

if [[ "$MODE" == "live" ]]; then
  BWRAP_ARGS+=(--ro-bind "$CODEX_AUTH" /opt/creds/codex_auth.json)
fi

exec bwrap "${BWRAP_ARGS[@]}" /opt/e2e.sh "$MODE" "$HAS_SRC_REPO"
