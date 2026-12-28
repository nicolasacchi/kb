#!/usr/bin/env bash
# test-kb-code-why.sh — self-contained test matrix for the kb-code-why.sh
# PreToolUse hook (W5.3), against a MOCK kb-code daemon (mock-daemon.py, a
# tiny stdlib http.server fixture — no live kb-code-server needed).
#
# Runnable standalone: bash plugins/kb-code/hooks/tests/test-kb-code-why.sh
# No network beyond 127.0.0.1, mktemp fixtures only, cleans up on exit,
# exits nonzero if any assertion fails.
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
HOOK="$HOOKS_DIR/kb-code-why.sh"
MOCK="$SCRIPT_DIR/mock-daemon.py"

command -v jq >/dev/null 2>&1 || {
  echo "jq not found — cannot run tests" >&2
  exit 1
}
command -v curl >/dev/null 2>&1 || {
  echo "curl not found — cannot run tests" >&2
  exit 1
}
command -v python3 >/dev/null 2>&1 || {
  echo "python3 not found — cannot run tests (mock daemon needs it)" >&2
  exit 1
}
[ -x "$HOOK" ] || {
  echo "kb-code-why.sh is not executable at $HOOK" >&2
  exit 1
}

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-code-why-test.XXXXXX")"
MOCK_PID=""
cleanup() {
  [ -n "$MOCK_PID" ] && kill "$MOCK_PID" 2>/dev/null
  wait "$MOCK_PID" 2>/dev/null || true
  rm -rf "$TMPROOT"
}
trap cleanup EXIT

PASS=0
FAIL=0

ok() {
  PASS=$((PASS + 1))
  printf 'ok      - %s\n' "$1"
}

bad() {
  FAIL=$((FAIL + 1))
  printf 'FAIL    - %s\n' "$1"
}

assert_eq() {
  # assert_eq <desc> <expected> <actual>
  if [ "$2" = "$3" ]; then
    ok "$1"
  else
    bad "$1 (expected [$2], got [$3])"
  fi
}

assert_empty() {
  # assert_empty <desc> <actual>
  if [ -z "$2" ]; then
    ok "$1"
  else
    bad "$1 (expected empty, got [$2])"
  fi
}

assert_contains() {
  # assert_contains <desc> <haystack> <needle>
  case "$2" in
  *"$3"*) ok "$1" ;;
  *) bad "$1 (expected to contain [$3], got [$2])" ;;
  esac
}

assert_status() {
  # assert_status <desc> <expected-exit-status> <actual-exit-status>
  if [ "$2" -eq "$3" ]; then
    ok "$1"
  else
    bad "$1 (expected exit $2, got $3)"
  fi
}

# --- fixture helpers ---------------------------------------------------

free_port() {
  python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'
}

start_mock() {
  # start_mock <port> <repos.json> <why.json>
  python3 "$MOCK" "$1" "$2" "$3" >"$TMPROOT/mock.log" 2>&1 &
  MOCK_PID=$!
  local i=0
  while [ "$i" -lt 50 ]; do
    curl -fsS "http://127.0.0.1:$1/api/repos" >/dev/null 2>&1 && return 0
    sleep 0.1
    i=$((i + 1))
  done
  echo "mock daemon on port $1 failed to become ready" >&2
  return 1
}

stop_mock() {
  [ -n "$MOCK_PID" ] && kill "$MOCK_PID" 2>/dev/null
  wait "$MOCK_PID" 2>/dev/null || true
  MOCK_PID=""
}

# make_repo <dir> — a plain (non-git: a registered path needs no git) dir
# with a small file, longest-prefix-matchable against fixture repos.json.
make_repo() {
  local dir="$1"
  mkdir -p "$dir/src"
  cat >"$dir/src/greet.rs" <<'EOF'
fn greet() {
    println!("hello");
}
EOF
}

repos_json_for() {
  # repos_json_for <out-file> <name> <path>
  jq -n --arg name "$2" --arg path "$3" \
    '{repos: [{name: $name, path: $path, file_count: 1, symbol_count: 1, head: null, watcher: "watching"}]}' \
    >"$1"
}

# run_hook <tool_name> <file_path> <old_string-or-empty> <session_id>
run_hook() {
  local payload
  if [ -n "$3" ]; then
    payload="$(jq -n --arg tn "$1" --arg fp "$2" --arg os "$3" --arg sid "$4" \
      '{tool_name: $tn, session_id: $sid, tool_input: {file_path: $fp, old_string: $os, new_string: "x"}}')"
  else
    payload="$(jq -n --arg tn "$1" --arg fp "$2" --arg sid "$4" \
      '{tool_name: $tn, session_id: $sid, tool_input: {file_path: $fp, content: "x"}}')"
  fi
  printf '%s' "$payload" | "$HOOK"
}

# run_hook_env <tool_name> <file_path> <old_string> <session_id> <daemon_url>
#              <kb_daemon_url> <xdg_cache_home> [kill_switch_value]
# `env -u` can't invoke a shell function, so isolation is a subshell instead
# (command substitution already runs in one — the exports never leak out).
run_hook_env() {
  (
    unset KB_CODE_WHY_HOOK
    export KB_CODE_DAEMON_URL="$5"
    export KB_DAEMON_URL="$6"
    export XDG_CACHE_HOME="$7"
    if [ -n "${8:-}" ]; then
      export KB_CODE_WHY_HOOK="$8"
    fi
    run_hook "$1" "$2" "$3" "$4"
  )
}

echo "== kb-code-why.sh test matrix =="
echo "hook: $HOOK"
echo "tmp:  $TMPROOT"
echo

REPO="$TMPROOT/repo"
make_repo "$REPO"
REPOS_JSON="$TMPROOT/repos.json"
repos_json_for "$REPOS_JSON" "fixture" "$REPO"

TRAILER_WHY_JSON="$TMPROOT/trailer-why.json"
cat >"$TRAILER_WHY_JSON" <<'EOF'
{
  "line": 2,
  "region": {"sha": "abc123def456", "subject": "add greet", "author": "Test", "author_time": 1700000000},
  "attribution": {"confidence": "trailer", "via": "commit-trailer", "session_id": "sess-001", "display_name": "fixed the gizmo race"},
  "kb_context": {"decisions": [{"kind": "decision", "prompt": "use a commit trailer for provenance"}], "prompt_excerpt": "excerpt"},
  "timeline_available": true
}
EOF

FUZZY_WHY_JSON="$TMPROOT/fuzzy-why.json"
cat >"$FUZZY_WHY_JSON" <<'EOF'
{
  "line": 2,
  "region": {"sha": "abc123def456", "subject": "add greet", "author": "Test", "author_time": 1700000000},
  "attribution": {"confidence": "fuzzy", "via": "time-window", "session_id": "sess-002"},
  "timeline_available": true
}
EOF

TRAILER_WHY_WITH_KB_JSON="$TMPROOT/trailer-why-with-kb.json"
cat >"$TRAILER_WHY_WITH_KB_JSON" <<'EOF'
{
  "line": 2,
  "region": {"sha": "abc123def456", "subject": "add greet", "author": "Test", "author_time": 1700000000},
  "attribution": {"confidence": "trailer", "via": "commit-trailer", "session_id": "sess-001", "display_name": "fixed the gizmo race", "kb": "memory"},
  "timeline_available": true
}
EOF

FILE_WHY_JSON="$TMPROOT/file-why.json"
cat >"$FILE_WHY_JSON" <<'EOF'
{
  "repo": "fixture",
  "path": "src/greet.rs",
  "sessions": [
    {"session_id": "sess-003", "display_name": "wrote the whole file", "confidence": "exact", "via": "by-commit", "lines": 3, "regions": 1}
  ],
  "uncommitted_lines": 0
}
EOF

DEAD_DAEMON="http://127.0.0.1:1"
UNUSED_KB_DAEMON="http://127.0.0.1:9"

# =======================================================================
# 1. trailer confidence -> injection emitted, correct shape
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$TRAILER_WHY_JSON"

out="$(run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-A" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-1")"
rc=$?
assert_status "trailer: hook exits 0" 0 "$rc"
assert_contains "trailer: session display_name injected" "$out" "fixed the gizmo race"
assert_contains "trailer: decision injected" "$out" "use a commit trailer for provenance"
assert_contains "trailer: kb session link injected" "$out" "$UNUSED_KB_DAEMON/sessions?focus=sess-001"
event_name="$(printf '%s' "$out" | jq -r '.hookSpecificOutput.hookEventName' 2>/dev/null)"
assert_eq "trailer: hookEventName is PreToolUse" "PreToolUse" "$event_name"

# --- dedupe: same (repo, path) in the same session -> silent the 2nd time
out2="$(run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-A" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-1")"
assert_empty "dedupe: repeat (repo,path) in same session is silent" "$out2"
seen_file="$TMPROOT/xdg-1/kb-code/why-hook-seen-sess-A"
seen_count="$(wc -l <"$seen_file" 2>/dev/null | tr -d '[:space:]')"
assert_eq "dedupe: seen-file has exactly 1 line, not 2" "1" "${seen_count:-0}"

stop_mock

# =======================================================================
# 2. fuzzy confidence -> always silent (never fuzzy, per the design)
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$FUZZY_WHY_JSON"
out="$(run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-B" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-2")"
rc=$?
assert_status "fuzzy: hook still exits 0" 0 "$rc"
assert_empty "fuzzy: no injection" "$out"
stop_mock

# =======================================================================
# 3. daemon down -> silence + exit 0 (fail-open)
# =======================================================================
out="$(run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-C" \
  "$DEAD_DAEMON" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-3")"
rc=$?
assert_status "daemon down: hook exits 0" 0 "$rc"
assert_empty "daemon down: no injection" "$out"

# =======================================================================
# 4. kill switch -> silent even with a live trailer-confidence daemon
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$TRAILER_WHY_JSON"
out="$(run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-D" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-4" "off")"
rc=$?
assert_status "kill switch: hook exits 0" 0 "$rc"
assert_empty "kill switch: no injection despite a hit-shaped daemon" "$out"
[ ! -e "$TMPROOT/xdg-4/kb-code/why-hook-seen-sess-D" ] &&
  ok "kill switch: no state file written" ||
  bad "kill switch: no state file written"
stop_mock

# =======================================================================
# 5. global cap: 3 injections per session, 4th is silent
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$TRAILER_WHY_JSON"
for f in a b c d; do
  cp "$REPO/src/greet.rs" "$REPO/src/$f.rs"
done
n_hits=0
for f in a b c d; do
  out="$(run_hook_env "Edit" "$REPO/src/$f.rs" 'println!("hello");' "sess-E" \
    "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-5")"
  [ -n "$out" ] && n_hits=$((n_hits + 1))
done
assert_eq "cap: exactly 3 of 4 edits inject (global cap = 3/session)" "3" "$n_hits"
cap_seen_count="$(wc -l <"$TMPROOT/xdg-5/kb-code/why-hook-seen-sess-E" 2>/dev/null | tr -d '[:space:]')"
assert_eq "cap: seen-file stops growing at the cap" "3" "${cap_seen_count:-0}"
stop_mock

# =======================================================================
# 6. Write tool, file-grade why (no line) -> still injects on exact/trailer
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$FILE_WHY_JSON"
out="$(run_hook_env "Write" "$REPO/src/greet.rs" "" "sess-F" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-6")"
assert_contains "Write/file-grade: session display_name injected" "$out" "wrote the whole file"
stop_mock

# =======================================================================
# 7. a non Edit/Write tool -> silent (matcher-shaped defense in depth)
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$TRAILER_WHY_JSON"
out="$(run_hook_env "Bash" "$REPO/src/greet.rs" "" "sess-G" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-7")"
assert_empty "non Edit/Write tool_name: silent" "$out"
stop_mock

# =======================================================================
# 8. attribution.kb resolved -> kb session link is scoped with ?kb=
# =======================================================================
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$TRAILER_WHY_WITH_KB_JSON"
out="$(run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-H" \
  "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-8")"
assert_contains "attribution.kb: kb session link scoped with ?kb=" "$out" \
  "$UNUSED_KB_DAEMON/sessions?focus=sess-001&kb=memory"
stop_mock

# =======================================================================
# 9. a token is handed to curl through a pipe, never as an argument: any
#    user of the machine can read another process's arguments
# =======================================================================
REAL_CURL="$(command -v curl)"
SHIM_DIR="$TMPROOT/shim"
CURL_ARGV_LOG="$TMPROOT/curl-argv.log"
CURL_HEADER_LOG="$TMPROOT/curl-headers.log"
mkdir -p "$SHIM_DIR"
cat >"$SHIM_DIR/curl" <<'EOF'
#!/usr/bin/env bash
args=()
for a in "$@"; do
  printf '%s\n' "$a" >>"$CURL_ARGV_LOG"
  case "$a" in
  @*)
    a="$(cat "${a#@}")"
    printf '%s\n' "$a" >>"$CURL_HEADER_LOG"
    ;;
  esac
  args+=("$a")
done
exec "$REAL_CURL" "${args[@]}"
EOF
chmod +x "$SHIM_DIR/curl"
export REAL_CURL CURL_ARGV_LOG CURL_HEADER_LOG
TOKEN="hook-test-token-5f1c"
printf '%s\n' "$TOKEN" >"$TMPROOT/token"

port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$TRAILER_WHY_JSON"
for via in KB_CODE_TOKEN KB_CODE_TOKEN_FILE; do
  : >"$CURL_ARGV_LOG"
  : >"$CURL_HEADER_LOG"
  value="$TOKEN"
  [ "$via" = KB_CODE_TOKEN_FILE ] && value="$TMPROOT/token"
  out="$(
    unset KB_CODE_TOKEN KB_CODE_TOKEN_FILE
    export "$via=$value" PATH="$SHIM_DIR:$PATH"
    run_hook_env "Edit" "$REPO/src/greet.rs" 'println!("hello");' "sess-I-$via" \
      "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-9-$via"
  )"
  assert_contains "$via: the hook still injects" "$out" "fixed the gizmo race"
  assert_eq "$via: curl's arguments do not hold the token" "0" \
    "$(grep -cF "$TOKEN" "$CURL_ARGV_LOG")"
  assert_eq "$via: every call carries the header" "2" \
    "$(grep -cxF "Authorization: Bearer $TOKEN" "$CURL_HEADER_LOG")"
done
stop_mock

# =======================================================================
# 10. a file with nothing to inject is asked about once per session; a
#     request that failed is asked again
# =======================================================================
why_calls() { grep -c '/api/why?' "$CURL_ARGV_LOG"; }
shimmed_edit() { # <session_id> <daemon url> <xdg dir> [file]
  (
    export PATH="$SHIM_DIR:$PATH"
    run_hook_env "Edit" "$REPO/src/${4:-greet.rs}" 'println!("hello");' "$1" "$2" "$UNUSED_KB_DAEMON" "$3"
  )
}
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$FUZZY_WHY_JSON"
: >"$CURL_ARGV_LOG"
out="$(shimmed_edit "sess-J" "http://127.0.0.1:$port" "$TMPROOT/xdg-10")"
out="$out$(shimmed_edit "sess-J" "http://127.0.0.1:$port" "$TMPROOT/xdg-10")"
assert_empty "miss: two edits of a fuzzy file inject nothing" "$out"
assert_eq "miss: and ask once" "1" "$(why_calls)"
shimmed_edit "sess-J" "http://127.0.0.1:$port" "$TMPROOT/xdg-10" a.rs >/dev/null
assert_eq "miss: another file is still asked about" "2" "$(why_calls)"
shimmed_edit "sess-K" "http://127.0.0.1:$port" "$TMPROOT/xdg-10" >/dev/null
assert_eq "miss: so is the same file in another session" "3" "$(why_calls)"
[ ! -e "$TMPROOT/xdg-10/kb-code/why-hook-seen-sess-J" ] &&
  ok "miss: a miss does not count toward the injection cap" ||
  bad "miss: a miss does not count toward the injection cap"
stop_mock

LATE_WHY_JSON="$TMPROOT/late-why.json" # absent at first: the mock drops the request
port="$(free_port)"
start_mock "$port" "$REPOS_JSON" "$LATE_WHY_JSON"
out="$(shimmed_edit "sess-L" "http://127.0.0.1:$port" "$TMPROOT/xdg-11")"
assert_empty "failed request: silent" "$out"
cp "$TRAILER_WHY_JSON" "$LATE_WHY_JSON"
out="$(shimmed_edit "sess-L" "http://127.0.0.1:$port" "$TMPROOT/xdg-11")"
assert_contains "failed request: the next edit asks again and injects" "$out" "fixed the gizmo race"
stop_mock

# =======================================================================
# 12. kb-code's paths are not this host's (a container), or the file is in a
#     linked worktree: the repo is recognised by its name AND its history
# =======================================================================
g() { # g <dir> <git args...>, blind to the operator's own configuration
  local dir="$1"
  shift
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 git -C "$dir" \
    -c user.name=Test -c user.email=test@example.com -c core.hooksPath=/dev/null "$@" >/dev/null 2>&1
}
make_git_repo() { # <dir> [text that makes its history its own]
  make_repo "$1"
  printf '// %s\n' "${2:-$1}" >>"$1/src/greet.rs"
  g "$1" init -b main && g "$1" add -A && g "$1" commit -m c1
}
head_of() { git -C "$1" rev-parse HEAD; }
repo_rows() { # <out-file> then triples: <name> <path> <head sha or "">
  local out="$1" rows="[]"
  shift
  while [ $# -ge 3 ]; do
    rows="$(jq -c --arg n "$1" --arg p "$2" --arg s "$3" \
      '. + [{name: $n, path: $p, head: (if $s == "" then null else {sha: $s} end)}]' <<<"$rows")"
    shift 3
  done
  jq '{repos: .}' <<<"$rows" >"$out"
}
# edit_in <n> <file> [map]: one Edit in a fresh session and cache. $out is what
# the hook printed, $asked the /api/why URL without its host.
edit_in() {
  : >"$CURL_ARGV_LOG"
  out="$(
    unset KB_CODE_REPO_MAP
    [ -n "${3:-}" ] && export KB_CODE_REPO_MAP="$3"
    export PATH="$SHIM_DIR:$PATH"
    run_hook_env "Edit" "$2" 'println!("hello");' "sess-R$1" \
      "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-r$1"
  )"
  asked="$(grep -F '/api/why?' "$CURL_ARGV_LOG" | sed 's|^.*/api/why?||')"
}
GREET="path=src%2Fgreet.rs"

MAIN="$TMPROOT/work/proj"
make_git_repo "$MAIN"
WT="$TMPROOT/trees/some-branch"
mkdir -p "$TMPROOT/trees"
g "$MAIN" worktree add -b some-branch "$WT"
# The worktree's copy has moved on: the edited line is line 4 here and still
# line 2 in what kb-code blames.
printf '// one\n// two\n%s\n' "$(cat "$WT/src/greet.rs")" >"$WT/src/greet.rs"
OTHER="$TMPROOT/elsewhere/proj" # same directory name, another history
make_git_repo "$OTHER"

ROWS="$TMPROOT/rows.json"
repo_rows "$ROWS" proj /srv/repos/proj "$(head_of "$MAIN")" other /srv/repos/other "$(head_of "$OTHER")"
port="$(free_port)"
start_mock "$port" "$ROWS" "$TRAILER_WHY_JSON"

edit_in 1 "$MAIN/src/greet.rs"
assert_contains "container: a file of the main checkout injects" "$out" "fixed the gizmo race"
assert_eq "container: repo, path and line asked" "repo=proj&$GREET&line=2" "$asked"

edit_in 2 "$WT/src/greet.rs"
assert_contains "container + worktree: injects" "$out" "fixed the gizmo race"
assert_eq "container + worktree: the line is the one kb-code has" "repo=proj&$GREET&line=2" "$asked"

out="$(
  export GIT_DIR="$OTHER/.git" GIT_WORK_TREE="$OTHER" PATH="$SHIM_DIR:$PATH"
  : >"$CURL_ARGV_LOG"
  run_hook_env "Edit" "$WT/src/greet.rs" 'println!("hello");' "sess-R2b" \
    "http://127.0.0.1:$port" "$UNUSED_KB_DAEMON" "$TMPROOT/xdg-r2b"
)"
assert_eq "an inherited GIT_DIR does not name the repo" "1" \
  "$(grep -c "api/why?repo=proj&" "$CURL_ARGV_LOG")"

# kb-code reads the main checkout's file with its uncommitted changes.
printf '// draft\n%s\n' "$(cat "$MAIN/src/greet.rs")" >"$MAIN/src/greet.rs"
edit_in 3 "$WT/src/greet.rs"
assert_eq "worktree: an uncommitted change of the main checkout is counted" "repo=proj&$GREET&line=3" "$asked"
g "$MAIN" checkout -- src/greet.rs

# The main checkout moved on, kb-code's clone did not: its commit is read.
OLD_HEAD="$(head_of "$MAIN")"
printf '// newer\n%s\n' "$(cat "$MAIN/src/greet.rs")" >"$MAIN/src/greet.rs"
g "$MAIN" commit -am c2
edit_in 4 "$WT/src/greet.rs"
assert_eq "worktree: kb-code's own commit gives the line" "repo=proj&$GREET&line=2" "$asked"
stop_mock

# --- a name alone is never enough -------------------------------------------
repo_rows "$ROWS" proj /srv/repos/proj "$(head_of "$OTHER")"
port="$(free_port)"
start_mock "$port" "$ROWS" "$TRAILER_WHY_JSON"
edit_in 5 "$WT/src/greet.rs"
assert_empty "same name, other history: silent" "$out"
assert_empty "same name, other history: nothing asked" "$asked"
# ... and the operator can say so explicitly. kb-code's commit is not here, so
# there is no line to ask about.
edit_in 6 "$WT/src/greet.rs" "/nowhere=x:$MAIN/=proj"
assert_eq "KB_CODE_REPO_MAP: the main checkout's entry covers its worktree" "repo=proj&$GREET" "$asked"
edit_in 7 "$WT/src/greet.rs" "$MAIN=nosuch:$WT=proj"
assert_eq "KB_CODE_REPO_MAP: the worktree's own entry wins" "repo=proj&$GREET" "$asked"
edit_in 8 "$WT/src/greet.rs" "$MAIN=nosuch"
assert_empty "KB_CODE_REPO_MAP: an unregistered name asks nothing" "$asked"
stop_mock

# --- one registered repo, whose commit is in this repository but which is not
# the repo of this checkout --------------------------------------------------
only_row() { # <name> <head sha>: the daemon knows one repo
  repo_rows "$ROWS" "$1" "/srv/repos/$1" "$2"
  port="$(free_port)"
  start_mock "$port" "$ROWS" "$TRAILER_WHY_JSON"
}
FORK="$TMPROOT/forks/fork"
mkdir -p "$TMPROOT/forks"
g "$TMPROOT" clone "$MAIN" "$FORK"
printf '// fork\n' >>"$FORK/src/greet.rs"
g "$FORK" commit -am "fork only"
g "$MAIN" fetch "$OTHER" main
g "$MAIN" fetch "$FORK" main
assert_eq "fixture: both foreign commits are in the object store" "commit commit" \
  "$(git -C "$MAIN" cat-file -t "$(head_of "$OTHER")") $(git -C "$MAIN" cat-file -t "$(head_of "$FORK")")"
only_row proj "$(head_of "$OTHER")"
edit_in 13 "$WT/src/greet.rs"
assert_empty "same name, a fetched commit of another history: silent" "$out$asked"
stop_mock
only_row other "$(head_of "$OTHER")"
edit_in 14 "$WT/src/greet.rs"
assert_empty "another repo, only its fetched commit is here: silent" "$out$asked"
stop_mock
only_row fork "$(head_of "$FORK")"
edit_in 15 "$WT/src/greet.rs"
assert_empty "a fetched fork ahead of this checkout: silent" "$out$asked"
edit_in 16 "$WT/src/greet.rs" "$MAIN=fork"
assert_eq "... unless KB_CODE_REPO_MAP names it" "repo=fork&$GREET&line=3" "$asked"
stop_mock

# A merged subtree makes the library's commit a real ancestor of HEAD.
SUPER="$TMPROOT/super/app"
make_git_repo "$SUPER"
g "$SUPER" fetch "$OTHER" main
g "$SUPER" merge -s ours --no-commit --allow-unrelated-histories FETCH_HEAD
g "$SUPER" read-tree --prefix=vendor/lib/ -u FETCH_HEAD
g "$SUPER" commit -m "add the library as a subtree"
git -C "$SUPER" merge-base --is-ancestor "$(head_of "$OTHER")" HEAD &&
  ok "fixture: the subtree's commit is an ancestor of HEAD" ||
  bad "fixture: the subtree's commit is an ancestor of HEAD"
only_row lib "$(head_of "$OTHER")"
edit_in 17 "$SUPER/src/greet.rs"
assert_empty "a subtree's own repo does not answer for the parent: silent" "$out$asked"
stop_mock

# Same name: the history may be ahead of here, or settled by either HEAD, but a
# branch that went its own way from both is not the same line.
only_row proj "$(head_of "$FORK")"
edit_in 18 "$WT/src/greet.rs"
assert_eq "kb-code ahead of this checkout, fetched: matches" "repo=proj&$GREET&line=3" "$asked"
stop_mock
SIDE="$TMPROOT/trees/side"
g "$MAIN" worktree add -b side "$SIDE" "$OLD_HEAD"
printf '// side\n' >>"$SIDE/src/greet.rs"
g "$SIDE" commit -am "side only"
only_row proj "$(head_of "$MAIN")"
edit_in 19 "$SIDE/src/greet.rs"
assert_eq "a branch behind kb-code: the main checkout's HEAD settles it" "repo=proj&$GREET&line=3" "$asked"
stop_mock
only_row proj "$(head_of "$SIDE")"
edit_in 20 "$SIDE/src/greet.rs"
assert_eq "kb-code on this branch: the work tree's HEAD settles it" "repo=proj&$GREET&line=2" "$asked"
edit_in 21 "$MAIN/src/greet.rs"
assert_empty "kb-code on a branch that went another way: silent" "$out$asked"
stop_mock

# --- several registered repos hold the commit -------------------------------
repo_rows "$ROWS" proj /srv/a "$OLD_HEAD" fork /srv/b "$OLD_HEAD"
port="$(free_port)"
start_mock "$port" "$ROWS" "$TRAILER_WHY_JSON"
edit_in 9 "$WT/src/greet.rs"
assert_eq "two candidates: the one with the checkout's name" "repo=proj&$GREET&line=2" "$asked"
stop_mock
repo_rows "$ROWS" fork-a /srv/a "$OLD_HEAD" fork-b /srv/b "$OLD_HEAD"
port="$(free_port)"
start_mock "$port" "$ROWS" "$TRAILER_WHY_JSON"
edit_in 10 "$WT/src/greet.rs"
assert_empty "two candidates, neither named so: silent" "$out$asked"
stop_mock

# --- kb-code on this host: registered paths are real ------------------------
NESTED="$MAIN/.trees/inner"
g "$MAIN" worktree add -b inner "$NESTED"
repo_rows "$ROWS" registered "$MAIN" ""
port="$(free_port)"
start_mock "$port" "$ROWS" "$TRAILER_WHY_JSON"
edit_in 11 "$WT/src/greet.rs"
assert_eq "worktree of a registered checkout" "repo=registered&$GREET&line=3" "$asked"
edit_in 12 "$NESTED/src/greet.rs"
assert_eq "worktree INSIDE a registered checkout: its own path" "repo=registered&$GREET&line=3" "$asked"
stop_mock

echo
echo "== $PASS passed, $FAIL failed =="
[ "$FAIL" -eq 0 ]
