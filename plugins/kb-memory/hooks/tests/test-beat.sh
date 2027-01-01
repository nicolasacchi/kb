#!/usr/bin/env bash
# test-beat.sh — LSC-3: self-contained test matrix for kb-beat.sh (+ a
# small bonus section for kb-beat-throttle.sh, its PostToolUse gate).
# Runs the REAL scripts with KB_BEAT_DRYRUN=1 so the JSON body construction
# is exercised without any network call — no fake `kb` binary needed, `jq`
# and `curl` are real (kb-beat.sh only needs `curl`/`jq` to be ON PATH; the
# dryrun path never actually invokes curl).
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-beat.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
BEAT="$HOOKS_DIR/kb-beat.sh"
BEAT_THROTTLE="$HOOKS_DIR/kb-beat-throttle.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-beat-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

export KB_SESSIONS_DIR="$TMPROOT/sessions"
mkdir -p "$KB_SESSIONS_DIR"
export XDG_CACHE_HOME="$TMPROOT/cache"

echo "== kb-beat.sh (LSC-3 push collection) test matrix =="
echo "tmp root: $TMPROOT"
echo

# ---------------------------------------------------------------------
# helper: run kb-beat.sh in dry-run mode, capturing stdout + exit code.
# beat_dryrun <harness> <event> <stdin-json> [extra env assignments...]
# ---------------------------------------------------------------------
beat_dryrun() {
  local harness="$1" event="$2" stdin="$3"
  shift 3
  local out rc
  out="$(printf '%s' "$stdin" | env KB_BEAT_DRYRUN=1 "$@" "$BEAT" "$harness" "$event" 2>/dev/null)"
  rc=$?
  printf '%s\n' "$out"
  return "$rc"
}

jget() { printf '%s' "$1" | jq -r "$2" 2>/dev/null; }

# --- 1. Claude SessionStart -> event "start", core fields present --------
p1='{"session_id":"s-start-1","cwd":"/tmp/proj-a","source":"startup"}'
out1="$(beat_dryrun claude start "$p1")"; rc1=$?
if [ "$rc1" -eq 0 ] && [ "$(jget "$out1" '.v')" = "1" ] \
   && [ "$(jget "$out1" '.session_id')" = "s-start-1" ] \
   && [ "$(jget "$out1" '.harness')" = "claude" ] \
   && [ "$(jget "$out1" '.event')" = "start" ] \
   && [ "$(jget "$out1" '.cwd')" = "/tmp/proj-a" ] \
   && [ "$(jget "$out1" '.at')" != "null" ] \
   && [ "$(jget "$out1" '.lease_secs')" = "900" ]; then
  ok "SessionStart -> event=start, v=1, session_id/cwd/at/lease_secs populated"
else
  bad "SessionStart -> event=start (got: $out1, rc=$rc1)"
fi
case "$out1" in
  *'"host"'*) ok "start beat carries a host field" ;;
  *) bad "start beat should carry a host field (got: $out1)" ;;
esac

# --- 2. Claude UserPromptSubmit -> event "prompt" --------------------------
p2='{"session_id":"s-prompt-1","cwd":"/tmp/proj-a","prompt_id":"p1","permission_mode":"default","prompt":"hello"}'
out2="$(beat_dryrun claude prompt "$p2")"
if [ "$(jget "$out2" '.event')" = "prompt" ] && [ "$(jget "$out2" '.session_id')" = "s-prompt-1" ]; then
  ok "UserPromptSubmit -> event=prompt"
else
  bad "UserPromptSubmit -> event=prompt (got: $out2)"
fi

# --- 3. Claude Stop -> event "turn_end", last_line = last_assistant_message
p3='{"session_id":"s-stop-1","cwd":"/tmp/proj-a","hook_event_name":"Stop","last_assistant_message":"All done, tests pass."}'
out3="$(beat_dryrun claude turn_end "$p3")"
if [ "$(jget "$out3" '.event')" = "turn_end" ] \
   && [ "$(jget "$out3" '.last_line')" = "All done, tests pass." ]; then
  ok "Stop -> event=turn_end, last_line = last_assistant_message verbatim"
else
  bad "Stop -> event=turn_end + last_line (got: $out3)"
fi

# --- 4. last_line is TRUNCATED to 240 chars --------------------------------
longmsg="$(printf 'x%.0s' $(seq 1 400))"
p4="$(jq -nc --arg sid "s-stop-2" --arg cwd "/tmp/proj-a" --arg m "$longmsg" \
  '{session_id:$sid, cwd:$cwd, hook_event_name:"Stop", last_assistant_message:$m}')"
out4="$(beat_dryrun claude turn_end "$p4")"
ll4="$(jget "$out4" '.last_line')"
len4="${#ll4}"
if [ "$len4" -eq 240 ]; then
  ok "last_line truncated to exactly 240 chars (got length $len4)"
else
  bad "last_line truncated to exactly 240 chars (got length $len4)"
fi

# --- 5. last_line OMITTED when KB_BEAT_CONTENT=0 ---------------------------
out5="$(beat_dryrun claude turn_end "$p3" KB_BEAT_CONTENT=0)"
if printf '%s' "$out5" | jq -e 'has("last_line")' >/dev/null 2>&1; then
  bad "KB_BEAT_CONTENT=0 must omit last_line (got: $out5)"
else
  ok "KB_BEAT_CONTENT=0 omits last_line entirely"
fi

# --- 6. Claude Notification -> event "blocked", detail.reason from .message
p6='{"session_id":"s-notif-1","cwd":"/tmp/proj-a","message":"Claude needs your permission to use Bash"}'
out6="$(beat_dryrun claude blocked "$p6")"
if [ "$(jget "$out6" '.event')" = "blocked" ] \
   && [ "$(jget "$out6" '.detail.reason')" = "Claude needs your permission to use Bash" ]; then
  ok "Notification -> event=blocked, detail.reason from .message"
else
  bad "Notification -> event=blocked + detail.reason (got: $out6)"
fi
# a non-blocked event must never carry a detail key at all.
if printf '%s' "$out3" | jq -e 'has("detail")' >/dev/null 2>&1; then
  bad "a turn_end beat must not carry a detail key (got: $out3)"
else
  ok "non-blocked beats never carry a detail key"
fi

# --- 7. Claude SessionEnd -> event "end" ------------------------------------
p7='{"session_id":"s-end-1","cwd":"/tmp/proj-a","hook_event_name":"SessionEnd","reason":"other"}'
out7="$(beat_dryrun claude end "$p7")"
if [ "$(jget "$out7" '.event')" = "end" ] && [ "$(jget "$out7" '.session_id')" = "s-end-1" ]; then
  ok "SessionEnd -> event=end"
else
  bad "SessionEnd -> event=end (got: $out7)"
fi

# --- 8. codex: session_id resolved from the rollout's OWN --------------
#        session_meta.payload.id (ground truth), not re-derived, mirroring
#        kb-capture-codex.sh's own extraction exactly. The hook payload
#        itself carries no .session_id at all, matching codex's real shape.
rollout="$TMPROOT/codex-rollout.jsonl"
cat >"$rollout" <<'JSONL'
{"timestamp":"2026-08-01T00:00:00.000Z","type":"session_meta","payload":{"id":"codex-sess-99","timestamp":"2026-08-01T00:00:00.000Z","cwd":"/tmp/proj-b","originator":"codex_cli","cli_version":"0.99.0"}}
{"timestamp":"2026-08-01T00:00:01.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]}}
JSONL
p8="$(jq -nc --arg cwd "/tmp/proj-b" --arg tp "$rollout" '{cwd:$cwd, transcript_path:$tp}')"
out8="$(beat_dryrun codex turn_end "$p8")"
if [ "$(jget "$out8" '.session_id')" = "codex-sess-99" ] && [ "$(jget "$out8" '.harness')" = "codex" ]; then
  ok "codex: session_id resolved from rollout session_meta.payload.id"
else
  bad "codex: session_id resolved from rollout session_meta.payload.id (got: $out8)"
fi

# --- 9. codex: falls back to a bare .session_id when no resolvable rollout -
p9='{"cwd":"/tmp/proj-b","transcript_path":"/nonexistent/rollout.jsonl","session_id":"codex-fallback-1"}'
out9="$(beat_dryrun codex prompt "$p9")"
if [ "$(jget "$out9" '.session_id')" = "codex-fallback-1" ]; then
  ok "codex: falls back to bare .session_id when the rollout can't be read"
else
  bad "codex: falls back to bare .session_id when the rollout can't be read (got: $out9)"
fi

# --- 10. malformed stdin -> exits 0, sends nothing --------------------------
out10="$(printf 'this is not json at all' | env KB_BEAT_DRYRUN=1 "$BEAT" claude start 2>/dev/null)"
rc10=$?
if [ "$rc10" -eq 0 ] && [ -z "$out10" ]; then
  ok "malformed stdin -> exit 0, nothing printed/sent"
else
  bad "malformed stdin -> exit 0, nothing printed/sent (rc=$rc10, got: $out10)"
fi

# --- 11. empty stdin -> exits 0, sends nothing ------------------------------
out11="$(printf '' | env KB_BEAT_DRYRUN=1 "$BEAT" claude start 2>/dev/null)"
rc11=$?
if [ "$rc11" -eq 0 ] && [ -z "$out11" ]; then
  ok "empty stdin -> exit 0, nothing printed/sent"
else
  bad "empty stdin -> exit 0, nothing printed/sent (rc=$rc11, got: $out11)"
fi

# --- 12. KB_BEAT=0 -> exits 0, sends nothing, even with a valid payload ----
out12="$(printf '%s' "$p1" | env KB_BEAT=0 KB_BEAT_DRYRUN=1 "$BEAT" claude start 2>/dev/null)"
rc12=$?
if [ "$rc12" -eq 0 ] && [ -z "$out12" ]; then
  ok "KB_BEAT=0 -> exit 0, nothing printed/sent"
else
  bad "KB_BEAT=0 -> exit 0, nothing printed/sent (rc=$rc12, got: $out12)"
fi

# --- 13. KB_SESSIONS_DIR unset (kb not configured) -> exit 0, nothing ------
out13="$(printf '%s' "$p1" | env -u KB_SESSIONS_DIR KB_BEAT_DRYRUN=1 "$BEAT" claude start 2>/dev/null)"
rc13=$?
if [ "$rc13" -eq 0 ] && [ -z "$out13" ]; then
  ok "KB_SESSIONS_DIR unset -> exit 0, nothing printed/sent (kb not configured)"
else
  bad "KB_SESSIONS_DIR unset -> exit 0, nothing printed/sent (rc=$rc13, got: $out13)"
fi

# --- 14. missing harness/event argv -> exit 0, nothing --------------------
out14="$(printf '%s' "$p1" | env KB_BEAT_DRYRUN=1 "$BEAT" 2>/dev/null)"
rc14=$?
if [ "$rc14" -eq 0 ] && [ -z "$out14" ]; then
  ok "no harness/event argv -> exit 0, nothing printed/sent"
else
  bad "no harness/event argv -> exit 0, nothing printed/sent (rc=$rc14, got: $out14)"
fi

# --- 15. no session_id anywhere resolvable -> exit 0, nothing --------------
p15='{"cwd":"/tmp/proj-a"}'
out15="$(beat_dryrun claude start "$p15")"
rc15=$?
if [ "$rc15" -eq 0 ] && [ -z "$out15" ]; then
  ok "no resolvable session_id -> exit 0, nothing printed/sent"
else
  bad "no resolvable session_id -> exit 0, nothing printed/sent (rc=$rc15, got: $out15)"
fi

# --- 16. daemon unreachable (real curl, closed port) -> exits 0, and -------
#         returns fast (proves the POST is actually backgrounded rather than
#         this process blocking on curl's own --max-time 2 budget).
t0="$(date +%s%N)"
printf '%s' "$p1" | env KB_DAEMON_URL="http://127.0.0.1:39217" "$BEAT" claude start
rc16=$?
t1="$(date +%s%N)"
elapsed_ms=$(( (t1 - t0) / 1000000 ))
if [ "$rc16" -eq 0 ]; then
  ok "daemon unreachable (closed port) -> script still exits 0"
else
  bad "daemon unreachable (closed port) -> script still exits 0 (rc=$rc16)"
fi
if [ "$elapsed_ms" -lt 1900 ]; then
  ok "daemon unreachable -> script returns fast ($elapsed_ms ms, backgrounded not blocking)"
else
  bad "daemon unreachable -> script returns fast (took ${elapsed_ms}ms, expected < 1900ms)"
fi

echo
echo "== kb-beat-throttle.sh (PostToolUse heartbeat gate) bonus checks =="

# --- 17. first PostToolUse for a session fires immediately -----------------
p17='{"session_id":"s-tool-1","cwd":"/tmp/proj-a"}'
out17="$(printf '%s' "$p17" | env KB_BEAT_DRYRUN=1 "$BEAT_THROTTLE" claude 2>/dev/null)"
if [ "$(jget "$out17" '.event')" = "tool" ] && [ "$(jget "$out17" '.session_id')" = "s-tool-1" ]; then
  ok "first PostToolUse for a session fires a tool beat"
else
  bad "first PostToolUse for a session fires a tool beat (got: $out17)"
fi

# --- 18. a second call within the interval is throttled (silent) ----------
out18="$(printf '%s' "$p17" | env KB_BEAT_DRYRUN=1 KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS=180 "$BEAT_THROTTLE" claude 2>/dev/null)"
if [ -z "$out18" ]; then
  ok "a second PostToolUse within the interval is throttled (no beat)"
else
  bad "a second PostToolUse within the interval is throttled (got: $out18)"
fi

# --- 19. KB_BEAT_HEARTBEAT=0 disables the heartbeat outright ---------------
p19='{"session_id":"s-tool-2","cwd":"/tmp/proj-a"}'
out19="$(printf '%s' "$p19" | env KB_BEAT_HEARTBEAT=0 KB_BEAT_DRYRUN=1 "$BEAT_THROTTLE" claude 2>/dev/null)"
if [ -z "$out19" ]; then
  ok "KB_BEAT_HEARTBEAT=0 disables the heartbeat outright"
else
  bad "KB_BEAT_HEARTBEAT=0 disables the heartbeat outright (got: $out19)"
fi

# --- 20. an interval of 0 lets the NEXT call through immediately -----------
out20="$(printf '%s' "$p17" | env KB_BEAT_DRYRUN=1 KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS=0 "$BEAT_THROTTLE" claude 2>/dev/null)"
if [ "$(jget "$out20" '.event')" = "tool" ]; then
  ok "min-interval=0 lets a repeat call through immediately"
else
  bad "min-interval=0 lets a repeat call through immediately (got: $out20)"
fi

echo
echo "== OL PRES1: write-tool beats carry paths =="

HOOKS_JSON="$HOOKS_DIR/hooks.json"

# --- 21. hooks.json: ONE PostToolUse group; the write-tool beat rides the throttle
if jq -e '
     .hooks.PostToolUse as $g
     | ($g | length) == 1
     and ($g[0].matcher == null)
     and ($g[0].hooks | map(.command) == [
          "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-capture-throttle.sh\"",
          "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-beat-throttle.sh\" claude"])
   ' "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: a single PostToolUse group (no second hook process tree per edit)"
else
  bad "hooks.json PostToolUse must be one group, capture-throttle + beat-throttle"
fi

wt() { # wt <tool_name> <cwd> <tool_input-json> [env...]
  local tool="$1" cwd="$2" ti="$3"
  shift 3
  beat_dryrun claude tool "{\"session_id\":\"s-wt\",\"cwd\":\"$cwd\",\"tool_name\":\"$tool\",\"tool_input\":$ti}" "$@"
}

# --- 22. the four write tools carry paths; Read/Bash carry none ------------
for pair in 'Edit:file_path' 'Write:file_path' 'MultiEdit:file_path' 'NotebookEdit:notebook_path'; do
  t="${pair%%:*}"; k="${pair##*:}"
  o="$(wt "$t" /tmp/proj-a "{\"$k\":\"/tmp/proj-a/src/x.rs\"}")"
  if [ "$(jget "$o" '.detail.tool')" = "$t" ] \
     && [ "$(jget "$o" '.detail.paths | join(",")')" = "/tmp/proj-a/src/x.rs" ] \
     && [ "$(jget "$o" '.detail.root')" = "/tmp/proj-a" ] \
     && [ "$(jget "$o" '.detail.project')" = "proj-a" ]; then
    ok "$t beat carries detail.tool + detail.paths + root/project (non-git cwd falls back to cwd)"
  else
    bad "$t beat carries paths (got: $o)"
  fi
done
for t in Read Bash; do
  o="$(wt "$t" /tmp/proj-a '{"file_path":"/tmp/proj-a/x","command":"ls"}')"
  if [ "$(jget "$o" '.detail')" = "null" ]; then
    ok "$t beat carries no detail at all"
  else
    bad "$t beat carries no detail (got: $o)"
  fi
done

# --- 23. relative path joined onto cwd; lexically normalised ---------------
o="$(wt Edit /tmp/proj-a '{"file_path":"src/../lib/a.rs"}')"
if [ "$(jget "$o" '.detail.paths | join(",")')" = "/tmp/proj-a/lib/a.rs" ]; then
  ok "relative path is joined onto cwd and lexically normalised"
else
  bad "relative path join (got: $o)"
fi

# --- 24. `..` escape, control chars, over-long paths are dropped -----------
o="$(wt Edit /tmp/proj-a '{"file_path":"../../../../etc/passwd"}')"
if [ "$(jget "$o" '.detail.paths')" = "null" ]; then
  ok "a relative path whose .. climbs out of its base is dropped"
else
  bad ".. escape dropped (got: $o)"
fi
o="$(wt Edit /tmp/proj-a '{"file_path":"/tmp/proj-a/../../../x"}')"
if [ "$(jget "$o" '.detail.paths')" = "null" ]; then
  ok "an absolute path whose .. climbs past / is dropped"
else
  bad "absolute .. escape dropped (got: $o)"
fi
o="$(wt Edit /tmp/proj-a '{"file_path":"/tmp/proj-a/a\tb"}')"
if [ "$(jget "$o" '.detail.paths')" = "null" ]; then
  ok "a path carrying a control character is dropped"
else
  bad "control char dropped (got: $o)"
fi
long="$(printf 'a%.0s' $(seq 1 1100))"
o="$(wt Edit /tmp/proj-a "{\"file_path\":\"/tmp/proj-a/$long\"}")"
if [ "$(jget "$o" '.detail.paths')" = "null" ]; then
  ok "an over-long (>1024 byte) path is dropped"
else
  bad "over-long path dropped (got: $o)"
fi

# --- 25. at most 8 paths ---------------------------------------------------
edits="$(jq -nc '[range(0;9) | {file_path: "/tmp/proj-a/f\(.).rs"}]')"
o="$(wt MultiEdit /tmp/proj-a "{\"edits\":$edits}")"
if [ "$(jget "$o" '.detail.paths | length')" = "8" ] \
   && [ "$(jget "$o" '.detail.paths[7]')" = "/tmp/proj-a/f7.rs" ]; then
  ok "the 9th path is truncated (max 8)"
else
  bad "9th path truncated (got: $o)"
fi

# --- 26. KB_BEAT_PATHS=0 removes every file-presence field -----------------
o="$(wt Edit /tmp/proj-a '{"file_path":"/tmp/proj-a/x"}' KB_BEAT_PATHS=0)"
if [ "$(jget "$o" '.detail')" = "null" ]; then
  ok "KB_BEAT_PATHS=0 removes detail.tool/paths/root/project"
else
  bad "KB_BEAT_PATHS=0 (got: $o)"
fi

# --- 27. KB_BEAT=0 prints nothing -----------------------------------------
o="$(wt Edit /tmp/proj-a '{"file_path":"/tmp/proj-a/x"}' KB_BEAT=0)"
if [ -z "$o" ]; then ok "KB_BEAT=0 prints nothing"; else bad "KB_BEAT=0 (got: $o)"; fi

# --- 28. non-tool events never carry paths; blocked keeps reason only ------
o="$(beat_dryrun claude prompt '{"session_id":"s-wt","cwd":"/tmp/proj-a","tool_name":"Edit","tool_input":{"file_path":"/tmp/proj-a/x"}}')"
if [ "$(jget "$o" '.detail')" = "null" ]; then
  ok "a non-tool event never carries paths"
else
  bad "non-tool event paths (got: $o)"
fi
o="$(beat_dryrun claude blocked '{"session_id":"s-wt","cwd":"/tmp/proj-a","notification_type":"elicitation_dialog","message":"Claude Code needs your input","tool_name":"Edit","tool_input":{"file_path":"/tmp/proj-a/x"}}')"
if [ "$(jget "$o" '.detail | keys | join(",")')" = "call,reason" ]; then
  ok "blocked keeps detail.reason and the name of the form only"
else
  bad "blocked detail (got: $o)"
fi

# --- 29. malformed JSON still exits 0 with nothing --------------------------
o="$(printf '%s' '{not json' | env KB_BEAT_DRYRUN=1 "$BEAT" claude tool 2>/dev/null)"; rc=$?
if [ "$rc" -eq 0 ] && [ -z "$o" ]; then ok "malformed JSON still exits 0"; else bad "malformed JSON (rc=$rc, got: $o)"; fi
o="$(printf '%s' '{"session_id":"s-wt","cwd":"/tmp/proj-a","tool_name":"Edit","tool_input":"oops"}' | env KB_BEAT_DRYRUN=1 "$BEAT" claude tool 2>/dev/null)"; rc=$?
if [ "$rc" -eq 0 ] && [ "$(jget "$o" '.event')" = "tool" ] && [ "$(jget "$o" '.detail.paths')" = "null" ]; then
  ok "a non-object tool_input degrades to a path-less beat"
else
  bad "non-object tool_input (rc=$rc, got: $o)"
fi

# --- 30. repo identity: worktree root + MAIN checkout project, cached ------
if command -v git >/dev/null 2>&1; then
  REPO="$TMPROOT/mainrepo"
  mkdir -p "$REPO/sub"
  git -C "$REPO" init -q 2>/dev/null
  git -C "$REPO" -c user.name=t -c user.email=t@example.invalid commit -q --allow-empty -m init 2>/dev/null
  git -C "$REPO" worktree add -q "$TMPROOT/wt-feature" -b feature 2>/dev/null
  REPO_REAL="$(cd "$REPO" && pwd -P)"
  WT_REAL="$(cd "$TMPROOT/wt-feature" && pwd -P)"
  o="$(wt Edit "$REPO_REAL/sub" "{\"file_path\":\"$REPO_REAL/sub/a.rs\"}")"
  if [ "$(jget "$o" '.detail.root')" = "$REPO_REAL" ] && [ "$(jget "$o" '.detail.project')" = "mainrepo" ]; then
    ok "git checkout: root = worktree top-level, project = main checkout basename"
  else
    bad "git root/project (got: $o)"
  fi
  o="$(beat_dryrun claude tool "{\"session_id\":\"s-wt2\",\"cwd\":\"$WT_REAL\",\"tool_name\":\"Write\",\"tool_input\":{\"file_path\":\"$WT_REAL/b.rs\"}}")"
  if [ "$(jget "$o" '.detail.root')" = "$WT_REAL" ] && [ "$(jget "$o" '.detail.project')" = "mainrepo" ]; then
    ok "linked worktree: root = the worktree, project = the MAIN checkout's basename"
  else
    bad "worktree root/project (got: $o)"
  fi
  # cached: wreck the repo; the second beat for the same (session, cwd) must
  # still answer from the cache file rather than re-running git.
  rm -rf "$REPO_REAL/.git"
  o="$(wt Edit "$REPO_REAL/sub" "{\"file_path\":\"$REPO_REAL/sub/a.rs\"}")"
  if [ "$(jget "$o" '.detail.project')" = "mainrepo" ] && [ "$(jget "$o" '.detail.root')" = "$REPO_REAL" ]; then
    ok "repo identity is cached per (session, cwd), not recomputed per beat"
  else
    bad "repo identity cache (got: $o)"
  fi
else
  ok "git not installed: repo-identity checks skipped"
fi

echo
echo "== OL IDEA1: blocked on you =="

# marker_path <session_id> — mirrors kb-beat.sh's beat-blocked-<hook_sid_key>.
# shellcheck disable=SC1091
. "$HOOKS_DIR/kb-hook-lib.sh"
marker_path() { printf '%s/kb/beat-blocked-%s' "$XDG_CACHE_HOME" "$(hook_sid_key "$1")"; }

# --- 30. the Notification fixture: which texts block, reason, tool, marker --
FIXTURE="$SCRIPT_DIR/fixtures/claude-notifications.json"
ncases="$(jq '.cases | length' "$FIXTURE")"
if [ "${ncases:-0}" -ge 20 ]; then
  ok "notification fixture has $ncases cases"
else
  bad "notification fixture too small (${ncases:-0})"
fi
i=0
while [ "$i" -lt "${ncases:-0}" ]; do
  cname="$(jq -r ".cases[$i].case" "$FIXTURE")"
  charness="$(jq -r ".cases[$i].harness" "$FIXTURE")"
  cpayload="$(jq -c ".cases[$i].payload" "$FIXTURE")"
  csid="$(jq -r ".cases[$i].payload.session_id" "$FIXTURE")"
  cout="$(beat_dryrun "$charness" blocked "$cpayload")"
  fail=""
  if [ "$(jq -r ".cases[$i].expect.beat" "$FIXTURE")" = "true" ]; then
    [ "$(jget "$cout" '.event')" = "blocked" ] || fail="no blocked beat"
    want_reason="$(jq -r ".cases[$i].expect.reason // empty" "$FIXTURE")"
    if [ -n "$want_reason" ] && [ "$(jget "$cout" '.detail.reason')" != "$want_reason" ]; then fail="reason"; fi
    want_len="$(jq -r ".cases[$i].expect.reason_len // empty" "$FIXTURE")"
    if [ -n "$want_len" ] && [ "$(printf '%s' "$cout" | jq -r '.detail.reason | length')" != "$want_len" ]; then fail="reason length"; fi
    want_tool="$(jq -r ".cases[$i].expect.tool // empty" "$FIXTURE")"
    if [ -n "$want_tool" ]; then
      [ "$(jget "$cout" '.detail.tool')" = "$want_tool" ] || fail="tool"
    else
      printf '%s' "$cout" | jq -e '.detail | has("tool")' >/dev/null 2>&1 && fail="unexpected tool"
    fi
    mp="$(marker_path "$csid")"
    if [ "$charness" = "claude" ]; then
      # agent TAB call: only a form has a name of its own.
      want_marker="$(jq -r ".cases[$i] | (.expect.marker // \"\") + \"\t\" +
        (if (.payload.notification_type // \"\" | startswith(\"elicitation_\")) then \"elicitation:-\" else \"\" end)" "$FIXTURE")"
      if [ ! -f "$mp" ] || [ "$(cat "$mp")" != "$want_marker" ]; then fail="marker"; fi
    else
      [ ! -e "$mp" ] || fail="unexpected marker"
    fi
  else
    [ -z "$cout" ] || fail="a beat was sent: $cout"
    [ ! -e "$(marker_path "$csid")" ] || fail="unexpected marker"
  fi
  if [ -z "$fail" ]; then ok "fixture: $cname"; else bad "fixture: $cname ($fail)"; fi
  i=$((i + 1))
done

# --- 31. the blocked beat carries detail.tool (existing case 6 shape) -------
if [ "$(jget "$out6" '.detail.tool')" = "Bash" ]; then
  ok "blocked beat carries detail.tool=Bash"
else
  bad "blocked beat carries detail.tool (got: $out6)"
fi

# --- 32. throttle: the PostToolUse of the call that asked emits unblocked ------
tb() { # tb <session_id> [agent_id] [env...]
  local sid="$1" agent="${2:-}"
  shift 2 2>/dev/null || shift $#
  local p="{\"session_id\":\"$sid\",\"cwd\":\"/tmp/p\",\"tool_name\":\"Bash\""
  [ -z "$agent" ] || p="$p,\"agent_id\":\"$agent\""
  printf '%s}' "$p" | env KB_BEAT_DRYRUN=1 "$@" "$BEAT_THROTTLE" claude 2>/dev/null
}
bl() { # bl <session_id> [agent_id]: the permission request of the same call
  local p="{\"session_id\":\"$1\",\"cwd\":\"/tmp/p\",\"tool_name\":\"Bash\""
  [ -z "${2:-}" ] || p="$p,\"agent_id\":\"$2\""
  printf '%s}' "$p" | env KB_BEAT_DRYRUN=1 "$HOOKS_DIR/kb-beat-permission.sh"
}
bl s-ub1
o="$(tb s-ub1)"
if [ "$(jget "$o" '.event')" = "unblocked" ] && [ "$(printf '%s\n' "$o" | grep -c '"event"')" = "1" ] \
   && [ ! -e "$(marker_path s-ub1)" ]; then
  ok "blocked(main) then PostToolUse emits exactly one unblocked and clears the marker"
else
  bad "unblocked on the first PostToolUse (got: $o)"
fi
o="$(tb s-ub1)"
if [ -z "$o" ]; then ok "a second PostToolUse inside the interval prints nothing"; else bad "second PostToolUse (got: $o)"; fi

# subagent: another agent's tool does not resolve the block.
bl s-ub2 a1
mkdir -p "$XDG_CACHE_HOME/kb" && touch "$XDG_CACHE_HOME/kb/beat-heartbeat-$(hook_sid_key s-ub2)"
o="$(tb s-ub2 a2)"
if [ -z "$o" ] && [ -f "$(marker_path s-ub2)" ]; then
  ok "blocked(a1) then PostToolUse(a2) emits no unblocked and keeps the marker"
else
  bad "other agent must not unblock (got: $o)"
fi
o="$(tb s-ub2 a1)"
if [ "$(jget "$o" '.event')" = "unblocked" ] && [ ! -e "$(marker_path s-ub2)" ]; then
  ok "blocked(a1) then PostToolUse(a1) emits unblocked"
else
  bad "same agent unblocks (got: $o)"
fi

# lifecycle beat: KB_BEAT_HEARTBEAT=0 still emits it.
bl s-ub3
o="$(tb s-ub3 "" KB_BEAT_HEARTBEAT=0)"
if [ "$(jget "$o" '.event')" = "unblocked" ]; then
  ok "KB_BEAT_HEARTBEAT=0 still emits the unblocked lifecycle beat"
else
  bad "heartbeat kill switch must not swallow unblocked (got: $o)"
fi

# a prompt clears the marker, so a later PostToolUse emits no unblocked.
bl s-ub4
beat_dryrun claude prompt '{"session_id":"s-ub4","cwd":"/tmp/p"}' >/dev/null
touch "$XDG_CACHE_HOME/kb/beat-heartbeat-$(hook_sid_key s-ub4)"
o="$(tb s-ub4)"
if [ ! -e "$(marker_path s-ub4)" ] && [ -z "$o" ]; then
  ok "blocked then prompt removes the marker; no later unblocked"
else
  bad "prompt must clear the marker (got: $o)"
fi

# omp never emits unblocked from the throttle.
beat_dryrun omp blocked '{"session_id":"s-ub5","cwd":"/tmp/p","message":"bash: approval required"}' >/dev/null
o="$(printf '%s' '{"session_id":"s-ub5","cwd":"/tmp/p"}' | env KB_BEAT_DRYRUN=1 "$BEAT_THROTTLE" omp 2>/dev/null)"
if [ "$(jget "$o" '.event')" != "unblocked" ]; then
  ok "omp's throttle input never emits unblocked"
else
  bad "omp must not unblock via the throttle (got: $o)"
fi

# --- 33. hooks.json: Notification stays matcher-less ------------------------
if jq -e '.hooks.Notification | length == 1 and (.[0] | has("matcher") | not)
          and (.[0].hooks[0].command | endswith("kb-beat.sh\" claude blocked"))' \
     "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: Notification group has no matcher and calls kb-beat.sh claude blocked"
else
  bad "hooks.json Notification group shape"
fi

echo "== OL PRES2: worktree basename + write-tool beats through the throttle =="

# --- 34. a linked worktree carries detail.worktree (basename); main does not -
if command -v git >/dev/null 2>&1; then
  REPO2="$TMPROOT/wtmain"
  mkdir -p "$REPO2"
  git -C "$REPO2" init -q 2>/dev/null
  git -C "$REPO2" -c user.name=t -c user.email=t@example.invalid commit -q --allow-empty -m init 2>/dev/null
  git -C "$REPO2" worktree add -q "$TMPROOT/wt-x" -b wtx 2>/dev/null
  R2="$(cd "$REPO2" && pwd -P)"
  W2="$(cd "$TMPROOT/wt-x" && pwd -P)"
  o="$(beat_dryrun claude tool "{\"session_id\":\"s-w1\",\"cwd\":\"$W2\",\"tool_name\":\"Edit\",\"tool_input\":{\"file_path\":\"$W2/a.rs\"}}")"
  if [ "$(jget "$o" '.detail.worktree')" = "wt-x" ] && [ "$(jget "$o" '.detail.project')" = "wtmain" ]; then
    ok "linked worktree beat carries detail.worktree = basename (never a path)"
  else
    bad "detail.worktree for a linked worktree (got: $o)"
  fi
  o="$(beat_dryrun claude tool "{\"session_id\":\"s-w2\",\"cwd\":\"$R2\",\"tool_name\":\"Edit\",\"tool_input\":{\"file_path\":\"$R2/a.rs\"}}")"
  if [ "$(jget "$o" '.detail | has("worktree")')" = "false" ]; then
    ok "main checkout beat carries no detail.worktree"
  else
    bad "main checkout must not carry worktree (got: $o)"
  fi
  # same-named worktree dir (basename equals project) is still a worktree
  mkdir -p "$TMPROOT/same"
  git -C "$REPO2" worktree add -q "$TMPROOT/same/wtmain" -b same 2>/dev/null
  S2="$(cd "$TMPROOT/same/wtmain" && pwd -P)"
  o="$(beat_dryrun claude tool "{\"session_id\":\"s-w3\",\"cwd\":\"$S2\",\"tool_name\":\"Edit\",\"tool_input\":{\"file_path\":\"$S2/a.rs\"}}")"
  if [ "$(jget "$o" '.detail.worktree')" = "wtmain" ]; then
    ok "a worktree whose directory is named like the project is still reported"
  else
    bad "same-named worktree (got: $o)"
  fi
else
  ok "git not installed: worktree checks skipped"
fi

# --- 35. write tools bypass the throttle gate; other tools stay throttled ---
tw() { # tw <session> <tool_name> [env...]
  local sid="$1" tool="$2"
  shift 2
  printf '{"session_id":"%s","cwd":"/tmp/proj-a","tool_name":"%s","tool_input":{"file_path":"/tmp/proj-a/x.rs"}}' "$sid" "$tool" \
    | env KB_BEAT_DRYRUN=1 KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS=180 "$@" "$BEAT_THROTTLE" claude 2>/dev/null
}
tw s-gate Read >/dev/null   # first call opens the gate window
o="$(tw s-gate Read)"
if [ -z "$o" ]; then ok "a Read inside the interval stays throttled"; else bad "Read must stay throttled (got: $o)"; fi
o="$(tw s-gate Bash)"
if [ -z "$o" ]; then ok "a Bash call inside the interval stays throttled"; else bad "Bash must stay throttled (got: $o)"; fi
for t in Edit Write MultiEdit NotebookEdit; do
  o="$(tw s-gate "$t")"
  if [ "$(jget "$o" '.event')" = "tool" ] && [ "$(jget "$o" '.detail.tool')" = "$t" ] \
     && [ "$(jget "$o" '.detail.paths | length')" = "1" ]; then
    ok "$t passes the throttle gate and carries its path"
  else
    bad "$t must bypass the throttle (got: $o)"
  fi
done
o="$(tw s-gate2 Edit KB_BEAT_HEARTBEAT=0)"
if [ "$(jget "$o" '.detail.tool')" = "Edit" ]; then
  ok "KB_BEAT_HEARTBEAT=0 kills the heartbeat only, not the write-tool presence beat"
else
  bad "KB_BEAT_HEARTBEAT=0 must keep write-tool beats (got: $o)"
fi
o="$(tw s-gate3 Read KB_BEAT_HEARTBEAT=0)"
if [ -z "$o" ]; then ok "KB_BEAT_HEARTBEAT=0 still silences a non-write tool"; else bad "heartbeat off (got: $o)"; fi
o="$(tw s-gate4 Edit KB_BEAT=0)"
if [ -z "$o" ]; then ok "KB_BEAT=0 silences write-tool beats too"; else bad "KB_BEAT=0 (got: $o)"; fi
tw s-gate5 Read >/dev/null
o="$(tw s-gate5 Edit KB_BEAT_PATHS=0)"
if [ -z "$o" ]; then
  ok "KB_BEAT_PATHS=0 leaves a write tool throttled like any other tool"
else
  bad "KB_BEAT_PATHS=0 must not bypass the gate (got: $o)"
fi

echo
echo "== OL IDEA4: kb-beat-pretool.sh (deduped tool-START beat) =="

PRETOOL="$HOOKS_DIR/kb-beat-pretool.sh"
. "$HOOKS_DIR/kb-hook-lib.sh"

# pt <payload-json> [env assignments...] -> stdout of one dry-run run
pt() {
  local payload="$1"
  shift
  printf '%s' "$payload" | env KB_BEAT_DRYRUN=1 "$@" "$PRETOOL" claude 2>/dev/null
}
ptp() { # ptp <sid> <tool> [extra-json-members]
  jq -nc --arg sid "$1" --arg t "$2" '{session_id:$sid, cwd:"/tmp/p", tool_name:$t,
    tool_input:{command:"SECRET-COMMAND-MARKER"}}'
}

# --- 34. executable; first call sends event=tool + detail.tool/phase --------
if [ -x "$PRETOOL" ]; then ok "kb-beat-pretool.sh is executable"; else bad "kb-beat-pretool.sh must be executable (-x)"; fi
o="$(pt "$(ptp s-pt1 Bash)")"
if [ "$(jget "$o" '.event')" = "tool" ] && [ "$(jget "$o" '.detail.tool')" = "Bash" ] \
   && [ "$(jget "$o" '.detail.phase')" = "start" ] && [ "$(jget "$o" '.session_id')" = "s-pt1" ]; then
  ok "first Bash call sends event=tool, detail.tool=Bash, detail.phase=start"
else
  bad "first Bash call (got: $o)"
fi
case "$o" in
  *SECRET-COMMAND-MARKER*) bad "the beat body must never carry tool_input (got: $o)" ;;
  *) ok "the body carries the tool name only, never tool_input" ;;
esac
if printf '%s' "$o" | jq -e '.detail | has("paths") or has("root") or has("project")' >/dev/null 2>&1; then
  bad "a tool-start beat must not carry paths/root/project (got: $o)"
else
  ok "a tool-start beat carries no paths/root/project even for a write tool name"
fi
o="$(pt "$(ptp s-pt1w Edit)")"
if [ "$(jget "$o" '.detail.tool')" = "Edit" ] && [ "$(jget "$o" '.detail.paths')" = "null" ]; then
  ok "an Edit tool-start beat names the tool and extracts no paths"
else
  bad "Edit tool-start beat (got: $o)"
fi

# --- 35. dedupe: repeat within the interval silent; a name change sends -----
o="$(pt "$(ptp s-pt1 Bash)")"
if [ -z "$o" ]; then ok "a repeat Bash call within the interval is silent"; else bad "repeat Bash call (got: $o)"; fi
o="$(pt "$(ptp s-pt1 Read)")"
if [ "$(jget "$o" '.detail.tool')" = "Read" ]; then ok "Read (a name change) sends"; else bad "Read name change (got: $o)"; fi
o="$(pt "$(ptp s-pt1 Read)")"
if [ -z "$o" ]; then ok "an immediate repeat of Read is silent"; else bad "repeat Read (got: $o)"; fi
o="$(pt "$(ptp s-pt1 Read)" KB_BEAT_TOOLS_MIN_INTERVAL_SECS=0)"
if [ "$(jget "$o" '.detail.tool')" = "Read" ]; then
  ok "a repeat Read with KB_BEAT_TOOLS_MIN_INTERVAL_SECS=0 sends"
else
  bad "repeat Read with interval 0 (got: $o)"
fi
# the interval is a real clock: a marker older than the interval re-sends.
ptmark="$XDG_CACHE_HOME/kb/beat-tool-$(hook_sid_key s-pt1)"
printf 'Read\n%s\n' "$(( $(date +%s) - 600 ))" >"$ptmark"
o="$(pt "$(ptp s-pt1 Read)")"
if [ "$(jget "$o" '.detail.tool')" = "Read" ]; then
  ok "a repeat Read past the default 180s interval sends"
else
  bad "repeat Read past the interval (got: $o)"
fi
# a marker from before the epoch line (the bare name) is dated by its mtime.
printf 'Read' >"$ptmark"
o="$(pt "$(ptp s-pt1 Read)")"
[ -z "$o" ] && ok "a fresh old-format marker still throttles" || bad "old-format marker ignored (got: $o)"
touch -d "@$(( $(date +%s) - 600 ))" "$ptmark"
o="$(pt "$(ptp s-pt1 Read)")"
[ "$(jget "$o" '.detail.tool')" = "Read" ] && ok "an old-format marker past the interval sends" || bad "aged old-format marker (got: $o)"
hbmark="$XDG_CACHE_HOME/kb/beat-heartbeat-$(hook_sid_key s-hb-old)"
: >"$hbmark"
touch -d "@$(( $(date +%s) - 600 ))" "$hbmark"
o="$(tw s-hb-old Read)"
[ "$(jget "$o" '.event')" = "tool" ] && ok "an old heartbeat marker past the interval sends" || bad "aged old heartbeat marker (got: $o)"
o="$(tw s-hb-old Read)"
[ -z "$o" ] && ok "and the marker it left throttles the next call" || bad "heartbeat after upgrade (got: $o)"

# --- 36. subagent tool calls never name the parent's last tool --------------
o="$(pt "$(jq -nc '{session_id:"s-pt2", cwd:"/tmp/p", tool_name:"Bash", agent_id:"agent-7"}')")"
if [ -z "$o" ]; then ok "a payload with a non-empty agent_id is silent"; else bad "agent_id payload (got: $o)"; fi
# an empty tool_name must not shift fields (agent_id must not become the tool).
o="$(pt "$(jq -nc '{session_id:"s-pt2", cwd:"/tmp/p", agent_id:"agent-7"}')")"
if [ -z "$o" ]; then ok "an agent_id payload with no tool_name is silent (no field shift)"; else bad "agent_id without tool_name (got: $o)"; fi

# --- 37. each kill switch is silent -----------------------------------------
for sw in KB_BEAT=0 KB_BEAT_HEARTBEAT=0 KB_BEAT_TOOLS=0; do
  o="$(pt "$(ptp "s-pt-$sw" Bash)" "$sw")"
  if [ -z "$o" ]; then ok "$sw is silent"; else bad "$sw must be silent (got: $o)"; fi
done

# --- 38. never blocks, never prints for degenerate input ---------------------
for bad_in in '' 'not json' '{}' '{"session_id":"s-pt3"}' '{"tool_name":"Bash"}' '[1,2]'; do
  o="$(printf '%s' "$bad_in" | env KB_BEAT_DRYRUN=1 "$PRETOOL" claude 2>/dev/null)"; rc=$?
  if [ "$rc" -eq 0 ] && [ -z "$o" ]; then ok "degenerate stdin ($bad_in) -> exit 0, empty stdout"; else bad "degenerate stdin $bad_in (rc=$rc, got: $o)"; fi
done
o="$(printf '%s' "$(ptp s-pt4 Bash)" | env -u KB_SESSIONS_DIR KB_BEAT_DRYRUN=1 "$PRETOOL" claude 2>/dev/null)"
if [ -z "$o" ]; then ok "no KB_SESSIONS_DIR -> silent no-op"; else bad "no KB_SESSIONS_DIR (got: $o)"; fi

# --- 39. kb-beat.sh: third argument is optional and strictly `start` --------
o="$(printf '%s' "$(ptp s-pt5 Bash)" | env KB_BEAT_DRYRUN=1 "$BEAT" claude tool 2>/dev/null)"
if [ "$(jget "$o" 'has("detail")')" = "false" ]; then
  ok "kb-beat.sh tool with no third argument still has no detail"
else
  bad "kb-beat.sh tool without phase must have no detail (got: $o)"
fi
o="$(printf '%s' "$(ptp s-pt5 Bash)" | env KB_BEAT_DRYRUN=1 "$BEAT" claude tool bogus 2>/dev/null)"
if [ "$(jget "$o" 'has("detail")')" = "false" ]; then
  ok "an unknown third argument is ignored"
else
  bad "unknown third argument must be ignored (got: $o)"
fi
o="$(printf '%s' "$(ptp s-pt5 Bash)" | env KB_BEAT_DRYRUN=1 "$BEAT" claude prompt start 2>/dev/null)"
if [ "$(jget "$o" 'has("detail")')" = "false" ]; then
  ok "a start third argument is honoured only on the tool event"
else
  bad "phase=start on a non-tool event must be ignored (got: $o)"
fi
long="$(printf 'T%.0s' $(seq 1 200))"
o="$(printf '%s' "$(ptp s-pt5 "$long")" | env KB_BEAT_DRYRUN=1 "$BEAT" claude tool start 2>/dev/null)"
if [ "$(jget "$o" '.detail.tool | length')" = "64" ]; then
  ok "detail.tool is capped at 64 bytes client-side"
else
  bad "detail.tool cap (got: $o)"
fi

# --- 40. hooks.json wiring ---------------------------------------------------
if jq -e '
     (.hooks.PreToolUse | length) >= 1
     and (.hooks.PreToolUse[0] | has("matcher") | not)
     and (.hooks.PreToolUse[0].hooks | length) == 1
     and (.hooks.PreToolUse[0].hooks[0].command == "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-beat-pretool.sh\" claude")
     and (.hooks.PreToolUse[0].hooks[0].timeout == 5)
   ' "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: the first (matcher-less) PreToolUse group runs kb-beat-pretool.sh claude (timeout 5)"
else
  bad "hooks.json PreToolUse group shape"
fi
if jq -e '
     .hooks.PostToolUse[0] as $g
     | ($g | has("matcher") | not)
     and ($g.hooks | map(.command) == [
          "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-capture-throttle.sh\"",
          "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-beat-throttle.sh\" claude"])
   ' "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: the matcher-less PostToolUse group still runs capture-throttle + beat-throttle"
else
  bad "hooks.json PostToolUse matcher-less group changed"
fi

# =====================================================================
# OL PRES4 - file presence and blocked-on-you beyond Claude. Each harness is
# fed the payload shape its own hook documentation gives (codex: snake_case
# with apply_patch's patch text in tool_input.command; grok: camelCase; omp/opencode: the extension's normalised payload).
# =====================================================================
echo
echo "== PRES4: presence + blocked beats for codex / omp / opencode / grok =="
CWD4="/tmp/proj-p4"

# --- 40. codex apply_patch: every file header in the patch is a path --------
PATCH='*** Begin Patch\n*** Update File: src/a.rs\n@@\n-x\n+y\n*** Add File: b/c.rs\n+z\n*** Delete File: old.rs\n*** Move to: moved.rs\n*** End Patch'
cp_payload="$(jq -nc --arg c "$(printf '%b' "$PATCH")" --arg cwd "$CWD4" \
  '{session_id:"p4-codex",cwd:$cwd,hook_event_name:"PostToolUse",tool_name:"apply_patch",tool_input:{command:$c}}')"
o="$(beat_dryrun codex tool "$cp_payload")"
if [ "$(jget "$o" '.detail.tool')" = "apply_patch" ] \
   && [ "$(jget "$o" '.detail.paths | join(",")')" = "$CWD4/src/a.rs,$CWD4/b/c.rs,$CWD4/old.rs,$CWD4/moved.rs" ] \
   && [ "$(jget "$o" '.detail.root')" = "$CWD4" ] && [ "$(jget "$o" '.detail.project')" = "proj-p4" ] \
   && [ "$(jget "$o" '.harness')" = "codex" ]; then
  ok "codex apply_patch: the four patch file headers become detail.paths with root/project"
else
  bad "codex apply_patch paths (got: $o)"
fi
o="$(beat_dryrun codex tool "$cp_payload" KB_BEAT_PATHS=0)"
if ! printf '%s' "$o" | jq -e '.detail' >/dev/null 2>&1; then ok "codex apply_patch: KB_BEAT_PATHS=0 sends no detail at all"; else bad "KB_BEAT_PATHS=0 on codex (got: $o)"; fi
o="$(beat_dryrun codex tool "$(jq -nc --arg cwd "$CWD4" '{session_id:"p4-codex",cwd:$cwd,tool_name:"Bash",tool_input:{command:"*** Update File: nope.rs"}}')")"
if ! printf '%s' "$o" | jq -e '.detail' >/dev/null 2>&1; then ok "codex Bash with patch-looking text is not a write tool: no paths"; else bad "codex Bash must not carry paths (got: $o)"; fi
o="$(beat_dryrun claude tool "$cp_payload")"
if ! printf '%s' "$o" | jq -e '.detail' >/dev/null 2>&1; then ok "claude does not treat apply_patch as a write tool"; else bad "claude apply_patch (got: $o)"; fi

# --- 42. omp / opencode: lower-case edit|write; a URI target is no file ------
o="$(beat_dryrun omp tool "$(jq -nc --arg cwd "$CWD4" '{session_id:"p4-omp",cwd:$cwd,tool_name:"edit",tool_input:{path:"src/m.ts"}}')")"
if [ "$(jget "$o" '.detail.paths | join(",")')" = "$CWD4/src/m.ts" ] && [ "$(jget "$o" '.detail.tool')" = "edit" ]; then
  ok "omp edit: tool_input.path becomes detail.paths"
else
  bad "omp edit (got: $o)"
fi
o="$(beat_dryrun omp tool "$(jq -nc --arg cwd "$CWD4" '{session_id:"p4-omp",cwd:$cwd,tool_name:"write",tool_input:{path:"memory://notes/x"}}')")"
if ! printf '%s' "$o" | jq -e '.detail.paths' >/dev/null 2>&1; then ok "omp write to a scheme:// target carries no path"; else bad "omp URI path (got: $o)"; fi
o="$(beat_dryrun opencode tool "$(jq -nc --arg cwd "$CWD4" '{session_id:"p4-oc",cwd:$cwd,tool_name:"write",tool_input:{filePath:"/tmp/proj-p4/z.go"}}')")"
if [ "$(jget "$o" '.detail.paths | join(",")')" = "/tmp/proj-p4/z.go" ] && [ "$(jget "$o" '.harness')" = "opencode" ]; then
  ok "opencode write: tool_input.filePath becomes detail.paths"
else
  bad "opencode write (got: $o)"
fi

# --- 43. grok: camelCase payload, no path source (search_replace unverified) --
o="$(beat_dryrun grok tool "$(jq -nc --arg cwd "$CWD4" '{sessionId:"p4-grok",cwd:$cwd,toolName:"search_replace",toolInput:{path:"a.rs"}}')")"
if [ "$(jget "$o" '.session_id')" = "p4-grok" ] && ! printf '%s' "$o" | jq -e '.detail' >/dev/null 2>&1; then
  ok "grok: sessionId is read, and no path is reported for its edit tool"
else
  bad "grok tool beat (got: $o)"
fi

# --- 44. codex PermissionRequest -> blocked (+ marker); throttle unblocks ----
mp="$(marker_path p4-codex-b)"
rm -f "$mp"
o="$(beat_dryrun codex blocked "$(jq -nc --arg cwd "$CWD4" '{session_id:"p4-codex-b",cwd:$cwd,hook_event_name:"PermissionRequest",tool_name:"Bash",tool_input:{command:"rm -rf x"}}')")"
if [ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.detail.tool')" = "Bash" ] \
   && [ "$(jget "$o" '.detail.reason')" = "permission request: Bash" ] && [ -f "$mp" ] \
   && ! printf '%s' "$o" | grep -q 'rm -rf'; then
  ok "codex PermissionRequest -> blocked with the tool name, a marker, and no command text"
else
  bad "codex blocked (got: $o)"
fi
cpt() { # cpt <harness> <sid> <tool> [env...]
  local h="$1" sid="$2" tool="$3"
  shift 3
  jq -nc --arg s "$sid" --arg t "$tool" --arg cwd "$CWD4" '{session_id:$s,sessionId:$s,toolName:$t,tool_name:$t,cwd:$cwd}' \
    | env KB_BEAT_DRYRUN=1 KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS=180 "$@" "$BEAT_THROTTLE" "$h" 2>/dev/null
}
o="$(cpt codex p4-codex-b Bash)"
if [ "$(printf '%s' "$o" | jq -r '.event' | head -1)" = "unblocked" ] && [ ! -e "$mp" ]; then
  ok "codex: the first PostToolUse after a block emits unblocked and clears the marker"
else
  bad "codex inferred unblock (got: $o)"
fi
o="$(cpt codex p4-codex-b Bash)"
if ! printf '%s' "$o" | grep -q '"unblocked"'; then ok "codex: the unblock is once per block"; else bad "codex double unblock (got: $o)"; fi

# --- 44b. codex: the throttle finds the marker under the rollout's session_meta id ---
ROLL="$(mktemp -d)/rollout.jsonl"
printf '%s\n' '{"type":"session_meta","payload":{"id":"p4-codex-meta"}}' > "$ROLL"
mp="$(marker_path p4-codex-meta)"
rm -f "$mp"
o="$(beat_dryrun codex blocked "$(jq -nc --arg cwd "$CWD4" --arg t "$ROLL" '{session_id:"p4-codex-payload",transcript_path:$t,cwd:$cwd,hook_event_name:"PermissionRequest",tool_name:"Bash"}')")"
if [ -f "$mp" ] && [ "$(jget "$o" '.session_id')" = "p4-codex-meta" ]; then
  ok "codex blocked: marker is written under the rollout's session_meta id"
else
  bad "codex blocked with differing ids (got: $o)"
fi
o="$(jq -nc --arg cwd "$CWD4" --arg t "$ROLL" '{session_id:"p4-codex-payload",transcript_path:$t,tool_name:"Bash",cwd:$cwd}' \
  | env KB_BEAT_DRYRUN=1 KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS=180 "$BEAT_THROTTLE" codex 2>/dev/null)"
if [ "$(printf '%s' "$o" | jq -r '.event' | head -1)" = "unblocked" ] && [ ! -e "$mp" ]; then
  ok "codex: the throttle unblocks although payload session_id differs from the rollout id"
else
  bad "codex unblock with differing ids (got: $o)"
fi

# --- 46. grok: only a permission_prompt Notification blocks; camelCase ------
mp="$(marker_path p4-grok-b)"
rm -f "$mp"
o="$(beat_dryrun grok blocked "$(jq -nc --arg cwd "$CWD4" '{sessionId:"p4-grok-b",cwd:$cwd,hook_event_name:"Notification",notificationType:"idle_prompt",message:"waiting"}')")"
if [ -z "$o" ] && [ ! -e "$mp" ]; then ok "grok idle_prompt Notification sends nothing"; else bad "grok idle_prompt (got: $o)"; fi
o="$(beat_dryrun grok blocked "$(jq -nc --arg cwd "$CWD4" '{sessionId:"p4-grok-b",cwd:$cwd,hook_event_name:"Notification",notificationType:"permission_prompt",message:"Allow run_terminal_command?"}')")"
if [ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.session_id')" = "p4-grok-b" ] \
   && [ "$(jget "$o" '.detail.reason')" = "Allow run_terminal_command?" ] && [ -f "$mp" ]; then
  ok "grok permission_prompt Notification -> blocked (sessionId read, marker written)"
else
  bad "grok blocked (got: $o)"
fi
o="$(cpt grok p4-grok-b run_terminal_command)"
if [ "$(printf '%s' "$o" | jq -r '.event' | head -1)" = "unblocked" ] && [ ! -e "$mp" ]; then
  ok "grok: the first PostToolUse (camelCase payload) after a block emits unblocked"
else
  bad "grok inferred unblock (got: $o)"
fi

# --- 47. the throttle sends a codex / omp write tool straight through -------
cpw() { # cpw <harness> <payload-json> [env...]
  local h="$1" payload="$2"
  shift 2
  printf '%s' "$payload" | env KB_BEAT_DRYRUN=1 KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS=180 "$@" "$BEAT_THROTTLE" "$h" 2>/dev/null
}
cpt omp p4-gate Read >/dev/null   # opens the interval window
o="$(cpw omp "$(jq -nc --arg cwd "$CWD4" '{session_id:"p4-gate",cwd:$cwd,tool_name:"edit",tool_input:{path:"k.rs"}}')")"
if [ "$(jget "$o" '.detail.paths | join(",")')" = "$CWD4/k.rs" ]; then ok "omp edit bypasses the throttle gate with its path"; else bad "omp throttle write (got: $o)"; fi
o="$(cpw codex "$(printf '%s' "$cp_payload" | jq -c '.session_id="p4-gate"')")"
if [ "$(jget "$o" '.detail.paths | length')" = "4" ]; then ok "codex apply_patch bypasses the throttle gate with its paths"; else bad "codex throttle write (got: $o)"; fi
o="$(cpt omp p4-gate Read)"
if [ -z "$o" ]; then ok "omp Read inside the interval stays throttled"; else bad "omp Read must stay throttled (got: $o)"; fi

echo
echo "== AH7: Stop background_tasks -> detail.background (counts by bucket) =="

BGP='{"session_id":"s-bg-1","cwd":"/tmp/proj-bg","last_assistant_message":"x","background_tasks":[{"id":"SENT-ID","type":"shell","status":"running","description":"SENT-DESC","command":"SENT-CMD"},{"id":"SENT-ID2","type":"subagent","status":"running","description":"SENT-DESC2","agent_type":"SENT-AT"},{"type":"subagent","name":"SENT-NAME"},{"type":"monitor","server":"SENT-SRV","tool":"SENT-TOOL"},{"type":"workflow"}]}'

# --- 49. stop_with_background_tasks_adds_detail_background -------------------
o="$(beat_dryrun claude turn_end "$BGP")"
if [ "$(jget "$o" '.detail.background | tostring')" = '{"agent":3,"shell":1,"other":1}' ]; then
  ok "stop_with_background_tasks_adds_detail_background"
else
  bad "stop_with_background_tasks_adds_detail_background (got: $o)"
fi

# --- 50. background_never_leaks_free_text -------------------------------------
if printf '%s' "$o" | grep -q 'SENT-'; then
  bad "background_never_leaks_free_text (got: $o)"
else
  ok "background_never_leaks_free_text"
fi

# --- 51. stop_body_unchanged_without_usable_background ------------------------
base='{"session_id":"s-bg-2","cwd":"/tmp/proj-bg","last_assistant_message":"x"}'
ref="$(beat_dryrun claude turn_end "$base" | jq -cS 'del(.at, .at_ms, .pid)')"
allsame=1
for v in '' ',"background_tasks":"x"' ',"background_tasks":[1,2]' ',"background_tasks":[{"type":7}]'; do
  pl="${base%\}}${v}}"
  got="$(beat_dryrun claude turn_end "$pl")"
  [ "$(printf '%s' "$got" | jq -cS 'del(.at, .at_ms, .pid)')" = "$ref" ] || { allsame=0; echo "  differs for: $v -> $got"; }
  [ "$(jget "$got" 'has("detail")')" = "false" ] || { allsame=0; echo "  detail key for: $v"; }
done
if [ "$allsame" -eq 1 ]; then
  ok "stop_body_unchanged_without_usable_background"
else
  bad "stop_body_unchanged_without_usable_background"
fi

# The list decides whether the count is known: an empty one says that nothing runs.
g="$(beat_dryrun claude turn_end '{"session_id":"s-bgk-c","cwd":"/tmp/proj-bg","background_tasks":[]}')"
if [ "$(jget "$g" '.detail | tostring')" = '{"background_known":true}' ]; then
  ok "claude_empty_background_list_is_a_known_zero"
else
  bad "claude_empty_background_list_is_a_known_zero (got: $g)"
fi
g="$(beat_dryrun claude turn_end '{"session_id":"s-bgk-c","cwd":"/tmp/proj-bg","background_tasks":[{"type":"shell"}]}')"
if [ "$(jget "$g" '.detail.background_known')" = "true" ] && [ "$(jget "$g" '.detail.background.shell')" = "1" ]; then
  ok "claude_background_list_sends_the_count_and_known"
else
  bad "claude_background_list_sends_the_count_and_known (got: $g)"
fi
g="$(beat_dryrun claude turn_end '{"session_id":"s-bgk-c","cwd":"/tmp/proj-bg","background_tasks":[{"type":"shell"},{"kind":"new"}]}')"
if [ "$(jget "$g" '.detail | tostring')" = '{"background":{"agent":0,"shell":1,"other":0}}' ]; then
  ok "claude_background_entry_nobody_knows_makes_the_count_unknown"
else
  bad "claude_background_entry_nobody_knows_makes_the_count_unknown (got: $g)"
fi

# --- 52. background_only_on_claude_turn_end ------------------------------------
leak=0
for ev in tool prompt start end; do
  g="$(beat_dryrun claude "$ev" "$BGP")"
  [ "$(jget "$g" '.detail.background // "none"')" = "none" ] || { leak=1; echo "  leaked on claude $ev"; }
done
g="$(beat_dryrun codex turn_end "$BGP")"
[ "$(jget "$g" '.detail.background // "none"')" = "none" ] || { leak=1; echo "  leaked on codex turn_end"; }
if [ "$leak" -eq 0 ]; then
  ok "background_only_on_claude_turn_end"
else
  bad "background_only_on_claude_turn_end"
fi

# --- 53. background_counts_are_capped_at_99 -------------------------------------
many="$(jq -cn '{session_id:"s-bg-3",background_tasks:[range(150)|{type:"shell"}]}')"
g="$(beat_dryrun claude turn_end "$many")"
if [ "$(jget "$g" '.detail.background.shell')" = "99" ]; then
  ok "background_counts_are_capped_at_99"
else
  bad "background_counts_are_capped_at_99 (got: $g)"
fi

# --- 54. KB_BEAT_BACKGROUND_0_omits_it ------------------------------------------
g="$(beat_dryrun claude turn_end "$BGP" KB_BEAT_BACKGROUND=0)"
if [ "$(jget "$g" '.detail.background // "none"')" = "none" ] && [ "$(jget "$g" '.event')" = "turn_end" ]; then
  ok "KB_BEAT_BACKGROUND_0_omits_it"
else
  bad "KB_BEAT_BACKGROUND_0_omits_it (got: $g)"
fi

# --- BPH-S4: omp background_agents -> detail.background.agent -------------------
# The omp extension counts its own in-flight subagents and sends the number;
# the incident shapes are 0, 4 and 9 subagents.
for n in 4 9; do
  g="$(beat_dryrun omp turn_end "{\"session_id\":\"s-bgo-$n\",\"cwd\":\"/tmp/proj-bg\",\"background_agents\":$n}")"
  if [ "$(jget "$g" '.detail.background | tostring')" = "{\"agent\":$n}" ]; then
    ok "omp_background_agents_${n}_adds_detail_background"
  else
    bad "omp_background_agents_${n}_adds_detail_background (got: $g)"
  fi
done
ref="$(beat_dryrun omp turn_end '{"session_id":"s-bgo-0","cwd":"/tmp/proj-bg"}' | jq -cS 'del(.at, .at_ms, .pid)')"
allsame=1
for v in ',"background_agents":0' ',"background_agents":-3' ',"background_agents":"4"' ',"background_agents":1.5' ',"background_agents":null' ',"background_agents":[4]' ',"background_tasks":[{"type":"subagent"}]'; do
  got="$(beat_dryrun omp turn_end "{\"session_id\":\"s-bgo-0\",\"cwd\":\"/tmp/proj-bg\"$v}")"
  [ "$(printf '%s' "$got" | jq -cS 'del(.at, .at_ms, .pid)')" = "$ref" ] || { allsame=0; echo "  differs for: $v -> $got"; }
  [ "$(jget "$got" 'has("detail")')" = "false" ] || { allsame=0; echo "  detail key for: $v"; }
done
if [ "$allsame" -eq 1 ]; then
  ok "omp_background_agents_unusable_values_send_nothing (0, negative, string, float, null, array)"
else
  bad "omp_background_agents_unusable_values_send_nothing"
fi
g="$(beat_dryrun omp turn_end '{"session_id":"s-bgo-9","cwd":"/tmp/proj-bg","background_agents":500}')"
if [ "$(jget "$g" '.detail.background.agent')" = "99" ]; then ok "omp_background_agents_capped_at_99"; else bad "omp_background_agents_capped_at_99 (got: $g)"; fi
g="$(beat_dryrun omp turn_end '{"session_id":"s-bgo-9","cwd":"/tmp/proj-bg","background_agents":4}' KB_BEAT_BACKGROUND=0)"
if [ "$(jget "$g" '.detail.background // "none"')" = "none" ]; then ok "omp_KB_BEAT_BACKGROUND_0_omits_it"; else bad "omp_KB_BEAT_BACKGROUND_0_omits_it (got: $g)"; fi

# background_shells: the same strict rule, its own bucket.
bgs() { # <desc> <json members> <expected detail.background> [env...]
  local desc="$1" members="$2" want="$3" got
  shift 3
  g="$(beat_dryrun omp turn_end "{\"session_id\":\"s-bgs-1\",\"cwd\":\"/tmp/proj-bg\"$members}" "$@")"
  got="$(jget "$g" '.detail.background // "none" | tostring')"
  if [ "$(jget "$g" '.event')" = "turn_end" ] && [ "$got" = "$want" ]; then ok "$desc"; else bad "$desc (got: $g)"; fi
}
bgs "omp_background_shells_adds_shell" ',"background_shells":2' '{"shell":2}'
bgs "omp_background_agents_and_shells_give_both" ',"background_agents":3,"background_shells":2' '{"agent":3,"shell":2}'
bgs "omp_background_shells_capped_at_99" ',"background_shells":500' '{"shell":99}'
for v in 0 -2 '"2"' 1.5 null '[2]' true; do
  bgs "omp_background_shells_unusable_value_is_dropped ($v)" ",\"background_shells\":$v" none
  bgs "omp_background_shells_unusable_value_leaves_agents ($v)" ",\"background_agents\":1,\"background_shells\":$v" '{"agent":1}'
done
bgs "omp_KB_BEAT_BACKGROUND_0_omits_shells" ',"background_agents":3,"background_shells":2' none KB_BEAT_BACKGROUND=0
leak=0
for ev in tool prompt start end; do
  g="$(beat_dryrun omp "$ev" '{"session_id":"s-bgo-9","cwd":"/tmp/proj-bg","background_agents":4}')"
  [ "$(jget "$g" '.detail.background // "none"')" = "none" ] || { leak=1; echo "  leaked on omp $ev"; }
done
g="$(beat_dryrun codex turn_end '{"session_id":"s-bgo-9","cwd":"/tmp/proj-bg","background_agents":4}')"
[ "$(jget "$g" '.detail.background // "none"')" = "none" ] || { leak=1; echo "  leaked on codex turn_end"; }
if [ "$leak" -eq 0 ]; then ok "omp_background_only_on_omp_turn_end"; else bad "omp_background_only_on_omp_turn_end"; fi

# BPH-S4: background_known marks a trustworthy count (0 included), strict boolean.
g="$(beat_dryrun omp turn_end '{"session_id":"s-bgk-0","cwd":"/tmp/proj-bg","background_known":true}')"
if [ "$(jget "$g" '.detail.background_known')" = "true" ] && [ "$(jget "$g" '.detail | has("background")')" = "false" ]; then
  ok "omp_known_zero_sends_background_known_and_no_background"
else
  bad "omp_known_zero_sends_background_known_and_no_background (got: $g)"
fi
g="$(beat_dryrun omp turn_end '{"session_id":"s-bgk-4","cwd":"/tmp/proj-bg","background_agents":4,"background_known":true}')"
if [ "$(jget "$g" '.detail.background_known')" = "true" ] && [ "$(jget "$g" '.detail.background.agent')" = "4" ]; then
  ok "omp_known_with_count_sends_both"
else
  bad "omp_known_with_count_sends_both (got: $g)"
fi
unk=1
for v in '' ',"background_known":"true"' ',"background_known":1' ',"background_known":false' ',"background_known":null'; do
  g="$(beat_dryrun omp turn_end "{\"session_id\":\"s-bgk-u\",\"cwd\":\"/tmp/proj-bg\"$v}")"
  [ "$(jget "$g" 'has("detail")')" = "false" ] || { unk=0; echo "  detail for: $v -> $g"; }
done
if [ "$unk" -eq 1 ]; then ok "omp_unknown_and_non_boolean_known_send_nothing"; else bad "omp_unknown_and_non_boolean_known_send_nothing"; fi
g="$(beat_dryrun omp turn_end '{"session_id":"s-bgk-0","cwd":"/tmp/proj-bg","background_known":true}' KB_BEAT_BACKGROUND=0)"
if [ "$(jget "$g" 'has("detail")')" = "false" ]; then ok "omp_KB_BEAT_BACKGROUND_0_omits_known"; else bad "omp_KB_BEAT_BACKGROUND_0_omits_known (got: $g)"; fi
g="$(beat_dryrun claude turn_end '{"session_id":"s-bgk-c","cwd":"/tmp/proj-bg","background_known":true}')"
if [ "$(jget "$g" 'has("detail")')" = "false" ]; then ok "claude_background_known_flag_in_the_input_is_not_read"; else bad "claude_background_known_flag_in_the_input_is_not_read (got: $g)"; fi
g="$(beat_dryrun claude turn_end '{"session_id":"s-bgk-c","cwd":"/tmp/proj-bg","background_tasks":[]}' KB_BEAT_BACKGROUND=0)"
if [ "$(jget "$g" 'has("detail")')" = "false" ]; then ok "claude_KB_BEAT_BACKGROUND_0_omits_known"; else bad "claude_KB_BEAT_BACKGROUND_0_omits_known (got: $g)"; fi

# --- a turn that ended in an error: detail.failed -------------------------------
# Times are relative to the clock kb-beat.sh reads, with margins of minutes.
fl_now="$(date +%s)"
fl_omp() { # <extra keys, each with a leading comma> [env...]
  local extra="$1"
  shift
  beat_dryrun omp turn_end "{\"session_id\":\"s-fl-1\",\"cwd\":\"/tmp/proj-fl\",\"last_assistant_message\":\"Half an answer.\",\"background_known\":true$extra}" "$@"
}
fl_rest() { printf '%s' "$1" | jq -c 'del(.at, .at_ms, .pid, .host, .term)'; }
fl_plain='{"v":1,"session_id":"s-fl-1","harness":"omp","event":"turn_end","cwd":"/tmp/proj-fl","lease_secs":900,"last_line":"Half an answer.","detail":{"background_known":true}}'
o="$(fl_omp '')"
[ "$(fl_rest "$o")" = "$fl_plain" ] && ok "failed: a normal end is byte for byte the beat it was" || bad "normal end changed (got: $o)"
same=1
for v in null '"limit"' '[{"why":"limit"}]' '{}' '{"why":"LIMIT"}' '{"why":["limit"]}' "{\"until\":$((fl_now + 3600))}"; do
  o="$(fl_omp ",\"kb_failed\":$v")"
  [ "$(fl_rest "$o")" = "$fl_plain" ] || { same=0; echo "  differs for: $v -> $o"; }
done
[ "$same" -eq 1 ] && ok "failed: a malformed kb_failed is dropped and the beat still goes out" || bad "malformed kb_failed"

o="$(fl_omp ",\"kb_failed\":{\"why\":\"limit\",\"until\":$((fl_now + 3600)),\"text\":\"SENT-ERROR-TEXT\"}")"
[ "$(jget "$o" '.detail.failed | tostring')" = "{\"why\":\"limit\",\"until\":$((fl_now + 3600))}" ] && ! grep -q SENT-ERROR-TEXT <<<"$o" \
  && ok "failed: the kind and the time pass, an unknown key does not" || bad "failed passthrough (got: $o)"
[ "$(jget "$o" '.last_line')" = "Half an answer." ] && ok "failed: omp's partial answer is still the last line" || bad "failed omp last_line (got: $o)"
o="$(fl_omp ',"kb_failed":{"why":"server"}' KB_BEAT_CONTENT=0)"
[ "$(jget "$o" '.detail.failed | tostring')" = '{"why":"server"}' ] && ok "failed: KB_BEAT_CONTENT=0 keeps it, it holds no text" || bad "failed content off (got: $o)"
same=1
for v in "$((fl_now - 60))" "$((fl_now + 9 * 86400))" "\"$((fl_now + 3600))\"" "$((fl_now + 3600)).5" -5 null true; do
  o="$(fl_omp ",\"kb_failed\":{\"why\":\"limit\",\"until\":$v}")"
  [ "$(jget "$o" '.detail.failed | tostring')" = '{"why":"limit"}' ] || { same=0; echo "  until=$v -> $o"; }
done
[ "$same" -eq 1 ] && ok "failed: a time in the past, too far away or not a whole number is dropped, the kind stays" || bad "failed until range"
o="$(fl_omp ",\"kb_failed\":{\"why\":\"other\",\"until\":$((fl_now + 3600))}")"
[ "$(jget "$o" '.detail.failed | tostring')" = '{"why":"other"}' ] && ok "failed: other carries no time" || bad "failed other (got: $o)"
leak=0
for pair in "omp tool" "omp prompt" "omp end" "codex turn_end"; do
  o="$(beat_dryrun ${pair% *} "${pair#* }" '{"session_id":"s-fl-1","cwd":"/tmp/proj-fl","kb_failed":{"why":"limit"}}')"
  [ -n "$o" ] && [ "$(jget "$o" '.detail.failed // "none"')" = "none" ] || { leak=1; echo "  $pair -> $o"; }
done
[ "$leak" -eq 0 ] && ok "failed: read on a claude or omp turn end only" || bad "failed on another event or harness"

# Claude: StopFailure, through the command hooks.json registers for it.
if jq -e '.hooks.StopFailure | length == 1 and (.[0] | has("matcher") | not)
          and (.[0].hooks | map([.command, .timeout]) == [
            ["\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-capture.sh\"", 30],
            ["\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-beat.sh\" claude turn_end", 5]])' "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: StopFailure captures and beats, without the distill nudge"
else
  bad "hooks.json StopFailure group shape"
fi
fl_cmd="$(jq -r '.hooks.StopFailure[0].hooks[].command | select(contains("kb-beat.sh"))' "$HOOKS_JSON")"
fl_claude() { # <error> <error_details> [agent_id]
  jq -nc --arg e "$1" --arg d "$2" --arg a "${3:-}" \
    '{session_id:"s-fl-2",cwd:"/tmp/proj-fl",hook_event_name:"StopFailure",error:$e,error_details:$d,
      last_assistant_message:"API Error: SENT-ERROR-TEXT"} + (if $a != "" then {agent_id:$a} else {} end)' \
    | env KB_BEAT_DRYRUN=1 CLAUDE_PLUGIN_ROOT="$HOOKS_DIR/.." bash -c "$fl_cmd" 2>/dev/null
}
same=1
for pair in rate_limit=limit server_error=server authentication_failed=other billing_error=other \
  invalid_request=other max_output_tokens=other unknown=other never_seen=other; do
  o="$(fl_claude "${pair%=*}" "SENT-ERROR-TEXT resets 5pm")"
  [ "$(jget "$o" '[.event, (.detail.failed | tostring)] | join(" ")')" = "turn_end {\"why\":\"${pair#*=}\"}" ] \
    && [ "$(jget "$o" 'has("last_line")')" = "false" ] && ! grep -q SENT-ERROR-TEXT <<<"$o" \
    || { same=0; echo "  $pair -> $o"; }
done
[ "$same" -eq 1 ] && ok "failed: every StopFailure is a turn_end with its kind, and the error text stays here" || bad "StopFailure kinds"
o="$(fl_claude rate_limit "Usage limit reached|$((fl_now + 7200))")"
[ "$(jget "$o" '.detail.failed.until')" = "$((fl_now + 7200))" ] && ok "failed: StopFailure reads an epoch after a |" || bad "StopFailure epoch (got: $o)"
same=1
for d in "429 retry-after-ms=3600000" '429 {"retry-after": "3600"}' "429 Retry-After: 3600"; do
  o="$(fl_claude rate_limit "$d")"
  u="$(jget "$o" '.detail.failed.until // 0')"
  [ "$u" -ge $((fl_now + 3600)) ] && [ "$u" -le $((fl_now + 3900)) ] || { same=0; echo "  $d -> $o"; }
done
[ "$same" -eq 1 ] && ok "failed: StopFailure reads a retry-after in ms and in seconds" || bad "StopFailure retry-after"
o="$(fl_claude rate_limit "429 retry-after: 2099-01-01T00:00:00Z")"
[ "$(jget "$o" '.detail.failed | tostring')" = '{"why":"limit"}' ] && ok "failed: a date is not read as seconds" || bad "StopFailure date (got: $o)"
o="$(fl_claude rate_limit "429" agent-1)"
[ -z "$o" ] && ok "failed: a subagent's StopFailure does not end the session's turn" || bad "StopFailure subagent (got: $o)"

# --- 55. KB_TERM_ID_echoes_as_term ------------------------------------------
p='{"session_id":"s-term-1","cwd":"/tmp/proj-a","source":"startup"}'
g_with="$(beat_dryrun claude start "$p" KB_TERM_ID=abc123)"
g_without="$(unset KB_TERM_ID; beat_dryrun claude start "$p")"
# Each run spawns its own process, so the echoed pid differs between the
# two runs; the pid VALUE is not part of the term contract and is deleted
# for the body compare. Its presence/shape IS pinned separately below:
# a pid regression tied to term handling must not pass silently.
pid_with="$(jget "$g_with" '.pid')"
pid_without="$(jget "$g_without" '.pid')"
pid_ok=1
for pid in "$pid_with" "$pid_without"; do
  case "$pid" in '' | *[!0-9]*) pid_ok=0 ;; esac
  [ "$pid_ok" -eq 1 ] && [ "$pid" -gt 0 ] 2>/dev/null || pid_ok=0
done
if [ "$(jget "$g_with" '.term')" = "abc123" ] \
   && [ "$(printf '%s' "$g_with" | jq -c 'del(.at, .at_ms, .term, .pid)')" = "$(printf '%s' "$g_without" | jq -c 'del(.at, .at_ms, .term, .pid)')" ] \
   && [ "$pid_ok" -eq 1 ]; then
  ok "KB_TERM_ID_echoes_as_term"
else
  bad "KB_TERM_ID_echoes_as_term (got: $g_with)"
fi

# --- 55b. every beat names the harness's pid --------------------------------
# The daemon binds a terminal only while a beat's pid is the pane's pid. A tool,
# permission or question beat goes through a wrapper script: were that script's
# pid sent, each tool call would lose the binding. `harness` stands in for the
# harness: it prints its own pid, then runs one hook the way a harness does.
harness="$TMPROOT/harness.sh"
cat >"$harness" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$$"
"$@"
exit 0
SH
chmod +x "$harness"
# beat_pid_is_harness <name> <stdin-json> <hook> [args...]
beat_pid_is_harness() {
  local name="$1" stdin="$2" got want body
  shift 2
  got="$(printf '%s' "$stdin" | env KB_BEAT_DRYRUN=1 "$harness" "$@" 2>/dev/null)"
  want="${got%%$'\n'*}"
  body="${got#*$'\n'}"
  if [ -n "$want" ] && [ "$(jget "$body" '.pid')" = "$want" ]; then
    ok "$name: the beat names the harness's pid"
  else
    bad "$name: pid must be $want (got: $body)"
  fi
}
pid_tool='"cwd":"/tmp/proj-a","tool_name":"Bash","tool_input":{"command":"true"}}'
beat_pid_is_harness "kb-beat.sh prompt" '{"session_id":"s-pid-1","cwd":"/tmp/proj-a","prompt":"hi"}' "$BEAT" claude prompt
beat_pid_is_harness "kb-beat-throttle.sh claude" "{\"session_id\":\"s-pid-2\",$pid_tool" "$BEAT_THROTTLE" claude
beat_pid_is_harness "kb-beat-throttle.sh omp" "{\"session_id\":\"s-pid-3\",$pid_tool" "$BEAT_THROTTLE" omp
beat_pid_is_harness "kb-beat-pretool.sh omp" "{\"session_id\":\"s-pid-4\",$pid_tool" "$HOOKS_DIR/kb-beat-pretool.sh" omp
beat_pid_is_harness "kb-beat-pretool.sh question" \
  '{"session_id":"s-pid-5","cwd":"/tmp/proj-a","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"q?"}]}}' \
  "$HOOKS_DIR/kb-beat-pretool.sh" claude

# --- 55c. a copied session tells that it starts, once -------------------------
# What hooks.json runs for `/branch`, `/fork` and `--fork-session`. Without it
# the terminal stays with the conversation that was copied.
fork_cmds="$(jq -r '.hooks.SessionStart[] | select(.matcher as $m | "fork" | test("^(" + $m + ")$")) | .hooks[].command' "$HOOKS_DIR/hooks.json")"
fork_beat="$(printf '%s\n' "$fork_cmds" | grep -F '/kb-beat.sh"')"
if [ "$(printf '%s\n' "$fork_cmds" | grep -cF '/kb-wake.sh"')" = 1 ] && [ "$(printf '%s\n' "$fork_beat" | grep -c .)" = 1 ]; then
  ok "SessionStart fork: the wake and one beat are registered"
else
  bad "SessionStart fork: registered: $fork_cmds"
fi
g="$(printf '%s' '{"session_id":"s-fork-2","cwd":"/tmp/proj-a","hook_event_name":"SessionStart","source":"fork"}' \
  | env CLAUDE_PLUGIN_ROOT="$HOOKS_DIR/.." KB_BEAT_DRYRUN=1 KB_TERM_ID=abc123 bash -c "${fork_beat:-true}" 2>/dev/null)"
if [ "$(printf '%s\n' "$g" | jq -sc 'map([.event, .session_id, .term])' 2>/dev/null)" = '[["start","s-fork-2","abc123"]]' ]; then
  ok "SessionStart fork: one start beat of the new session, with its terminal"
else
  bad "SessionStart fork beat (got: $g)"
fi

# --- 56. KB_TERM_ID_unset_omits_term ----------------------------------------
if [ "$(printf '%s' "$g_without" | jq -r 'has("term")')" = "false" ]; then
  ok "KB_TERM_ID_unset_omits_term"
else
  bad "KB_TERM_ID_unset_omits_term (got: $g_without)"
fi

# --- 57.KB_TERM_ID_invalid_ids_omit_term -----------------------------------
ok57=1
for bad in "Bad ID" "a;b" "A1" "-x"; do
  g="$(beat_dryrun claude start "$p" KB_TERM_ID="$bad")"; rc=$?
  if [ "$rc" -ne 0 ] || [ "$(printf '%s' "$g" | jq -r 'has("term")')" = "true" ]; then
    ok57=0
  fi
done
g="$(beat_dryrun claude start "$p" KB_TERM_ID="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")"; rc=$?
if [ "$rc" -ne 0 ] || [ "$(printf '%s' "$g" | jq -r 'has("term")')" = "true" ]; then
  ok57=0
fi
if [ "$ok57" -eq 1 ]; then
  ok "KB_TERM_ID_invalid_ids_omit_term"
else
  bad "KB_TERM_ID_invalid_ids_omit_term (got: $g)"
fi

# --- 58. KB_TERM_ID_present_on_turn_end_and_tool ------------------------------
g1="$(beat_dryrun omp turn_end "$p" KB_TERM_ID=abc123)"
g1n="$(beat_dryrun omp turn_end "$p")"
g2="$(beat_dryrun claude tool "$p" KB_TERM_ID=abc123)"
g2n="$(beat_dryrun claude tool "$p")"
if [ "$(jget "$g1" '.term')" = "abc123" ] && [ "$(jget "$g2" '.term')" = "abc123" ] \
   && [ "$(printf '%s' "$g1" | jq -c '.detail')" = "$(printf '%s' "$g1n" | jq -c '.detail')" ] \
   && [ "$(printf '%s' "$g2" | jq -c '.detail')" = "$(printf '%s' "$g2n" | jq -c '.detail')" ]; then
  ok "KB_TERM_ID_present_on_turn_end_and_tool"
else
  bad "KB_TERM_ID_present_on_turn_end_and_tool (got: $g1 / $g2)"
fi

echo "== CONVLIVE: a blocked beat triggers one detached --blocked capture =="
CL_STUB="$TMPROOT/cl-stub.sh"
CL_LOG="$TMPROOT/cl-calls.log"
cat >"$CL_STUB" <<'STUB'
#!/usr/bin/env bash
printf 'CALL %s %s\n' "$*" "$(cat | tr -d '\n')" >>"$CL_LOG"
STUB
chmod +x "$CL_STUB"
export CL_LOG
cl_count() { grep -c '^CALL' "$CL_LOG" 2>/dev/null || true; }
cl_wait() { # wait up to 3 s for the count to reach $1
  local i
  for i in $(seq 1 30); do [ "$(cl_count)" -ge "$1" ] && return 0; sleep 0.1; done
  return 1
}
cl_run() { # cl_run <harness> <event> <payload> [env...]
  local h="$1" e="$2" p="$3"; shift 3
  printf '%s' "$p" | env KB_BEAT_DRYRUN=1 KB_CAPTURE_THROTTLE_SH="$CL_STUB" \
    KB_CAPTURE_BLOCKED_DELAY_SECS=0 "$@" "$BEAT" "$h" "$e" 2>/dev/null
}
PERM='{"session_id":"s-cl-1","cwd":"/tmp/p","transcript_path":"/tmp/t.jsonl","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}'

: >"$CL_LOG"
out="$(cl_run claude blocked "$PERM" KB_CAPTURE_LIVE=1)"
cl_wait 1
sleep 0.4
if [ "$(jget "$out" '.event')" = "blocked" ] && [ "$(cl_count)" = 1 ] \
   && grep -q -- '--blocked' "$CL_LOG" && grep -q '"session_id":"s-cl-1"' "$CL_LOG"; then
  ok "claude permission_prompt + KB_CAPTURE_LIVE=1 -> beat and exactly one --blocked capture with the payload"
else
  bad "claude permission_prompt capture (count=$(cl_count), log: $(cat "$CL_LOG"))"
fi

: >"$CL_LOG"
IDLE='{"session_id":"s-cl-2","cwd":"/tmp/p","notification_type":"idle_prompt","message":"Claude is waiting for your input"}'
out="$(cl_run claude blocked "$IDLE" KB_CAPTURE_LIVE=1)"
sleep 0.6
if [ -z "$out" ] && [ "$(cl_count)" = 0 ]; then
  ok "claude idle_prompt -> no beat and no capture"
else
  bad "claude idle_prompt (out=$out count=$(cl_count))"
fi

: >"$CL_LOG"
out="$(cl_run claude blocked "$PERM" KB_CAPTURE_LIVE=)"
sleep 0.6
if [ "$(jget "$out" '.event')" = "blocked" ] && [ "$(cl_count)" = 0 ]; then
  ok "KB_CAPTURE_LIVE unset -> the beat is sent and no capture is spawned"
else
  bad "flag unset (count=$(cl_count))"
fi

: >"$CL_LOG"
out="$(cl_run claude blocked "$PERM" KB_CAPTURE_LIVE=1 KB_BEAT=0)"
sleep 0.6
if [ -z "$out" ] && [ "$(cl_count)" = 0 ]; then
  ok "KB_BEAT=0 -> neither beat nor capture"
else
  bad "KB_BEAT=0 (out=$out count=$(cl_count))"
fi

: >"$CL_LOG"
cl_run codex blocked '{"session_id":"s-cl-3","cwd":"/tmp/p","tool_name":"Bash"}' KB_CAPTURE_LIVE=1 >/dev/null
cl_run grok blocked '{"sessionId":"s-cl-4","cwd":"/tmp/p","notificationType":"permission_prompt"}' KB_CAPTURE_LIVE=1 >/dev/null
sleep 0.6
if [ "$(cl_count)" = 0 ]; then
  ok "codex and grok blocked beats never capture"
else
  bad "codex/grok blocked captured (count=$(cl_count))"
fi

: >"$CL_LOG"
cl_run claude turn_end '{"session_id":"s-cl-5","cwd":"/tmp/p"}' KB_CAPTURE_LIVE=1 >/dev/null
cl_run claude tool '{"session_id":"s-cl-5","cwd":"/tmp/p","tool_name":"Bash"}' KB_CAPTURE_LIVE=1 >/dev/null
sleep 0.6
if [ "$(cl_count)" = 0 ]; then
  ok "turn_end and tool beats never spawn a capture"
else
  bad "turn_end/tool spawned a capture (count=$(cl_count))"
fi

# ===========================================================================
# STATHOOK: the typed `status` event and the claude companion status.
# ===========================================================================
echo
echo "== status beat (STATHOOK) =="
st_dry() { # st_dry <stdin> [env...] -> body on stdout
  local stdin="$1"
  shift
  printf '%s' "$stdin" | env KB_BEAT_DRYRUN=1 "$@" "$BEAT" claude status 2>/dev/null
}
S1='{"session_id":"s-st-1","cwd":"/work/demo","status":{"model":"Sonnet 5.5","context_pct":42,"cost_usd":1.234,"permission_mode":"acceptEdits","branch":"feat/x"}}'
o="$(st_dry "$S1" KB_STATUS_NOW=1000)"
if [ "$(jget "$o" '.event')" = status ] && [ "$(jget "$o" '.harness')" = claude ] \
   && [ "$(jget "$o" '.session_id')" = s-st-1 ] && [ "$(jget "$o" '.v')" = 1 ] \
   && [ "$(jget "$o" '.status | keys | join(",")')" = "branch,context_pct,cost_usd,model,permission_mode" ] \
   && [ "$(jget "$o" '.status.permission_mode')" = accept ] && [ "$(jget "$o" '.status.cost_usd')" = 1.23 ] \
   && [ "$(jget "$o" '.status.context_pct')" = 42 ] \
   && [ "$(jget "$o" 'has("last_line") or has("detail") or has("model")')" = false ]; then
  ok "claude status: body carries the typed status object only (mode mapped)"
else
  bad "claude status body: $o"
fi

o="$(st_dry "$S1" KB_STATUS_NOW=1002)"
[ -z "$o" ] && ok "the same status inside the floor sends nothing (deduped)" || bad "duplicate status not deduped: $o"

o="$(st_dry '{"session_id":"s-st-1","status":{"model":"Other"}}' KB_STATUS_NOW=1003)"
[ -z "$o" ] && ok "a change inside the 5 s floor is held" || bad "change inside the floor sent: $o"
o="$(st_dry '{"session_id":"s-st-1","status":{"model":"Other"}}' KB_STATUS_NOW=1010)"
[ "$(jget "$o" '.status | tostring')" = '{"model":"Other"}' ] && ok "the held change goes out after the floor, carrying only the changed fields" || bad "held change: $o"

o="$(st_dry "$S1" KB_BEAT_STATUS=0 KB_STATUS_NOW=9000)"
[ -z "$o" ] && ok "KB_BEAT_STATUS=0 disables status sends" || bad "KB_BEAT_STATUS=0 still sent: $o"

for mode in "default:default" "plan:plan" "bypassPermissions:bypass" "dontAsk:other" ":NONE"; do
  raw="${mode%%:*}"
  want="${mode##*:}"
  o="$(st_dry "$(jq -cn --arg m "$raw" --arg s "s-pm-${raw:-empty}" '{session_id:$s,status:({model:"M"}+(if $m=="" then {permission_mode:""} else {permission_mode:$m} end))}')" KB_STATUS_NOW=1000)"
  got="$(jget "$o" '.status.permission_mode // "NONE"')"
  [ "$got" = "$want" ] && ok "permission_mode '${raw:-<empty>}' -> $want" || bad "permission_mode '$raw' -> $got (want $want)"
done

o="$(st_dry '{"session_id":"s-st-bad","status":{"model":"","context_pct":101,"cost_usd":-1,"branch":"   "}}' KB_STATUS_NOW=1000)"
[ -z "$o" ] && ok "out-of-grammar fields are dropped; an emptied status sends nothing" || bad "invalid status sent: $o"

# CAPFIX: the closed `capture` object passes through the status grammar.
o="$(st_dry '{"session_id":"s-cap-1","status":{"capture":{"state":"refused","reason":"over_cap","bytes":60000000,"at":1800000000,"text":"LEAK","path":"/x"}}}' KB_STATUS_NOW=1000)"
[ "$(jget "$o" '.status.capture | tostring')" = '{"state":"refused","reason":"over_cap","bytes":60000000,"at":1800000000}' ] \
  && ok "capture: the closed state/reason/bytes/at pass, unknown keys never ride" || bad "capture passthrough: $o"
o="$(st_dry '{"session_id":"s-cap-2","status":{"capture":{"state":"ok","reason":"timeout"}}}' KB_STATUS_NOW=1000)"
[ "$(jget "$o" '.status.capture | tostring')" = '{"state":"ok"}' ] && ok "capture: an ok note drops a stray reason" || bad "capture ok: $o"
o="$(st_dry '{"session_id":"s-cap-3","status":{"capture":{"state":"failed","reason":"bogus","bytes":-5,"at":3}}}' KB_STATUS_NOW=1000)"
[ "$(jget "$o" '.status.capture | tostring')" = '{"state":"failed"}' ] && ok "capture: bad reason/bytes/at are dropped, the state stays" || bad "capture bad fields: $o"
o="$(st_dry '{"session_id":"s-cap-4","status":{"capture":{"state":"weird"}}}' KB_STATUS_NOW=1000)"
[ -z "$o" ] && ok "capture: an unknown state sends nothing" || bad "capture unknown state sent: $o"
o="$(st_dry '{"session_id":"s-cap-5","status":{"capture":"refused"}}' KB_STATUS_NOW=1000)"
[ -z "$o" ] && ok "capture: a non-object sends nothing" || bad "capture non-object sent: $o"

# The closed `save` object: the state, a plausible time, and a copy only when it is plainly true.
o="$(st_dry '{"session_id":"s-save-1","status":{"save":{"state":"behind","since":1800000000,"copy":true,"file":"/x"}}}' KB_STATUS_NOW=1000)"
[ "$(jget "$o" '.status.save | tostring')" = '{"state":"behind","copy":true,"since":1800000000}' ] \
  && ok "save: state, since and copy pass, unknown keys never ride" || bad "save passthrough: $o"
o="$(st_dry '{"session_id":"s-save-2","status":{"save":{"state":"behind","since":5,"copy":"yes"}}}' KB_STATUS_NOW=1000)"
[ "$(jget "$o" '.status.save | tostring')" = '{"state":"behind","copy":false}' ] && ok "save: a bad time and a bad copy are dropped" || bad "save bad fields: $o"
o="$(st_dry '{"session_id":"s-save-3","status":{"save":{"state":"lost"}}}' KB_STATUS_NOW=1000)"
[ -z "$o" ] && ok "save: an unknown state sends nothing" || bad "save unknown state sent: $o"

# A Claude transcript that stopped growing: said after a second whole turn without a byte, taken back by the next one.
SV_T="$TMPROOT/sv-transcript.jsonl"
SV_LOG="$TMPROOT/sv.log"
SV_NOTE="$XDG_CACHE_HOME/kb/unsaved-sessions/s-sv.note"
sv() { # sv <event> [extra json]: one hook run; what it says goes to SV_LOG
  jq -cn --arg t "$SV_T" --argjson x "${2:-null}" '{session_id:"s-sv",cwd:"/w",transcript_path:$t,prompt:"go on"} + ($x // {})' \
    | env KB_BEAT_DRYRUN=1 KB_BEAT_COMPANION_LOG="$SV_LOG" "$BEAT" claude "$1" >/dev/null 2>&1
}
sv_said() { jq -r 'select(.status.save) | .status.save.state' "$SV_LOG" 2>/dev/null | paste -sd' ' -; }
: >"$SV_LOG"
sv prompt
sv turn_end
sv prompt
sv turn_end
[ -z "$(sv_said)" ] && [ ! -e "$SV_NOTE" ] && ok "save: a session without a transcript file is never judged" || bad "no-file session: $(sv_said)"
echo one >"$SV_T"
for n in 1 2 3; do
  sv prompt
  echo "$n" >>"$SV_T"
  sv turn_end
done
[ -z "$(sv_said)" ] && ok "save: a transcript that grows every turn says nothing" || bad "growing transcript: $(sv_said)"
sv prompt
sv turn_end
sv turn_end
[ -z "$(sv_said)" ] && ok "save: one quiet turn proves nothing, however often its end is reported" || bad "one quiet turn: $(sv_said)"
echo late >>"$SV_T"
sv prompt
sv turn_end
[ -z "$(sv_said)" ] && ok "save: a late write between two turns starts the count again" || bad "late write: $(sv_said)"
sv prompt '{"agent_id":"sub"}'
sv turn_end '{"agent_id":"sub"}'
[ -z "$(sv_said)" ] && ok "save: a subagent's turn is not counted" || bad "subagent turn: $(sv_said)"
sv prompt
sv turn_end
[ "$(sv_said)" = behind ] && ok "save: the second whole turn without a byte is said" || bad "second quiet turn: '$(sv_said)'"
[ "$(jq -r 'select(.status.save) | .status.save | [.copy, .since] | tostring' "$SV_LOG")" = "[false,$(stat -c %Y "$SV_T")]" ] \
  && ok "save: no copy is claimed, and the time is the file's last write" || bad "save beat: $(cat "$SV_LOG")"
grep -qx "bytes=$(stat -c %s "$SV_T")" "$SV_NOTE" 2>/dev/null && grep -qx 'copy=0' "$SV_NOTE" \
  && ok "save: the note for kb doctor names the size the file stopped at" || bad "save note: $(cat "$SV_NOTE" 2>&1)"
sv prompt
echo again >>"$SV_T"
sv turn_end
[ "$(sv_said)" = "behind saved" ] && [ ! -e "$SV_NOTE" ] && ok "save: the first turn that is written takes it back" || bad "taken back: '$(sv_said)'"
: >"$SV_LOG"
for n in 1 2 3; do
  sv prompt
  KB_SAVE_CHECK=0 sv turn_end
done
[ -z "$(sv_said)" ] && ok "KB_SAVE_CHECK=0 turns it off" || bad "KB_SAVE_CHECK=0: $(sv_said)"

# the pre-existing bodies carry no status key
o="$(beat_dryrun claude start '{"session_id":"s-st-2","cwd":"/tmp/x"}')"
[ "$(jget "$o" 'has("status")')" = false ] && ok "ordinary beats never carry a status key" || bad "start body has status: $o"

# --- companion status on prompt / turn_end -----------------------------------
CREPO="$TMPROOT/crepo"
git init -q -b feat/c "$CREPO" 2>/dev/null
export KB_BEAT_COMPANION_LOG="$TMPROOT/companion.log"
: >"$KB_BEAT_COMPANION_LOG"
# the log holds concatenated (pretty-printed) bodies: count/read them with jq -s
cp_n() { jq -s 'length' "$KB_BEAT_COMPANION_LOG" 2>/dev/null || echo 0; }
cp_wait() { local i; for i in $(seq 1 40); do [ "$(cp_n)" -ge "$1" ] && return 0; sleep 0.1; done; return 1; }
cin() { jq -cn --arg s "$1" --arg c "$CREPO" --arg m "$2" '{session_id:$s,cwd:$c,permission_mode:$m,prompt:"p"}'; }

main_out="$(beat_dryrun claude prompt "$(cin s-cp-1 plan)" KB_STATUS_NOW=1000)"
cp_wait 1
if [ "$(printf '%s\n' "$main_out" | jq -s 'length')" = 1 ] && [ "$(jget "$main_out" '.event')" = prompt ] \
   && [ "$(jget "$main_out" 'has("status")')" = false ]; then
  ok "prompt with permission_mode: stdout still carries exactly the one unchanged prompt body"
else
  bad "prompt body changed by the companion: $main_out"
fi
c1="$(jq -c -s '.[0]' "$KB_BEAT_COMPANION_LOG" 2>/dev/null)"
if [ "$(jget "$c1" '.event')" = status ] && [ "$(jget "$c1" '.status.permission_mode')" = plan ] \
   && [ "$(jget "$c1" '.status.branch')" = feat/c ]; then
  ok "prompt sends one companion status {permission_mode, branch}"
else
  bad "companion status: $c1"
fi

: >"$KB_BEAT_COMPANION_LOG"
beat_dryrun claude turn_end "$(cin s-cp-1 plan)" KB_STATUS_NOW=1010 >/dev/null
sleep 0.8
[ ! -s "$KB_BEAT_COMPANION_LOG" ] && ok "an unchanged companion is deduped through the shared marker" || bad "companion not deduped: $(cat "$KB_BEAT_COMPANION_LOG")"

: >"$KB_BEAT_COMPANION_LOG"
beat_dryrun claude turn_end "$(cin s-cp-1 acceptEdits)" KB_STATUS_NOW=1600 >/dev/null
cp_wait 1
[ "$(jq -r -s '.[0].status.permission_mode' "$KB_BEAT_COMPANION_LOG" 2>/dev/null)" = accept ] \
  && ok "turn_end sends a companion when the mode changed" || bad "turn_end companion: $(cat "$KB_BEAT_COMPANION_LOG")"

# the tee's marker and the companion's are ONE marker
printf '%s' '{"session_id":"s-cp-2","status":{"model":"M","permission_mode":"plan","branch":"feat/c"}}' \
  | env KB_BEAT_DRYRUN=1 KB_STATUS_NOW=2000 "$BEAT" claude status >/dev/null 2>&1
: >"$KB_BEAT_COMPANION_LOG"
beat_dryrun claude prompt "$(cin s-cp-2 plan)" KB_STATUS_NOW=2010 >/dev/null
sleep 0.8
[ ! -s "$KB_BEAT_COMPANION_LOG" ] && ok "a companion matching the tee's last status is skipped" || bad "companion ignored the tee marker"

: >"$KB_BEAT_COMPANION_LOG"
for ev in tool blocked unblocked end start; do
  beat_dryrun claude "$ev" "$(cin s-cp-3 plan)" KB_STATUS_NOW=3000 >/dev/null
done
beat_dryrun claude prompt '{"session_id":"s-cp-4","cwd":"/tmp","prompt":"p"}' KB_STATUS_NOW=3000 >/dev/null
beat_dryrun claude prompt "$(cin s-cp-5 plan)" KB_BEAT_STATUS=0 KB_STATUS_NOW=3000 >/dev/null
sleep 0.8
[ ! -s "$KB_BEAT_COMPANION_LOG" ] \
  && ok "no companion on tool/blocked/unblocked/end/start, without a mode, or with KB_BEAT_STATUS=0" \
  || bad "unexpected companion: $(cat "$KB_BEAT_COMPANION_LOG")"
unset KB_BEAT_COMPANION_LOG

# --- SRVMIN: start/end forget the status marker -------------------------------
echo
echo "== status marker lifecycle (SRVMIN) =="
smk() { printf '%s/kb/status-%s' "$XDG_CACHE_HOME" "$(hook_sid_key "$1")"; }
seed_marker() { mkdir -p "$XDG_CACHE_HOME/kb" && printf '1000\n{"model":"Old"}\n' >"$(smk "$1")"; }
SM='{"session_id":"s-mk-1","cwd":"/tmp","status":{"model":"Old"}}'
for ev in start end; do
  seed_marker s-mk-1
  seed_marker s-mk-other
  beat_dryrun claude "$ev" '{"session_id":"s-mk-1","cwd":"/tmp"}' KB_STATUS_NOW=1001 >/dev/null
  [ ! -e "$(smk s-mk-1)" ] && ok "$ev clears the session's status marker" || bad "$ev left the marker"
  [ -e "$(smk s-mk-other)" ] && ok "$ev leaves another session's marker" || bad "$ev removed a foreign marker"
  o="$(st_dry "$SM" KB_STATUS_NOW=1002)"
  [ "$(jget "$o" '.status.model')" = Old ] && ok "a status right after $ev is sent (old floor gone)" || bad "status after $ev held: $o"
done
for ev in tool prompt turn_end; do
  seed_marker s-mk-2
  beat_dryrun claude "$ev" '{"session_id":"s-mk-2","cwd":"/tmp"}' KB_STATUS_NOW=1001 >/dev/null
  [ -e "$(smk s-mk-2)" ] && ok "$ev keeps the status marker" || bad "$ev cleared the marker"
done
# a non-writable cache dir fails open: exit 0 and the beat is still produced
seed_marker s-mk-3
chmod 500 "$XDG_CACHE_HOME/kb" 2>/dev/null
o="$(printf '%s' '{"session_id":"s-mk-3","cwd":"/tmp"}' | env KB_BEAT_DRYRUN=1 KB_STATUS_NOW=1001 "$BEAT" claude start 2>/dev/null)"; rc=$?
chmod 700 "$XDG_CACHE_HOME/kb" 2>/dev/null
if [ "$(id -u)" -eq 0 ]; then ok "unwritable cache dir (skipped: root ignores chmod)"
elif [ "$rc" -eq 0 ] && [ "$(jget "$o" '.event')" = start ]; then ok "unwritable cache dir fails open"; else bad "clear not fail-open rc=$rc: $o"; fi

# ---- OMP-HOOK-A: omp last_line, blocked tool name, tool-start beat ----------
echo
echo "== OMP-HOOK-A: omp parity beats =="

OMPD='{"session_id":"s-oa-1","cwd":"/work/demo","last_assistant_message":"Synthetic answer for the demo."}'
o="$(beat_dryrun omp turn_end "$OMPD")"
[ "$(jget "$o" '.last_line')" = "Synthetic answer for the demo." ] && ok "omp turn_end carries last_line" || bad "omp last_line (got: $o)"
for h in grok codex opencode; do
  o="$(beat_dryrun "$h" turn_end '{"session_id":"s-oa-2","cwd":"/work/demo","last_assistant_message":"Synthetic."}')"
  [ "$(jget "$o" 'has("last_line")')" = "false" ] && ok "$h turn_end sends no last_line" || bad "$h last_line (got: $o)"
done
o="$(beat_dryrun omp turn_end "$OMPD" KB_BEAT_CONTENT=0)"
[ "$(jget "$o" 'has("last_line")')" = "false" ] && ok "KB_BEAT_CONTENT=0 drops the omp last_line" || bad "omp content off (got: $o)"
longomp="$(printf 'y%.0s' $(seq 1 400))"
o="$(beat_dryrun omp turn_end "$(jq -nc --arg m "$longomp" '{session_id:"s-oa-3",cwd:"/work/demo",last_assistant_message:$m}')")"
[ "$(jget "$o" '.last_line | length')" = "240" ] && ok "omp last_line is capped at 240" || bad "omp last_line cap (got: $o)"

o="$(beat_dryrun omp blocked '{"session_id":"s-oa-4","cwd":"/work/demo","message":"bash: needs approval","tool_name":"bash"}')"
if [ "$(jget "$o" '.detail.tool')" = "bash" ] && [ "$(jget "$o" '.detail.reason')" = "bash: needs approval" ]; then
  ok "omp blocked: detail.tool from tool_name, omp's own reason kept"
else
  bad "omp blocked tool (got: $o)"
fi
o="$(beat_dryrun omp blocked '{"session_id":"s-oa-5","cwd":"/work/demo","message":"a b/c: needs approval","tool_name":"a b/c"}')"
if [ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.detail | has("tool")')" = "false" ]; then
  ok "omp blocked: an unvalidated tool_name gives no detail.tool, the beat is still produced"
else
  bad "omp blocked bad tool (got: $o)"
fi
o="$(beat_dryrun omp blocked '{"session_id":"s-oa-5b","cwd":"/work/demo","message":"bash: needs approval"}')"
[ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.detail | has("tool")')" = "false" ] && ok "omp blocked without tool_name still beats" || bad "omp blocked no tool (got: $o)"

o="$(beat_dryrun omp blocked '{"session_id":"s-oa-5c","cwd":"/work/demo","message":"ask: waiting for your answer","tool_name":"ask"}')"
if [ "$(jget "$o" '.detail.tool')" = "ask" ] && [ "$(jget "$o" '.detail.reason')" = "ask: waiting for your answer" ]; then
  ok "omp blocked: the ask form gives detail.tool ask and the fixed reason"
else
  bad "omp blocked ask (got: $o)"
fi

o="$(beat_dryrun omp blocked '{"session_id":"s-oa-5d","cwd":"/work/demo","message":"plan review: waiting for your choice","tool_name":"plan_review"}')"
if [ "$(jget "$o" '.detail.tool')" = "plan_review" ] && [ "$(jget "$o" '.detail.reason')" = "plan review: waiting for your choice" ]; then
  ok "omp blocked: plan review gives detail.tool plan_review and the fixed reason"
else
  bad "omp blocked plan review (got: $o)"
fi
o="$(beat_dryrun omp status '{"session_id":"s-oa-5e","cwd":"/work/demo","status":{"model":"M","permission_mode":"plan"}}' KB_STATUS_NOW=1000)"
if [ "$(jget "$o" '.event')" = "status" ] && [ "$(jget "$o" '.status.permission_mode')" = "plan" ]; then
  ok "omp status: permission_mode plan reaches the status body"
else
  bad "omp status plan (got: $o)"
fi

ompt() { # ompt <payload> [env...]
  local payload="$1"
  shift
  printf '%s' "$payload" | env KB_BEAT_DRYRUN=1 "$@" "$PRETOOL" omp 2>/dev/null
}
ompp() { jq -nc --arg sid "$1" --arg t "$2" '{session_id:$sid,cwd:"/work/demo",model:"m",tool_name:$t}'; }
o="$(ompt "$(ompp s-oa-6 bash)")"
if [ "$(jget "$o" '.harness')" = "omp" ] && [ "$(jget "$o" '.event')" = "tool" ] \
   && [ "$(jget "$o" '.detail.tool')" = "bash" ] && [ "$(jget "$o" '.detail.phase')" = "start" ]; then
  ok "omp pretool: first bash sends one tool-start beat"
else
  bad "omp pretool first (got: $o)"
fi
o="$(ompt "$(ompp s-oa-6 bash)")"
[ -z "$o" ] && ok "omp pretool: a repeat bash inside the interval is silent" || bad "omp pretool repeat (got: $o)"
o="$(ompt "$(ompp s-oa-6 read)")"
[ "$(jget "$o" '.detail.tool')" = "read" ] && ok "omp pretool: a different tool sends" || bad "omp pretool change (got: $o)"
o="$(ompt "$(ompp s-oa-7 bash)" KB_BEAT_TOOLS=0)"
[ -z "$o" ] && ok "omp pretool: KB_BEAT_TOOLS=0 sends nothing" || bad "omp pretool off (got: $o)"

# the lib is sourced fail-open: with it absent the claude last_line still works
NOLIB="$TMPROOT/nolib-hooks"
mkdir -p "$NOLIB"
cp "$HOOKS_DIR/kb-beat.sh" "$NOLIB/kb-beat.sh"
o="$(printf '%s' '{"session_id":"s-oa-8","cwd":"/work/demo","last_assistant_message":"Synthetic claude answer."}' | env KB_BEAT_DRYRUN=1 "$NOLIB/kb-beat.sh" claude turn_end 2>/dev/null)"
[ "$(jget "$o" '.last_line')" = "Synthetic claude answer." ] && ok "claude last_line works with kb-hook-lib.sh missing" || bad "claude last_line without lib (got: $o)"
o="$(printf '%s' "$OMPD" | env KB_BEAT_DRYRUN=1 "$NOLIB/kb-beat.sh" omp turn_end 2>/dev/null)"
[ "$(jget "$o" '.event')" = "turn_end" ] && ok "omp turn_end still beats with kb-hook-lib.sh missing" || bad "omp turn_end without lib (got: $o)"

# =====================================================================
# GLANCE2: the blocked beat carries what is pending (request), the first prompt
# and the title. PreToolUse (AskUserQuestion / ExitPlanMode), the observe-only
# PermissionRequest hook, kb-beat.sh's own validation, KB_BEAT_CONTENT=0.
# =====================================================================
PERM="$HOOKS_DIR/kb-beat-permission.sh"
g2_pre() { # <payload> [env...] -> dry-run body (or empty)
  local payload="$1"
  shift
  printf '%s' "$payload" | env KB_BEAT_DRYRUN=1 "$@" "$PRETOOL" claude 2>/dev/null
}
g2_ask() { # <sid> <question> <n-options>
  jq -nc --arg sid "$1" --arg q "$2" --argjson n "$3" \
    '{session_id:$sid,cwd:"/work/demo",hook_event_name:"PreToolUse",tool_name:"AskUserQuestion",
      tool_input:{questions:[{question:$q,header:"H",multiSelect:false,
        options:[range($n) | {label:("opt-\(.)"),description:"d"}]},{question:"SECOND-Q",options:[]}]}}'
}
LONGQ="$(printf 'Q%.0s' $(seq 1 400))"

o="$(g2_pre "$(g2_ask g2-a1 "$LONGQ" 6)")"
if [ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.detail.request.kind')" = "question" ] \
   && [ "$(jget "$o" '.detail.request.tool')" = "AskUserQuestion" ] \
   && [ "$(jget "$o" '.detail.request.question | length')" = "240" ] \
   && [ "$(jget "$o" '.detail.request.options | length')" = "4" ] \
   && [ "$(jget "$o" '.detail.request.options[0]')" = "opt-0" ] \
   && [ "$(jget "$o" '.detail.tool')" = "AskUserQuestion" ]; then
  ok "pretool AskUserQuestion: a blocked beat, kind question, first question capped at 240, 4 options"
else
  bad "pretool AskUserQuestion (got: $o)"
fi
case "$o" in *SECOND-Q*) bad "only the FIRST question is sent" ;; *) ok "pretool AskUserQuestion: only the first question is sent" ;; esac

# two asks inside the 180 s dedupe window both send, and no tool marker is written
o1="$(g2_pre "$(g2_ask g2-a2 "first?" 2)")"
o2="$(g2_pre "$(g2_ask g2-a2 "second?" 2)")"
if [ "$(jget "$o1" '.detail.request.question')" = "first?" ] && [ "$(jget "$o2" '.detail.request.question')" = "second?" ]; then
  ok "pretool: two AskUserQuestions inside the dedupe window both send"
else
  bad "pretool ask dedupe (got: $o1 | $o2)"
fi
if ls "$XDG_CACHE_HOME"/kb/beat-tool-* >/dev/null 2>&1 && grep -l AskUserQuestion "$XDG_CACHE_HOME"/kb/beat-tool-* >/dev/null 2>&1; then
  bad "pretool ask must not write the same-tool marker"
else
  ok "pretool ask writes no same-tool marker"
fi

pl="$(jq -nc '{session_id:"g2-p1",cwd:"/work/demo",tool_name:"ExitPlanMode",
  tool_input:{plan:"\n  ## Plan: ship the loader  \nPLAN-BODY-MARKER step one\nstep two",planFilePath:"/x/plan.md"}}')"
o="$(g2_pre "$pl")"
if [ "$(jget "$o" '.detail.request.kind')" = "plan" ] \
   && [ "$(jget "$o" '.detail.request.question')" = "Plan: ship the loader" ] \
   && [ "$(jget "$o" '.detail.request | has("options")')" = "false" ]; then
  ok "pretool ExitPlanMode: kind plan, the first non-empty line only (leading # stripped)"
else
  bad "pretool ExitPlanMode (got: $o)"
fi
case "$o" in *PLAN-BODY-MARKER* | */x/plan.md*) bad "the plan body or path appeared in the beat" ;; *) ok "ExitPlanMode: the plan body never appears in the beat" ;; esac

# any other tool stays a plain tool-start beat: no request, tool_input never read
o="$(g2_pre "$(jq -nc '{session_id:"g2-b1",cwd:"/work/demo",tool_name:"Bash",tool_input:{command:"echo TOOL-INPUT-MARKER"}}')")"
if [ "$(jget "$o" '.event')" = "tool" ] && [ "$(jget "$o" '.detail | has("request")')" = "false" ]; then
  ok "pretool: a Bash PreToolUse sends no request"
else
  bad "pretool Bash (got: $o)"
fi
case "$o" in *TOOL-INPUT-MARKER*) bad "Bash tool_input leaked" ;; *) ok "pretool: Bash tool_input never appears in the beat" ;; esac

# a subagent's ask sends nothing; the kill switches still hold
o="$(g2_pre "$(g2_ask g2-s1 "sub?" 2 | jq -c '.agent_id="sub-1"')")"
[ -z "$o" ] && ok "pretool: a subagent AskUserQuestion sends nothing" || bad "subagent ask (got: $o)"
o="$(g2_pre "$(g2_ask g2-k1 "q?" 2)" KB_BEAT=0)"
[ -z "$o" ] && ok "pretool: KB_BEAT=0 silences the ask branch" || bad "KB_BEAT=0 ask (got: $o)"
o="$(g2_pre "$(g2_ask g2-k2 "q?" 2)" KB_BEAT_TOOLS=0)"
[ -z "$o" ] && ok "pretool: KB_BEAT_TOOLS=0 silences the ask branch" || bad "KB_BEAT_TOOLS=0 ask (got: $o)"

# the beat built for an ask still passes the real Notification filter downstream
o="$(printf '%s' '{"session_id":"g2-n1","cwd":"/w","notification_type":"idle_prompt"}' | env KB_BEAT_DRYRUN=1 "$BEAT" claude blocked 2>/dev/null)"
[ -z "$o" ] && ok "a plain idle_prompt Notification still sends nothing" || bad "idle_prompt (got: $o)"

# --- kb-beat.sh claude blocked: PermissionRequest + kb_request -----------------
o="$(beat_dryrun claude blocked '{"session_id":"g2-r1","cwd":"/w","hook_event_name":"PermissionRequest","tool_name":"mcp__srv__do.it:x","tool_input":{"command":"MARK"}}')"
if [ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.detail.tool')" = "mcp__srv__do.it:x" ]; then
  ok "kb-beat.sh: a PermissionRequest input passes the Notification filter (MCP tool name kept)"
else
  bad "PermissionRequest filter (got: $o)"
fi
case "$o" in *MARK*) bad "tool_input leaked through kb-beat.sh" ;; *) ok "kb-beat.sh never copies tool_input" ;; esac

o="$(beat_dryrun claude blocked '{"session_id":"g2-r2","cwd":"/w","hook_event_name":"PermissionRequest","tool_name":"Bash","kb_request":"junk"}')"
if [ "$(jget "$o" '.event')" = "blocked" ] && [ "$(jget "$o" '.detail | has("request")')" = "false" ]; then
  ok "kb-beat.sh: a malformed kb_request is dropped and the beat still sends"
else
  bad "malformed kb_request (got: $o)"
fi
o="$(beat_dryrun claude blocked '{"session_id":"g2-r3","cwd":"/w","hook_event_name":"PermissionRequest","tool_name":"Bash","kb_request":{"kind":"delete-everything","summary":"x"}}')"
[ "$(jget "$o" '.detail | has("request")')" = "false" ] && ok "kb-beat.sh: an unknown request kind is dropped" || bad "unknown kind (got: $o)"

o="$(beat_dryrun claude blocked "$(jq -nc --arg big "$(printf 'S%.0s' $(seq 1 300))" \
  '{session_id:"g2-r4",cwd:"/w",hook_event_name:"PermissionRequest",tool_name:"Bash",
    kb_request:{kind:"permission",tool:"bad tool!",summary:$big,question:$big,options:["a","b","c","d","e"],extra:"x"}}')")"
if [ "$(jget "$o" '.detail.request.summary | length')" = "120" ] && [ "$(jget "$o" '.detail.request.question | length')" = "240" ] \
   && [ "$(jget "$o" '.detail.request.options | length')" = "4" ] \
   && [ "$(jget "$o" '.detail.request | has("tool")')" = "false" ] && [ "$(jget "$o" '.detail.request | has("extra")')" = "false" ]; then
  ok "kb-beat.sh re-caps a hook-built request (120/240/4), drops a bad tool token and unknown keys"
else
  bad "request re-cap (got: $o)"
fi

# kb_request is read on a blocked beat only: other events never carry it
o="$(beat_dryrun claude tool '{"session_id":"g2-r5","cwd":"/w","kb_request":{"kind":"permission","summary":"x"}}')"
[ "$(jget "$o" '.detail.request // "none"')" = "none" ] && ok "kb_request is ignored on a non-blocked event" || bad "kb_request on tool (got: $o)"

# --- the PermissionRequest hook: observe only ----------------------------------
g2_perm() { # <payload> [env...] -> "<stdout>|<rc>"; the beat body goes to $PLOG
  local payload="$1" out rc
  shift
  : >"$PLOG"
  out="$(printf '%s' "$payload" | env KB_BEAT_DRYRUN=1 KB_BEAT_PERMISSION_LOG="$PLOG" "$@" "$PERM" 2>/dev/null)"
  rc=$?
  printf '%s|%s' "$out" "$rc"
}
PLOG="$TMPROOT/perm.log"
pp() { jq -nc --arg t "$1" --argjson ti "$2" '{session_id:"g2-perm",cwd:"/work/demo",hook_event_name:"PermissionRequest",tool_name:$t,tool_input:$ti}'; }
LONGC="$(printf 'C%.0s' $(seq 1 300))"
g2_row() { # <label> <payload> <expected summary or NONE>
  local r
  r="$(g2_perm "$2")"
  if [ "$r" != "|0" ]; then bad "permission hook ($1): stdout must be empty and exit 0 (got: $r)"; return; fi
  local b want="$3" got
  b="$(cat "$PLOG")"
  got="$(jget "$b" '.detail.request.summary // "NONE"')"
  if [ "$(jget "$b" '.detail.request.kind')" = "permission" ] && [ "$got" = "$want" ] && [ "$(jget "$b" '.event')" = "blocked" ]; then
    ok "permission hook ($1): empty stdout, exit 0, request summary as expected"
  else
    bad "permission hook ($1) (want [$want] got [$got]; body: $b)"
  fi
}
g2_row "Bash multi-line" "$(pp Bash '{"command":"ls -la\necho two"}')" "ls -la"
g2_row "Edit file_path" "$(pp Edit '{"file_path":"/work/demo/src/a.rs","old_string":"SECRET"}')" "/work/demo/src/a.rs"
g2_row "Read file_path" "$(pp Read '{"file_path":"/work/demo/README.md"}')" "/work/demo/README.md"
g2_row "an address" "$(pp WebFetch '{"url":"https://example.com/docs","prompt":"SECRET"}')" "https://example.com/docs"
g2_row "a notebook" "$(pp NotebookEdit '{"notebook_path":"/work/demo/n.ipynb","new_source":"SECRET"}')" "/work/demo/n.ipynb"
g2_row "MCP tool, no summary" "$(pp mcp__srv__do.it '{"arg":"X"}')" "NONE"
g2_row "300-char command capped at 120" "$(pp Bash "$(jq -nc --arg c "$LONGC" '{command:$c}')")" "$(printf 'C%.0s' $(seq 1 120))"
g2_row "control chars stripped" "$(pp Bash "$(jq -nc --arg c "$(printf 'echo\a hi\tthere')" '{command:$c}')")" "echo hi there"
g2_perm "$(pp mcp__srv__do.it '{}')" >/dev/null
[ "$(jget "$(cat "$PLOG")" '.detail.tool')" = "mcp__srv__do.it" ] && ok "permission hook: an MCP tool name survives into detail.tool" || bad "MCP tool name (got: $(cat "$PLOG"))"
# the secret-bearing tool_input of a file tool never travels, only file_path
g2_perm "$(pp Edit '{"file_path":"/p/a","new_string":"EDIT-BODY-MARKER"}')" >/dev/null
case "$(cat "$PLOG")" in *EDIT-BODY-MARKER*) bad "edit body leaked into the beat" ;; *) ok "permission hook: tool_input bodies never travel" ;; esac

# ASKTODO: a subagent's request names it; the main thread's never does
SUB="$(pp Bash '{"command":"ls"}' | jq -c '.agent_id="a1" | .agent_type="judge-security"')"
g2_perm "$SUB" >/dev/null
[ "$(jget "$(cat "$PLOG")" '.detail.request.asked_by // "NONE"')" = "judge-security" ] \
  && ok "permission hook: a subagent's request carries asked_by" || bad "asked_by (got: $(cat "$PLOG"))"
g2_perm "$(printf '%s' "$SUB" | jq -c 'del(.agent_id)')" >/dev/null
[ "$(jget "$(cat "$PLOG")" '.detail.request | has("asked_by")')" = "false" ] \
  && ok "permission hook: a main-thread request has no asked_by" || bad "main asked_by (got: $(cat "$PLOG"))"
g2_perm "$SUB" KB_BEAT_CONTENT=0 >/dev/null
[ "$(jget "$(cat "$PLOG")" '.detail.request | has("asked_by")')" = "false" ] \
  && ok "permission hook: KB_BEAT_CONTENT=0 sends no asked_by" || bad "content=0 asked_by (got: $(cat "$PLOG"))"

# EVERY path prints nothing and exits 0
nostdout_row() { # <label> <expected "|0"> <result>
  [ "$3" = "|0" ] && ok "permission hook: $1 -> empty stdout, exit 0" || bad "permission hook $1 (got: $3)"
}
GOOD="$(pp Bash '{"command":"ls"}')"
nostdout_row "KB_BEAT=0" x "$(g2_perm "$GOOD" KB_BEAT=0)"
nostdout_row "KB_BEAT_HEARTBEAT=0" x "$(g2_perm "$GOOD" KB_BEAT_HEARTBEAT=0)"
r="$(printf '%s' "$GOOD" | env -u KB_SESSIONS_DIR KB_BEAT_DRYRUN=1 "$PERM" 2>/dev/null; echo "|$?")"
nostdout_row "no KB_SESSIONS_DIR" x "$r"
nostdout_row "empty stdin" x "$(g2_perm "")"
nostdout_row "malformed JSON" x "$(g2_perm "{not json")"
nostdout_row "non-object JSON" x "$(g2_perm '[1,2]')"
nostdout_row "string JSON" x "$(g2_perm '"Bash"')"
nostdout_row "missing tool_name" x "$(g2_perm '{"session_id":"g2-perm","tool_input":{}}')"
nostdout_row "invalid tool_name token" x "$(g2_perm '{"session_id":"g2-perm","tool_name":"a b;c"}')"
nostdout_row "missing session_id" x "$(g2_perm '{"tool_name":"Bash"}')"
# daemon unreachable / curl failing: a real (non-dry-run) send with a failing curl shim
FAILBIN="$TMPROOT/failbin"
mkdir -p "$FAILBIN"
printf '#!/usr/bin/env bash\nexit 7\n' >"$FAILBIN/curl"
chmod +x "$FAILBIN/curl"
r="$(printf '%s' "$GOOD" | env -u KB_BEAT_DRYRUN PATH="$FAILBIN:$PATH" KB_DAEMON_URL=http://127.0.0.1:9 "$PERM" 2>/dev/null; echo "|$?")"
sleep 0.3
nostdout_row "daemon unreachable (curl fails)" x "$r"
# no jq on PATH at all
NOJQBIN="$TMPROOT/nojqbin"
mkdir -p "$NOJQBIN"
for b in cat dirname bash env; do ln -sf "$(command -v "$b")" "$NOJQBIN/$b"; done
r="$(printf '%s' "$GOOD" | PATH="$NOJQBIN" "$PERM" 2>/dev/null; echo "|$?")"
nostdout_row "no jq" x "$r"
# even a dry run prints nothing on stdout (the body goes to the log)
r="$(printf '%s' "$GOOD" | env KB_BEAT_DRYRUN=1 "$PERM" 2>/dev/null; echo "|$?")"
nostdout_row "KB_BEAT_DRYRUN=1 without a log" x "$r"

# --- hooks.json wiring ---------------------------------------------------------
if jq -e '
     (.hooks.PermissionRequest | length) == 1
     and (.hooks.PermissionRequest[0] | has("matcher") | not)
     and (.hooks.PermissionRequest[0].hooks | length) == 2
     and (.hooks.PermissionRequest[0].hooks[0].command == "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-beat-permission.sh\"")
     and (.hooks.PermissionRequest[0].hooks[0].timeout == 5)
     and (.hooks.PermissionRequest[0].hooks[1].command == "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-perm.sh\"")
     and (.hooks.PermissionRequest[0].hooks[1].timeout == 130)
     and (.hooks.PreToolUse | length) >= 1 and (.hooks.PreToolUse[0].hooks | length) == 1
   ' "$HOOKS_JSON" >/dev/null 2>&1; then
  ok "hooks.json: a matcher-less PermissionRequest group, PreToolUse still one group with one command"
else
  bad "hooks.json PermissionRequest wiring"
fi

# --- first_prompt --------------------------------------------------------------
fp() { beat_dryrun claude prompt "$(jq -nc --arg sid "$1" --arg p "$2" '{session_id:$sid,cwd:"/w",prompt:$p}')" "${@:3}"; }
o="$(fp g2-f1 "$(printf 'fix the\n   loader   %s' "$(printf 'x%.0s' $(seq 1 100))")")"
fpv="$(jget "$o" '.first_prompt')"
if [ "${#fpv}" = 70 ] && [ "${fpv:0:16}" = "fix the loader x" ]; then
  ok "first_prompt: one line, whitespace collapsed, capped at 70"
else
  bad "first_prompt shape (got ${#fpv}: $fpv)"
fi
o="$(fp g2-f1 "second prompt")"
[ "$(jget "$o" 'has("first_prompt")')" = "false" ] && ok "first_prompt: not sent on the second prompt" || bad "second prompt (got: $o)"
beat_dryrun claude end '{"session_id":"g2-f1","cwd":"/w"}' >/dev/null
o="$(fp g2-f1 "after the end")"
[ "$(jget "$o" '.first_prompt')" = "after the end" ] && ok "first_prompt: resets after end" || bad "reset after end (got: $o)"
beat_dryrun claude start '{"session_id":"g2-f1","cwd":"/w"}' >/dev/null
o="$(fp g2-f1 "after a restart")"
[ "$(jget "$o" '.first_prompt')" = "after a restart" ] && ok "first_prompt: resets at start" || bad "reset at start (got: $o)"
for peer in 'Another Claude session sent a message:
<cross-session-message from="uds:/x.sock" from-name="a">hello</cross-session-message>' '<cross-session-message from="uds:/x.sock">hello</cross-session-message>'; do
  o="$(fp g2-f4 "$peer")"
  [ "$(jget "$o" 'has("first_prompt")')" = "false" ] && ok "first_prompt: not a message of another session" || bad "peer message as first_prompt (got: $o)"
done
o="$(fp g2-f4 "what is <cross-session-message>")"
[ "$(jget "$o" '.first_prompt')" = "what is <cross-session-message>" ] && ok "first_prompt: the person's own words after such a message" || bad "first_prompt after a peer message (got: $o)"
o="$(beat_dryrun claude turn_end '{"session_id":"g2-f2","cwd":"/w","prompt":"not a prompt event"}')"
[ "$(jget "$o" 'has("first_prompt")')" = "false" ] && ok "first_prompt: never on any other event" || bad "first_prompt on turn_end (got: $o)"
o="$(beat_dryrun omp prompt '{"session_id":"g2-f3","cwd":"/w","prompt":"omp prompt"}')"
[ "$(jget "$o" 'has("first_prompt")')" = "false" ] && ok "first_prompt: claude only" || bad "first_prompt on omp (got: $o)"

# --- GLANCE5: the first_prompt marker is written only after a successful send ----
G5CACHE="$(mktemp -d)"
G5BIN="$(mktemp -d)"
g5_stub() { printf '#!/bin/sh\nexit %s\n' "$1" >"$G5BIN/curl"; chmod +x "$G5BIN/curl"; }
g5_real() { # real (non-dry-run) beat; waits for the detached subshell (bounded)
  printf '%s' "$(jq -nc --arg sid "$1" --arg p "$2" '{session_id:$sid,cwd:"/w",prompt:$p}')" \
    | env XDG_CACHE_HOME="$G5CACHE" PATH="$G5BIN:$PATH" KB_DAEMON_URL=http://127.0.0.1:9 "$BEAT" claude prompt >/dev/null 2>&1
  local i
  for i in $(seq 1 50); do
    ls "$G5CACHE"/kb/first-prompt-* >/dev/null 2>&1 && return 0
    sleep 0.1
  done
  return 0
}
g5_marker_count() { ls "$G5CACHE"/kb/first-prompt-* 2>/dev/null | wc -l | tr -d ' '; }
g5_dry() { # $1 sid, $2 prompt
  printf '%s' "$(jq -nc --arg sid "$1" --arg p "$2" '{session_id:$sid,cwd:"/w",prompt:$p}')" \
    | env XDG_CACHE_HOME="$G5CACHE" KB_BEAT_DRYRUN=1 "$BEAT" claude prompt 2>/dev/null
}
g5_start() { # $1 sid, $2 source ("" = none), $3 event
  jq -nc --arg sid "$1" --arg s "$2" '{session_id:$sid,cwd:"/w"} + (if $s != "" then {source:$s} else {} end)' \
    | env XDG_CACHE_HOME="$G5CACHE" KB_BEAT_DRYRUN=1 "$BEAT" claude "${3:-start}" >/dev/null 2>&1
}
g5_stub 22
g5_real g5-f1 "first words"
sleep 0.5
if [ "$(g5_marker_count)" = 0 ] && [ "$(jget "$(g5_dry g5-f1 "again")" '.first_prompt')" = "again" ]; then
  ok "first_prompt: a failed send leaves no marker, the next prompt still carries first_prompt"
else
  bad "failed send consumed the first prompt (markers=$(g5_marker_count))"
fi
rm -rf "$G5CACHE"; G5CACHE="$(mktemp -d)"
g5_stub 0
g5_real g5-f2 "first words"
if [ "$(g5_marker_count)" = 1 ] && [ "$(jget "$(g5_dry g5-f2 "second")" 'has("first_prompt")')" = "false" ]; then
  ok "first_prompt: a successful send writes the marker, the second prompt carries none"
else
  bad "successful send marker (markers=$(g5_marker_count))"
fi
# resume / compact keep the first prompt of the SAME session id; every other start and end clear it
for src in resume compact; do
  rm -rf "$G5CACHE"; G5CACHE="$(mktemp -d)"
  g5_dry g5-r1 "first" >/dev/null
  g5_start g5-r1 "$src"
  [ "$(jget "$(g5_dry g5-r1 "later")" 'has("first_prompt")')" = "false" ] && ok "first_prompt: kept across a $src start" || bad "$src start cleared the marker"
done
for src in startup clear fork ""; do
  rm -rf "$G5CACHE"; G5CACHE="$(mktemp -d)"
  g5_dry g5-r2 "first" >/dev/null
  g5_start g5-r2 "$src"
  [ "$(jget "$(g5_dry g5-r2 "later")" '.first_prompt')" = "later" ] && ok "first_prompt: cleared by a start with source '${src:-none}'" || bad "start '$src' kept the marker"
done
rm -rf "$G5CACHE"; G5CACHE="$(mktemp -d)"
g5_dry g5-r3 "first" >/dev/null
g5_start g5-r3 resume end
[ "$(jget "$(g5_dry g5-r3 "later")" '.first_prompt')" = "later" ] && ok "first_prompt: end clears it even with a source" || bad "end kept the marker"
rm -rf "$G5CACHE" "$G5BIN"

# --- the real send: nothing private on a command line, and who gets the token -----
# Both shims record their arguments; curl also records its URL, the header lines
# it reads from `-H @file` and the body it reads from stdin. Synthetic token.
SECD="$TMPROOT/sec"
mkdir -p "$SECD/bin" "$SECD/config/kb"
REAL_JQ="$(command -v jq)"
cat >"$SECD/bin/jq" <<SHIM
#!/usr/bin/env bash
printf '%s\n' "\$@" >>"$SECD/jq.argv"
exec "$REAL_JQ" "\$@"
SHIM
cat >"$SECD/bin/curl" <<SHIM
#!/usr/bin/env bash
printf '%s\n' "\$@" >>"$SECD/curl.argv"
for a in "\$@"; do url="\$a"; done
while [ \$# -gt 0 ]; do
  case "\$1" in
    -H) case "\$2" in @*) cat "\${2#@}" ;; *) printf '%s\n' "\$2" ;; esac >>"$SECD/headers"; shift ;;
    --data-binary) [ "\$2" != "@-" ] || cat >"$SECD/body"; shift ;;
  esac
  shift
done
printf '%s\n' "\$url" >"$SECD/url.tmp"
mv "$SECD/url.tmp" "$SECD/url"
exit 0
SHIM
chmod +x "$SECD/bin/jq" "$SECD/bin/curl"
printf 'tok-synthetic-beat\n' >"$SECD/config/kb/token"
sec_beat() { # <harness> <event> <payload> <env...>: one real send, waits for it
  local h="$1" e="$2" p="$3" i
  shift 3
  rm -f "$SECD/jq.argv" "$SECD/curl.argv" "$SECD/headers" "$SECD/body" "$SECD/url"
  printf '%s' "$p" | env -u KB_BEAT_DRYRUN PATH="$SECD/bin:$PATH" XDG_CONFIG_HOME="$SECD/config" \
    KB_DAEMON_URL="http://127.0.0.1:9" "$@" "${SEC_BEAT:-$BEAT}" "$h" "$e" >/dev/null 2>"$SECD/stderr"
  for i in $(seq 1 50); do
    [ -f "$SECD/url" ] && return 0
    sleep 0.1
  done
  return 1
}
sec_auth() { grep -c '^Authorization: Bearer tok-synthetic-beat$' "$SECD/headers" 2>/dev/null; }

SEC_ANSWER="$(printf 'ANSWER-MARKER "quoted"\n\tsecond line \\ end')"
sec_beat claude turn_end "$("$REAL_JQ" -nc --arg m "$SEC_ANSWER" '{session_id:"sec-1",cwd:"/w",last_assistant_message:$m}')"
if [ "$(sec_auth)" = 1 ] && [ "$(cat "$SECD/url")" = "http://127.0.0.1:9/api/sessions/beat" ]; then
  ok "beat: a loopback daemon gets the token, once"
else bad "beat token (headers: $(tr '\n' '|' <"$SECD/headers" 2>/dev/null) url: $(cat "$SECD/url" 2>/dev/null))"; fi
if ! grep -q 'tok-synthetic-beat' "$SECD/curl.argv" "$SECD/jq.argv"; then ok "beat: the token is on no command line"; else bad "beat: token in argv"; fi
if [ "$("$REAL_JQ" -r '.last_line' "$SECD/body")" = "$SEC_ANSWER" ] && ! grep -q 'ANSWER-MARKER' "$SECD/curl.argv" "$SECD/jq.argv"; then
  ok "beat: the answer arrives byte for byte and is on no command line"
else bad "beat: answer (body: $(cat "$SECD/body" 2>/dev/null))"; fi

sec_beat claude prompt '{"session_id":"sec-2","cwd":"/w","prompt":"PROMPT-MARKER do it"}'
if [ "$(jget "$(cat "$SECD/body")" '.first_prompt')" = "PROMPT-MARKER do it" ] && ! grep -q 'PROMPT-MARKER' "$SECD/curl.argv" "$SECD/jq.argv"; then
  ok "beat: the first prompt is sent and is on no command line"
else bad "beat: first prompt (body: $(cat "$SECD/body" 2>/dev/null))"; fi
sec_beat claude blocked '{"session_id":"sec-3","cwd":"/w","hook_event_name":"PermissionRequest","tool_name":"Bash","message":"REASON-MARKER","kb_request":{"kind":"question","question":"QUESTION-MARKER?","options":["OPTION-MARKER"]}}'
if [ "$(jget "$(cat "$SECD/body")" '.detail | [.reason, .request.question, .request.options[0]] | join(" ")')" = "REASON-MARKER QUESTION-MARKER? OPTION-MARKER" ] \
   && ! grep -q 'REASON-MARKER\|QUESTION-MARKER\|OPTION-MARKER' "$SECD/curl.argv" "$SECD/jq.argv"; then
  ok "beat: reason, question and options are sent and are on no command line"
else bad "beat: request (body: $(cat "$SECD/body" 2>/dev/null))"; fi
sec_beat claude status '{"session_id":"sec-4","cwd":"/w","title":"TITLE-MARKER","status":{"model":"m1"}}'
if [ "$(jget "$(cat "$SECD/body")" '[.title, .status.model] | join(" ")')" = "TITLE-MARKER m1" ] && ! grep -q 'TITLE-MARKER' "$SECD/curl.argv" "$SECD/jq.argv"; then
  ok "beat: the title is sent and is on no command line"
else bad "beat: title (body: $(cat "$SECD/body" 2>/dev/null))"; fi

SEC_P='{"session_id":"sec-5","cwd":"/w"}'
rm -f "$XDG_CACHE_HOME/kb/token-withheld.log"
sec_beat claude tool "$SEC_P" KB_DAEMON_URL="https://other.example"
if [ "$(cat "$SECD/url")" = "https://other.example/api/sessions/beat" ] && ! grep -q '^Authorization' "$SECD/headers"; then
  ok "beat: a daemon that is neither loopback nor stored gets the beat without the token"
else bad "beat untrusted (headers: $(tr '\n' '|' <"$SECD/headers" 2>/dev/null))"; fi
if [ "$(wc -l <"$XDG_CACHE_HOME/kb/token-withheld.log" 2>/dev/null | tr -d ' ')" = 1 ] && [ ! -s "$SECD/stderr" ]; then
  ok "beat: withholding the token logs one line to a file, none to stderr"
else bad "beat: withheld log"; fi
printf 'https://other.example\n' >"$SECD/config/kb/daemon-url"
sec_beat claude tool "$SEC_P" KB_DAEMON_URL="https://other.example/"
[ "$(sec_auth)" = 1 ] && ok "beat: the URL stored beside the token gets the token" || bad "beat stored URL"
sec_beat claude tool "$SEC_P" KB_DAEMON_URL="https://other.example.evil.example"
[ "$(sec_auth)" = 0 ] && ok "beat: a longer host than the stored one gets no token" || bad "beat stored prefix"
rm -f "$SECD/config/kb/daemon-url"
sec_beat claude tool "$SEC_P" KB_BEAT_PATH="@other.example/x"
[ "$(cat "$SECD/url")" = "http://127.0.0.1:9/api/sessions/beat" ] && ok "beat: a KB_BEAT_PATH that could change the host is ignored" || bad "beat path (url: $(cat "$SECD/url"))"
SEC_BEAT="$NOLIB/kb-beat.sh" sec_beat claude tool "$SEC_P"
if [ -f "$SECD/url" ] && ! grep -q '^Authorization' "$SECD/headers"; then ok "beat: without kb-hook-lib.sh the beat goes out and the token stays"; else bad "beat without lib"; fi

# --- the terminals on a daemon of their own: one beat to each ---------------------------
# One record per call, moved into place when it is whole.
TWOD="$TMPROOT/twod"
mkdir -p "$TWOD/bin" "$TWOD/calls"
cat >"$TWOD/bin/curl" <<SHIM
#!/usr/bin/env bash
rec="$TWOD/tmp.\$\$"
for a in "\$@"; do url="\$a"; done
{
  printf 'url %s\n' "\$url"
  while [ \$# -gt 0 ]; do
    case "\$1" in
      -H) case "\$2" in @*) cat "\${2#@}" ;; *) printf '%s\n' "\$2" ;; esac; shift ;;
      --data-binary) printf 'body '; cat; echo; shift ;;
    esac
    shift
  done
} >"\$rec"
mv "\$rec" "$TWOD/calls/\$\$"
case "\$url" in *"\${TWOD_DOWN:-none}"*) exit 7 ;; esac
exit 0
SHIM
chmod +x "$TWOD/bin/curl"
printf 'tok-synthetic-term\n' >"$TWOD/token"
two_beats() { # <expected calls> <event> <payload> <env...>
  local want="$1" e="$2" p="$3" i
  shift 3
  rm -f "$TWOD/calls"/*
  printf '%s' "$p" | env -u KB_BEAT_DRYRUN PATH="$TWOD/bin:$PATH" XDG_CONFIG_HOME="$SECD/config" \
    KB_DAEMON_URL="http://127.0.0.1:9" "$@" "$BEAT" claude "$e" >/dev/null 2>&1
  for i in $(seq 1 50); do
    [ "$(ls "$TWOD/calls" | wc -l)" -ge "$want" ] && break
    sleep 0.1
  done
  sleep 0.3
  [ "$(ls "$TWOD/calls" | wc -l)" -eq "$want" ]
}
two_rec() { grep -l "^url $1/" "$TWOD/calls"/* 2>/dev/null | head -1; }
TWO_P='{"session_id":"two-1","cwd":"/w","prompt":"do it"}'
two_beats 2 prompt "$TWO_P" KB_TERM_ID=abcd1234 KB_TERM_DAEMON_URL=http://127.0.0.1:10/ KB_TERM_TOKEN_FILE="$TWOD/token"
n=$?
a="$(two_rec http://127.0.0.1:9)"
b="$(two_rec http://127.0.0.1:10)"
if [ "$n" = 0 ] && [ -n "$a" ] && [ -n "$b" ] && [ "$(grep ^body "$a")" = "$(grep ^body "$b")" ]; then
  ok "beat: with KB_TERM_DAEMON_URL both daemons get the same beat"
else bad "two beats (n=$n calls: $(cat "$TWOD/calls"/* 2>/dev/null))"; fi
if grep -qx 'Authorization: Bearer tok-synthetic-beat' "$a" && ! grep -q tok-synthetic-term "$a" \
  && grep -qx 'Authorization: Bearer tok-synthetic-term' "$b" && ! grep -q tok-synthetic-beat "$b"; then
  ok "beat: each daemon gets its own token and never the other's"
else bad "beat tokens"; fi
two_beats 2 tool "$TWO_P" KB_TERM_DAEMON_URL=http://127.0.0.1:10
if [ "$?" = 0 ] && ! grep -q '^Authorization' "$(two_rec http://127.0.0.1:10)"; then ok "beat: no token of its own, no token"; else bad "beat without own token"; fi
two_beats 2 tool "$TWO_P" KB_TERM_DAEMON_URL=http://127.0.0.1:10 TWOD_DOWN=127.0.0.1:9/ \
  && ok "beat: the first daemon being down does not hold the second beat" || bad "beat with the first daemon down"
for u in "" http://127.0.0.1:9/ https://other.example 'http://127.0.0.1:10@other.example'; do
  two_beats 1 tool "$TWO_P" KB_TERM_DAEMON_URL="$u" && [ -n "$(two_rec http://127.0.0.1:9)" ] \
    && ok "beat: KB_TERM_DAEMON_URL='$u' leaves one beat, to the first daemon" || bad "beat to '$u'"
done

# --- when it happened, and on which host ----------------------------------------------
o="$(beat_dryrun claude tool "$SEC_P" KB_BEAT_AT=2026-01-02T03:04:05Z)"
[ "$(jget "$o" '.at')" = "2026-01-02T03:04:05Z" ] && ok "a tool beat carries the time of the call (KB_BEAT_AT)" || bad "KB_BEAT_AT (got: $o)"
o="$(beat_dryrun claude prompt "$SEC_P" KB_BEAT_AT=2026-01-02T03:04:05Z)"
[ "$(jget "$o" '.at')" != "2026-01-02T03:04:05Z" ] && ok "KB_BEAT_AT is ignored on any other event" || bad "KB_BEAT_AT on prompt (got: $o)"
t_before="$(date +%s)"
o="$(beat_dryrun claude tool "$SEC_P" KB_BEAT_AT=yesterday TZ=Asia/Tokyo)"
t_after="$(date +%s)"
t_at="$(jget "$o" '.at | fromdateiso8601')"
if [ "${t_at:-0}" -ge "$t_before" ] && [ "${t_at:-0}" -le "$t_after" ]; then
  ok "without a usable KB_BEAT_AT the time is now, in UTC whatever TZ says"
else bad "at (got: $t_at, want $t_before..$t_after)"; fi
if want_host="$(hostname -s 2>/dev/null)" && [ -n "$want_host" ]; then
  [ "$(jget "$o" '.host')" = "$want_host" ] && ok "host is what hostname -s prints" || bad "host (got: $(jget "$o" '.host'), want $want_host)"
fi

# --- a socket as stdin ------------------------------------------------------------------
# A Node harness gives its hooks a socket, and /dev/stdin cannot be opened on one.
if command -v python3 >/dev/null 2>&1; then
  on_socket() { # <payload> <command...>: run the command with the payload on a socket
    KB_BEAT_DRYRUN=1 python3 -I -c '
import socket, subprocess, sys
ours, theirs = socket.socketpair()
p = subprocess.Popen(sys.argv[2:], stdin=theirs, stdout=subprocess.PIPE)
theirs.close()
ours.sendall(sys.argv[1].encode())
ours.close()
sys.stdout.write(p.communicate()[0].decode())' "$@"
  }
  o="$(on_socket '{"session_id":"s-sock","cwd":"/w"}' "$BEAT" claude start 2>/dev/null)"
  [ "$(jget "$o" '.session_id')" = "s-sock" ] && ok "kb-beat.sh reads its payload from a socket" || bad "kb-beat.sh on a socket (got: $o)"
  o="$(on_socket "$(ptp s-sock Bash)" "$PRETOOL" claude 2>/dev/null)"
  [ "$(jget "$o" '.detail.tool')" = "Bash" ] && ok "kb-beat-pretool.sh reads its payload from a socket" || bad "kb-beat-pretool.sh on a socket (got: $o)"
  o="$(on_socket "$(ptp s-sock Bash)" "$BEAT_THROTTLE" claude 2>/dev/null)"
  [ "$(jget "$o" '.event')" = "tool" ] && ok "kb-beat-throttle.sh reads its payload from a socket" || bad "kb-beat-throttle.sh on a socket (got: $o)"
fi

# --- what a tool call costs --------------------------------------------------------------
# shellcheck source=lib-exec-count.sh
. "$SCRIPT_DIR/lib-exec-count.sh"
EXB="$TMPROOT/exec-bin"
export EXEC_LOG="$TMPROOT/exec.log"
exec_shims "$EXB"
printf '#!%s\ncat >/dev/null\necho curl >>"$EXEC_LOG"\n' "$BASH" >"$EXB/curl" # the last step of a beat
: >"$EXEC_LOG"
ex_payload="$(jq -nc --arg big "$(head -c 100000 /dev/zero | tr '\0' 'x')" \
  '{session_id:"s-exec",cwd:"/w",tool_name:"Read",tool_input:{file_path:"/w/a"},tool_response:{content:$big}}')"
ex_call() { # one whole tool call: the PreToolUse gate, then the two PostToolUse ones
  local h
  for h in "kb-beat-pretool.sh claude" "kb-capture-throttle.sh" "kb-beat-throttle.sh claude"; do
    # shellcheck disable=SC2086
    printf '%s' "$ex_payload" | env -u KB_BEAT_DRYRUN -u KB_CAPTURE_LIVE KB_DAEMON_URL=http://127.0.0.1:9 \
      PATH="$EXB" "$HOOKS_DIR/"$h
  done
}
ex_call
for _ in $(seq 1 100); do
  [ "$(grep -c '^curl$' "$EXEC_LOG")" -ge 2 ] && break
  sleep 0.1
done
[ "$(grep -c '^curl$' "$EXEC_LOG")" = 2 ] && ok "the first call of a tool sends a start beat and a heartbeat" || bad "first call beats ($(exec_names))"
: >"$EXEC_LOG"
ex_call
[ "$(exec_names)" = "bash bash bash jq jq" ] && ok "a quiet tool call starts five programs over all its hooks" || bad "quiet tool call: $(exec_names)"

ex_jq() { # <payload>: how many jq one omp turn end starts
  : >"$EXEC_LOG"
  printf '%s' "$1" | env KB_BEAT_DRYRUN=1 PATH="$EXB" "$BEAT" omp turn_end >/dev/null 2>&1
  grep -c '^jq$' "$EXEC_LOG"
}
ex_plain="$(ex_jq '{"session_id":"s-exec-2","cwd":"/w","last_assistant_message":"x"}')"
ex_failed="$(ex_jq '{"session_id":"s-exec-2","cwd":"/w","last_assistant_message":"x","kb_failed":{"why":"limit"}}')"
[ "$ex_plain" = 5 ] && [ "$ex_failed" = 6 ] && ok "a failed turn end starts one jq more than a normal one, which starts as many as before" \
  || bad "turn end jq count (normal $ex_plain, failed $ex_failed)"

# --- a beat never holds the tool call ------------------------------------------------------
# The stand-in beat blocks until the test lets it go, so a hook that waited for it
# would run into the timeout. An `unblocked` beat is the exception: it is done when
# the hook returns.
DET="$TMPROOT/detach"
mkdir -p "$DET/hooks" "$DET/cache/kb"
cp "$PRETOOL" "$BEAT_THROTTLE" "$HOOKS_DIR/kb-hook-lib.sh" "$DET/hooks/"
export DET_GATE="$DET/gate" DET_LOG="$DET/log"
cat >"$DET/hooks/kb-beat.sh" <<'STUB'
#!/usr/bin/env bash
body="$(cat)"
[ "$2" = unblocked ] || read -r _ <"$DET_GATE"
printf '%s %s at=%s sid=%s\n' "$2" "${3:-}" "${KB_BEAT_AT:-}" "$(printf '%s' "$body" | jq -r '.session_id')" >>"$DET_LOG"
STUB
chmod +x "$DET/hooks/kb-beat.sh"
mkfifo "$DET_GATE"
exec 7<>"$DET_GATE" # open for both ends: neither side can hang on the open
: >"$DET_LOG"
det() { # <script> <sid> <tool>
  jq -nc --arg s "$2" --arg t "$3" '{session_id:$s,cwd:"/w",tool_name:$t,tool_input:{file_path:"/w/a"}}' \
    | env -u KB_BEAT_DRYRUN XDG_CACHE_HOME="$DET/cache" timeout 20 "$DET/hooks/$1" claude 7>&-
}
det_wait() { # <lines>
  local i
  for i in $(seq 1 100); do [ "$(wc -l <"$DET_LOG" | tr -d ' ')" -ge "$1" ] && return 0; sleep 0.1; done
  return 1
}
det kb-beat-pretool.sh s-det Bash; rc1=$?
det kb-beat-throttle.sh s-det Edit; rc2=$?
[ "$rc1$rc2" = 00 ] && [ ! -s "$DET_LOG" ] && ok "a tool-start beat and an edit beat do not hold the tool call" \
  || bad "a hook waited for its beat (rc=$rc1/$rc2 log=$(cat "$DET_LOG"))"
printf 'go\ngo\n' >&7
det_wait 2
at_re='at=[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z sid=s-det$'
if grep -qE "^tool start $at_re" "$DET_LOG" && grep -qE "^tool  $at_re" "$DET_LOG"; then
  ok "both arrive, each with the time of its call"
else bad "detached beats (log=$(cat "$DET_LOG"))"; fi
: >"$DET_LOG"
: >"$DET/cache/kb/beat-blocked-s-det"
det kb-beat-throttle.sh s-det Bash
grep -q '^unblocked ' "$DET_LOG" && ok "an unblocked beat is sent before the hook returns" || bad "unblocked was detached (log=$(cat "$DET_LOG"))"
exec 7>&-

# --- KB_BEAT_CONTENT=0: no free text at all ------------------------------------------
NC="KB_BEAT_CONTENT=0"
oq="$(g2_pre "$(g2_ask g2-c1 "a question?" 3)" $NC)"
op="$(g2_pre "$pl" $NC)"
: >"$PLOG"
g2_perm "$(pp Bash '{"command":"ls -la"}')" $NC >/dev/null
om="$(cat "$PLOG")"
o1="$(fp g2-c2 "secret prompt" $NC)"
os="$(printf '%s' '{"session_id":"g2-c3","title":"a title","status":{"model":"m1"}}' | env KB_BEAT_DRYRUN=1 $NC "$BEAT" claude status 2>/dev/null)"
allclean=1
for body in "$oq" "$op" "$om" "$o1" "$os"; do
  [ -n "$body" ] || allclean=0
  for k in summary question options first_prompt title; do
    [ "$(printf '%s' "$body" | jq "[.. | objects | has(\"$k\")] | any" 2>/dev/null)" = "false" ] || allclean=0
  done
done
if [ "$allclean" = 1 ] && [ "$(jget "$oq" '.detail.request.kind')" = "question" ] \
   && [ "$(jget "$om" '.detail.request.tool')" = "Bash" ] && [ "$(jget "$op" '.detail.request.kind')" = "plan" ]; then
  ok "KB_BEAT_CONTENT=0: question, plan, permission, prompt and status bodies carry no free text (kind and tool survive)"
else
  bad "KB_BEAT_CONTENT=0 (q=$oq p=$op m=$om pr=$o1 s=$os)"
fi
o="$(printf '%s' '{"session_id":"g2-c4","title":"a title"}' | env KB_BEAT_DRYRUN=1 "$BEAT" claude status 2>/dev/null)"
[ "$(jget "$o" '.title')" = "a title" ] && ok "a title-only status beat sends the title (content on)" || bad "title-only status (got: $o)"

# --- DISPSLASH2: local built-ins post no prompt; manual compaction returns the ball ---
ds_prompt() { # <sid> <prompt text> -> dry-run body (empty when nothing is posted)
  jq -cn --arg s "$1" --arg p "$2" '{session_id: $s, cwd: "/tmp/ds2", prompt: $p}' \
    | env KB_BEAT_DRYRUN=1 "$BEAT" claude prompt 2>/dev/null
}
ds_cache="$XDG_CACHE_HOME/kb"
ds_skip=1
for t in "/compact" "/clear" "/cost" "/compact focus on the diff" "/COMPACT" "/status
more"; do
  [ -z "$(ds_prompt ds2-skip "$t")" ] || { ds_skip=0; bad "DISPSLASH2 built-in '$t' posted a prompt"; }
done
[ "$ds_skip" = 1 ] && ok "DISPSLASH2: /compact /clear /cost (with args, any case) post no prompt beat"
ds_iso="$TMPROOT/ds2-iso"
mkdir -p "$ds_iso"
o="$(jq -cn '{session_id:"ds2-iso",prompt:"/compact now"}' | env XDG_CACHE_HOME="$ds_iso" KB_BEAT_DRYRUN=1 "$BEAT" claude prompt 2>/dev/null)"
if [ -z "$o" ] && ! ls "$ds_iso"/kb/first-prompt-* >/dev/null 2>&1; then
  ok "DISPSLASH2: a skipped built-in does not consume the first-prompt marker"
else bad "DISPSLASH2: skipped built-in marker (got: $o)"; fi
ds_post=1
for t in "/review" "/my-skill x" "hello" "/compactx" "/init"; do
  o="$(ds_prompt "ds2-post-$ds_post" "$t")"
  [ "$(jget "$o" '.event')" = "prompt" ] || bad "DISPSLASH2 '$t' did not post prompt (got: $o)"
  ds_post=$((ds_post + 1))
done
ok "DISPSLASH2: skills, custom commands, similar names and plain text still post prompt"
o="$(printf '%s' '{"session_id":"ds2-np","cwd":"/tmp/x"}' | env KB_BEAT_DRYRUN=1 "$BEAT" claude prompt 2>/dev/null)"
[ "$(jget "$o" '.event')" = "prompt" ] && ok "DISPSLASH2: a prompt without text posts as before" || bad "no-text prompt (got: $o)"
o="$(printf '%s' '{"session_id":"ds2-np2","prompt":42}' | env KB_BEAT_DRYRUN=1 "$BEAT" claude prompt 2>/dev/null)"
[ "$(jget "$o" '.event')" = "prompt" ] && ok "DISPSLASH2: a non-string prompt posts as before" || bad "non-string prompt (got: $o)"

ds_start() { # <sid> <source> -> dry-run body
  jq -cn --arg s "$1" --arg src "$2" '{session_id: $s, cwd: "/tmp/ds2", source: $src}' \
    | env KB_BEAT_DRYRUN=1 "$BEAT" claude start 2>/dev/null
}
ds_pre() { # <sid> <trigger> -> prints stdout, returns rc
  local out rc
  out="$(jq -cn --arg s "$1" --arg t "$2" '{session_id: $s, trigger: $t}' | env KB_BEAT_DRYRUN=1 "$BEAT" claude precompact 2>/dev/null)"
  rc=$?
  printf '%s' "$out"
  return "$rc"
}
out="$(ds_pre ds2-c1 manual)"; rc=$?
[ "$rc" -eq 0 ] && [ -z "$out" ] && ok "DISPSLASH2: precompact posts nothing and exits 0" || bad "precompact (rc=$rc out=$out)"
o="$(ds_start ds2-c1 compact)"
if [ "$(jget "$o" '.event')" = "turn_end" ] && [ "$(jget "$o" '.last_line // "none"')" = "none" ] \
   && [ "$(jget "$o" '.detail // "none"')" = "none" ]; then
  ok "DISPSLASH2: manual precompact then SessionStart compact posts turn_end (no last_line, no detail)"
else bad "manual compact start (got: $o)"; fi
o="$(ds_start ds2-c1 compact)"
[ "$(jget "$o" '.event')" = "start" ] && ok "DISPSLASH2: the marker is consumed, a second compact start posts start" || bad "second compact start (got: $o)"
ds_pre ds2-c2 auto >/dev/null
o="$(ds_start ds2-c2 compact)"
[ "$(jget "$o" '.event')" = "start" ] && ok "DISPSLASH2: auto precompact leaves no marker, compact start posts start" || bad "auto compact start (got: $o)"
ds_pre ds2-c3 manual >/dev/null
ds_mk="$(ls -t "$ds_cache"/compact-manual-* 2>/dev/null | head -1)"
[ -n "$ds_mk" ] && printf '%s\n' "$(( $(date +%s) - 660 ))" >"$ds_mk"
o="$(ds_start ds2-c3 compact)"
[ -n "$ds_mk" ] && [ "$(jget "$o" '.event')" = "start" ] && ok "DISPSLASH2: an 11-minute-old marker is ignored (start)" || bad "stale marker (marker=$ds_mk got: $o)"
# BGDONE: the synthetic turn_end repeats the background counts of the last Stop
ds_stop() { # <sid> <background_tasks json> -> dry-run body
  jq -cn --arg s "$1" --argjson t "$2" '{session_id: $s, cwd: "/tmp/ds2", background_tasks: $t}' \
    | env KB_BEAT_DRYRUN=1 "$BEAT" claude turn_end 2>/dev/null
}
ds_stop ds2-bg '[{"type":"subagent"}]' >/dev/null
ds_pre ds2-bg manual >/dev/null
o="$(ds_start ds2-bg compact)"
[ "$(jget "$o" '.event')" = "turn_end" ] && [ "$(jget "$o" '.detail.background.agent')" = "1" ] \
  && ok "BGDONE: a manual compaction keeps the background counts" || bad "compaction background (got: $o)"
ds_stop ds2-bg '[]' >/dev/null
ds_pre ds2-bg manual >/dev/null
o="$(ds_start ds2-bg compact)"
[ "$(jget "$o" '.detail // "none"')" = "none" ] \
  && ok "BGDONE: a Stop with no background work forgets them" || bad "stale background (got: $o)"
for src in clear resume startup; do
  ds_pre "ds2-s-$src" manual >/dev/null
  o="$(ds_start "ds2-s-$src" "$src")"
  [ "$(jget "$o" '.event')" = "start" ] || bad "DISPSLASH2: source=$src start changed (got: $o)"
done
ok "DISPSLASH2: clear/resume/startup starts are unchanged (start)"
# the synthetic turn_end carries NO companion status even with permission_mode
ds_clog="$TMPROOT/ds2-companion.log"
: >"$ds_clog"
ds_cr="$TMPROOT/ds2-crepo"
git init -q -b feat/c "$ds_cr" 2>/dev/null
ds_pre ds2-pm manual >/dev/null
o="$(jq -cn --arg c "$ds_cr" '{session_id:"ds2-pm",cwd:$c,source:"compact",permission_mode:"plan"}' | env KB_BEAT_DRYRUN=1 KB_BEAT_COMPANION_LOG="$ds_clog" "$BEAT" claude start 2>/dev/null)"
sleep 1
[ "$(jget "$o" '.event')" = "turn_end" ] && [ ! -s "$ds_clog" ] \
  && ok "DISPSLASH2: the synthetic turn_end sends no companion status" || bad "synthetic turn_end companion (o=$o log=$(cat "$ds_clog"))"
# control: a real turn_end with the same input does send one
ds_pre ds2-pm2 manual >/dev/null
jq -cn --arg c "$ds_cr" '{session_id:"ds2-pm2",cwd:$c,permission_mode:"plan"}' | env KB_BEAT_DRYRUN=1 KB_BEAT_COMPANION_LOG="$ds_clog" "$BEAT" claude turn_end >/dev/null 2>&1
for _ in $(seq 1 30); do [ -s "$ds_clog" ] && break; sleep 0.1; done
[ -s "$ds_clog" ] && ok "DISPSLASH2: a real turn_end still sends its companion status" || bad "control companion missing"
o="$(jq -cn '{session_id:"ds2-kill",prompt:"/compact"}' | env KB_BEAT=0 KB_BEAT_DRYRUN=1 "$BEAT" claude prompt 2>/dev/null)"
[ -z "$o" ] && ok "DISPSLASH2: KB_BEAT=0 stays silent" || bad "KB_BEAT=0 (got: $o)"

# --- a session says again how it stands, to a daemon that has restarted -------
rs_in() { # <event-json> <at-json> [more members]
  printf '{"session_id":"rs-1","cwd":"/tmp/rs","resent_event":%s,"resent_at":%s%s}' "$1" "$2" "${3:-}"
}
o="$(beat_dryrun omp resend "$(rs_in '"turn_end"' 1800000000 ',"last_assistant_message":"done","background_agents":3,"background_known":true')")"
if [ "$(jget "$o" '[.event,.resent_event,.at] | join(" ")')" = "resend turn_end 2027-01-15T08:00:00Z" ] \
   && [ "$(jget "$o" '.last_line')" = "done" ] && [ "$(jget "$o" '.detail.background.agent')" = "3" ] \
   && [ "$(jget "$o" '.detail.background_known')" = "true" ]; then
  ok "resend: a turn end keeps its own time and what it said, under a name of its own"
else
  bad "resend turn_end (got: $o)"
fi
o="$(beat_dryrun omp resend "$(rs_in '"blocked"' 1800000000 ',"message":"ask: waiting","tool_name":"ask","kb_request":{"kind":"question","tool":"ask","question":"Which one?"}')")"
if [ "$(jget "$o" '[.event,.resent_event,.detail.tool,.detail.request.question] | join(" ")')" = "resend blocked ask Which one?" ]; then
  ok "resend: a question carries its request"
else
  bad "resend blocked (got: $o)"
fi
o="$(beat_dryrun omp resend "$(rs_in '"blocked"' 1800000000 ',"kb_request":{"kind":"question","tool":"ask","question":"Which one?"}')" KB_BEAT_CONTENT=0)"
[ "$(jget "$o" '.event')" = "resend" ] && ! grep -q "Which one" <<<"$o" \
  && ok "resend: KB_BEAT_CONTENT=0 sends no text" || bad "resend content (got: $o)"
rs_bad=0
for rs in '"start" 1800000000' '"end" 1800000000' '"tool" 1800000000' 'null 1800000000' \
          '"turn_end" null' '"turn_end" "1800000000"' '"turn_end" 12' '"turn_end" 1800000000.5'; do
  o="$(beat_dryrun omp resend "$(rs_in "${rs% *}" "${rs#* }")")"
  [ -z "$o" ] || { rs_bad=1; echo "        [$rs] sent: $o"; }
done
o="$(beat_dryrun claude resend "$(rs_in '"turn_end"' 1800000000)")"
[ -z "$o" ] || { rs_bad=1; echo "        claude sent: $o"; }
[ "$rs_bad" -eq 0 ] && ok "resend: another event, a bad time or another harness sends nothing" || bad "resend refusals"
o="$(beat_dryrun omp turn_end "$(rs_in '"blocked"' 1800000000)")"
[ "$(jget "$o" '.event')" = "turn_end" ] && [ "$(jget "$o" 'has("resent_event")')" = "false" ] \
  && [ "$(jget "$o" '.at')" != "2027-01-15T08:00:00Z" ] \
  && ok "resend: an ordinary beat ignores its fields" || bad "resend leak (got: $o)"

echo "== HOOKEND: every answer that Claude Code can report names its question =="
# Each event runs the beat commands hooks.json registers for it, so a missing
# registration fails here too.
hk() { # hk <Event> <payload>: one line per beat that is not a heartbeat
  local cmd
  while IFS= read -r cmd; do
    printf '%s' "$2" | env KB_BEAT_DRYRUN=1 KB_BEAT_PERMISSION_LOG=/dev/stdout CLAUDE_PLUGIN_ROOT="$HOOKS_DIR/.." \
      KB_BEAT_STATUS=0 bash -c "$cmd" 2>/dev/null
  done < <(jq -r --arg e "$1" '.hooks[$e][]?.hooks[].command | select(contains("/kb-beat"))' "$HOOKS_JSON") \
    | jq -r 'select(.event != "tool") | [.event, (.detail // {} | .agent, .call, .scope, .confirm, .stopped | . // "-" | tostring)] | join(" ")'
}
hp() { # hp <sid> <Event> <tool> <command> [more members]: a payload about one Bash-like call
  jq -nc --arg s "$1" --arg e "$2" --arg t "$3" --arg c "$4" --argjson more "${5:-{\}}" \
    '{session_id:$s, transcript_path:"", cwd:"/w", hook_event_name:$e} + $more
     + (if $t != "" then {tool_name:$t, tool_input:{description:"d", command:$c}} else {} end)'
}
hk_is() { # <label> <want> <got>
  [ "$3" = "$2" ] && ok "$1" || bad "$1 (want [$2] got [$3])"
}
marks() { cat "$(marker_path "$1")" 2>/dev/null | tr '\t\n' '|;'; }
no_marks() { [ ! -e "$(marker_path "$1")" ]; }

o="$(hk PermissionRequest "$(hp he1 PermissionRequest Bash 'make SECRET-ARG')")"
callA="$(cut -d' ' -f3 <<<"$o")"
[[ "$callA" =~ ^Bash:[0-9a-f]{16}$ ]] && [ "$o" = "blocked - $callA - - -" ] \
  && ok "PermissionRequest names the call by its tool and a hash" || bad "call name (got: $o)"
# The keys arrive in another order at the end of the call, beside the tool_use_id.
o="$(hk PostToolUseFailure "$(hp he1 PostToolUseFailure Bash 'make SECRET-ARG' '{"tool_use_id":"t1","error":"exit 1","is_interrupt":false}' \
  | jq -c '.tool_input = {command: .tool_input.command, description: .tool_input.description}')")"
hk_is "approved and the command failed: the same call is over" "unblocked - $callA call - -" "$o"
no_marks he1 && ok "... and the marker is gone" || bad "marker left: $(marks he1)"
o="$(printf '%s' "$(hp he1 PermissionRequest Bash 'make SECRET-ARG')" | env KB_BEAT_DRYRUN=1 KB_BEAT_CONTENT=0 KB_BEAT_PERMISSION_LOG=/dev/stdout "$PERM")"
case "$o" in *SECRET-ARG*) bad "the input travels with the call" ;; *) ok "the hash travels without the input" ;; esac
hk Stop "$(hp he1 Stop '' '')" >/dev/null

# Parallel calls: A's end is not B's answer.
hk PermissionRequest "$(hp he2 PermissionRequest Bash 'b')" >/dev/null
callB="$(marks he2)"; callB="${callB#|}"; callB="${callB%;}"
hk_is "call A ends while B asks: nothing is over" "" "$(hk PostToolUse "$(hp he2 PostToolUse Bash 'a')")"
hk_is "a failed call A neither" "" "$(hk PostToolUseFailure "$(hp he2 PostToolUseFailure Bash 'a')")"
hk PermissionRequest "$(hp he2 PermissionRequest Bash 'c')" >/dev/null
[ "$(marks he2 | tr -cd ';' | wc -c | tr -d ' ')" = 2 ] && ok "a second question does not overwrite the first" || bad "marker: $(marks he2)"
hk_is "B ends: only B is over" "unblocked - $callB call - -" "$(hk PostToolUse "$(hp he2 PostToolUse Bash 'b')")"
hk_is "the end of the batch ends what is left (a refused call has no end)" "unblocked - - agent - -" \
  "$(hk PostToolBatch "$(hp he2 PostToolBatch '' '' '{"tool_calls":[{"tool_name":"Bash","tool_input":{"command":"c"},"tool_use_id":"t"}]}')")"
no_marks he2 && ok "... and the marker is gone" || bad "marker left: $(marks he2)"
hk_is "a batch without a question says nothing" "" "$(hk PostToolBatch "$(hp he2 PostToolBatch '' '')")"

# The Notification, about 6 s later.
hk PermissionRequest "$(hp he3 PermissionRequest Bash 'n')" >/dev/null
before="$(marks he3)"
NOTE='{"notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}'
hk_is "the late Notification only confirms" "blocked - - - true -" "$(hk Notification "$(hp he3 Notification '' '' "$NOTE")")"
[ "$(marks he3)" = "$before" ] && [ -n "$before" ] && ok "... and the marker still names the call" || bad "marker: $before -> $(marks he3)"
hk Stop "$(hp he3 Stop '' '')" >/dev/null
hk Notification "$(hp he3 Notification '' '' "$NOTE")" >/dev/null
hk_is "a question that only the Notification told is not ended by a call that ran beside it" "" \
  "$(hk PostToolUse "$(hp he3 PostToolUse Bash 'x')")"
hk_is "... but by the end of the batch" "unblocked - - agent - -" "$(hk PostToolBatch "$(hp he3 PostToolBatch '' '')")"

# Two calls with one input ask under one name: the first end leaves the second.
hk PermissionRequest "$(hp he3 PermissionRequest Bash 'twin')" >/dev/null
callT="$(cut -d' ' -f3 <<<"$(hk PermissionRequest "$(hp he3 PermissionRequest Bash 'twin')")")"
hk_is "one of two calls with one input ends: the other still asks" "" "$(hk PostToolUse "$(hp he3 PostToolUse Bash 'twin')")"
[ "$(marks he3)" = "|$callT;" ] && ok "... and stays in the marker" || bad "marker of the twin: $(marks he3)"
hk_is "... until it ends too" "unblocked - $callT call - -" "$(hk PostToolUse "$(hp he3 PostToolUse Bash 'twin')")"

# Interrupt.
hk PermissionRequest "$(hp he4 PermissionRequest Bash 'i')" >/dev/null
hk PermissionRequest "$(hp he4 PermissionRequest Bash 'i' '{"agent_id":"sub-1","agent_type":"x"}')" >/dev/null
hk_is "refused or stopped by a person: the turn ended, stopped" "turn_end - - - - true" \
  "$(hk Interrupt "$(hp he4 Interrupt '' '' '{"source":"user","reason":"permission_denied","last_assistant_message":"NOT-THIS"}')")"
case "$(marks he4)" in "sub-1|Bash:"*";") ok "the main thread's question went, the subagent's stays" ;; *) bad "marker: $(marks he4)" ;; esac
hk_is "an Interrupt without a source counts as a person" "turn_end - - - - true" "$(hk Interrupt "$(hp he4 Interrupt '' '')")"
for src in session system; do
  hk_is "an Interrupt by the $src is an ordinary end" "turn_end - - - - -" \
    "$(hk Interrupt "$(hp he4 Interrupt '' '' "{\"source\":\"$src\",\"reason\":\"other\"}")")"
done
o="$(printf '%s' "$(hp he4 Interrupt '' '' '{"source":"user","last_assistant_message":"NOT-THIS"}')" | env KB_BEAT_DRYRUN=1 "$BEAT" claude turn_end)"
[ "$(jget "$o" 'has("last_line")')" = false ] && ok "an Interrupt sends no last line" || bad "Interrupt last_line (got: $o)"
printf '{"agent":2,"shell":0,"other":0}\n' >"$XDG_CACHE_HOME/kb/background-he4"
hk Interrupt "$(hp he4 Interrupt '' '')" >/dev/null
[ -s "$XDG_CACHE_HOME/kb/background-he4" ] && ok "an Interrupt says nothing about background work, so the kept counts stay" || bad "Interrupt dropped the background counts"

# A call cut off by a person is no sign of work.
o="$(printf '%s' "$(hp he5 PostToolUseFailure Bash 'z' '{"is_interrupt":true,"error":"x"}')" | env KB_BEAT_DRYRUN=1 "$BEAT_THROTTLE" claude)"
[ -z "$o" ] && ok "a call that was cut off sends no heartbeat after the end of the turn" || bad "heartbeat after interrupt (got: $o)"
o="$(printf '%s' "$(hp he5 PostToolUseFailure Bash 'z' '{"error":"x"}')" | env KB_BEAT_DRYRUN=1 "$BEAT_THROTTLE" claude)"
[ "$(jget "$o" .event)" = tool ] && ok "a call that failed by itself does" || bad "failure heartbeat (got: $o)"

# Its question ends with the turn: an `unblocked` that lands after the Interrupt
# would give the turn back to the agent.
hk PermissionRequest "$(hp he5 PermissionRequest Bash 'cut')" >/dev/null
hk_is "approved and then stopped: the cut-off call says nothing itself" "" \
  "$(hk PostToolUseFailure "$(hp he5 PostToolUseFailure Bash 'cut' '{"is_interrupt":true,"error":"x"}')")"
hk_is "... the Interrupt does" "turn_end - - - - true" "$(hk Interrupt "$(hp he5 Interrupt '' '' '{"source":"user"}')")"
no_marks he5 && ok "... and the marker is gone" || bad "marker left: $(marks he5)"
hk PermissionRequest "$(hp he5 PermissionRequest Bash 'cut' '{"agent_id":"sub-1"}')" >/dev/null
case "$(hk PostToolUseFailure "$(hp he5 PostToolUseFailure Bash 'cut' '{"agent_id":"sub-1","is_interrupt":true,"error":"x"}')")" in
  "unblocked sub-1 Bash:"*" call - -") ok "a cut-off call of a subagent still names its question" ;; *) bad "cut-off subagent call" ;;
esac

# Subagents.
SUBM='{"agent_id":"sub-1","agent_type":"x"}'
hk PermissionRequest "$(hp he6 PermissionRequest Bash 's')" >/dev/null
o="$(hk PermissionRequest "$(hp he6 PermissionRequest Bash 's' "$SUBM")")"
callS="$(cut -d' ' -f3 <<<"$o")"
hk_is "a subagent's question names the subagent" "blocked sub-1 $callS - - -" "$o"
hk_is "the same call of the main thread ends only its own" "unblocked - $callS call - -" "$(hk PostToolUse "$(hp he6 PostToolUse Bash 's')")"
hk_is "another subagent's end says nothing" "" "$(hk SubagentStop "$(hp he6 SubagentStop '' '' '{"agent_id":"sub-2"}')")"
hk_is "a refused subagent stops: its question is over" "unblocked sub-1 - agent - -" "$(hk SubagentStop "$(hp he6 SubagentStop '' '' "$SUBM")")"
hk PermissionRequest "$(hp he6 PermissionRequest Bash 's')" >/dev/null
hk_is "a SubagentStop without a name ends nothing of the main thread" "" "$(hk SubagentStop "$(hp he6 SubagentStop '' '')")"
hk PermissionRequest "$(hp he6 PermissionRequest Bash 's' "$SUBM")" >/dev/null
hk UserPromptSubmit "$(hp he6 UserPromptSubmit '' '' '{"prompt":"go"}')" >/dev/null
case "$(marks he6)" in "sub-1|Bash:"*";") ok "a new prompt ends the main thread's question alone" ;; *) bad "marker after prompt: $(marks he6)" ;; esac
hk SessionEnd "$(hp he6 SessionEnd '' '')" >/dev/null
no_marks he6 && ok "the end of the session ends all" || bad "marker after end: $(marks he6)"

# An MCP form.
form() { hk Notification "$(hp he7 Notification '' '' '{"notification_type":"elicitation_dialog","message":"Claude Code needs your input"}')"; }
hk_is "an MCP form is a question with a name of its own" "blocked - elicitation:- - - -" "$(form)"
hk_is "a form that was filled in is over" "unblocked - elicitation:- call - -" \
  "$(hk ElicitationResult "$(hp he7 ElicitationResult '' '' '{"mcp_server_name":"m","action":"accept","content":{"k":"FORM-ANSWER"}}')")"
for t in elicitation_complete elicitation_response; do
  hk_is "$t without an open form says nothing" "" "$(hk Notification "$(hp he7 Notification '' '' "{\"notification_type\":\"$t\",\"message\":\"m\"}")")"
  form >/dev/null
  hk_is "$t ends the open form" "unblocked - elicitation:- call - -" \
    "$(hk Notification "$(hp he7 Notification '' '' "{\"notification_type\":\"$t\",\"message\":\"m\"}")")"
done
hk PermissionRequest "$(hp he7 PermissionRequest Bash 'p')" >/dev/null
hk_is "the end of a form does not end a permission" "" "$(hk ElicitationResult "$(hp he7 ElicitationResult '' '' '{"action":"accept"}')")"
o="$(printf '%s' "$(hp he7 ElicitationResult '' '' '{"action":"accept"}')" | env -u KB_BEAT_DRYRUN KB_DAEMON_URL=http://127.0.0.1:39217 "$BEAT_THROTTLE" claude close; echo "|$?")"
[ "$o" = "|0" ] && ok "the ElicitationResult hook prints nothing, so the answer stays as it is" || bad "ElicitationResult output (got: $o)"
hk Stop "$(hp he7 Stop '' '')" >/dev/null

# The two tools that ask: the answers are in the input when the call ends.
ASKQ='{"tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which?"}]}}'
hk_is "a question of Claude's own has no hash" "blocked - AskUserQuestion:- - - -" "$(hk PreToolUse "$(hp he8 PreToolUse '' '' "$ASKQ")")"
hk PermissionRequest "$(hp he8 PermissionRequest '' '' "$ASKQ")" >/dev/null
[ "$(marks he8)" = "|AskUserQuestion:-;" ] && ok "PreToolUse and PermissionRequest tell one question" || bad "marker: $(marks he8)"
hk_is "... and its answered input still ends it" "unblocked - AskUserQuestion:- call - -" \
  "$(hk PostToolUse "$(hp he8 PostToolUse '' '' '{"tool_name":"AskUserQuestion","tool_input":{"questions":[],"answers":{"Which?":"this"}}}')")"

# The marker file: old form, limit, a lock whose holder died, many at once.
printf 'a1' >"$(marker_path he9)"
hk_is "a marker of an older plugin still ends with its agent's next call" "unblocked a1 - agent - -" \
  "$(hk PostToolUse "$(hp he9 PostToolUse Bash 'x' '{"agent_id":"a1"}')")"
: >"$(marker_path he9)"
hk_is "... also the empty one of the main thread" "unblocked - - agent - -" "$(hk PostToolUse "$(hp he9 PostToolUse Bash 'x')")"
for n in 1 2 3 4 5 6 7 8 9 10; do hook_asks "$(marker_path he9)" add "" "Bash:$n"; done
[ "$(head -1 "$(marker_path he9)")" = $'\tBash:3' ] && [ "$(wc -l <"$(marker_path he9)" | tr -d ' ')" = 8 ] \
  && ok "the marker keeps the last 8 questions" || bad "marker limit: $(marks he9)"
: >"$(marker_path he9).lock"
hook_asks "$(marker_path he9)" call "" "Bash:5" && [ "$ASK_CALL" = Bash:5 ] && [ ! -e "$(marker_path he9).lock" ] \
  && ok "a lock nobody holds any more is taken over" || bad "stale lock"
rm -f "$(marker_path he9)"
for n in 1 2 3 4 5 6; do hook_asks "$(marker_path he9)" add "" "Bash:$n" & done
wait
[ "$(wc -l <"$(marker_path he9)" | tr -d ' ')" = 6 ] && ok "six questions at once are all kept" || bad "lost a question: $(marks he9)"

# When it happened.
o="$(beat_dryrun claude blocked "$(hp he10 PermissionRequest Bash x)" KB_BEAT_AT_MS=1800000000123)"
[ "$(jget "$o" .at_ms)" = 1800000000123 ] && ok "at_ms: the time of the script that saw it first" || bad "at_ms (got: $o)"
o="$(beat_dryrun claude prompt "$(hp he10 UserPromptSubmit '' '')" KB_BEAT_AT_MS=soon)"
[ "$(jget "$o" 'has("at_ms")')" = false ] && ok "at_ms: a bad value is dropped and the beat goes out" || bad "bad at_ms (got: $o)"
if [ -n "${EPOCHREALTIME:-}" ]; then
  t0="$(hook_now_ms)"
  o="$(beat_dryrun claude prompt "$(hp he10 UserPromptSubmit '' '')")"
  t1="$(hook_now_ms)"
  v="$(jget "$o" .at_ms)"
  [ "$v" -ge "$t0" ] && [ "$v" -le "$t1" ] && ok "at_ms: milliseconds now" || bad "at_ms $v not in $t0..$t1"
fi
o="$(beat_dryrun omp resend '{"session_id":"he10","resent_event":"blocked","resent_at":1800000000,"kb_call":"ask:c1"}')"
[ "$(jget "$o" 'has("at_ms")')" = false ] && [ "$(jget "$o" .detail.call)" = ask:c1 ] \
  && ok "a beat said again is not given the time of now, and names its question" || bad "resend at_ms (got: $o)"

# omp says all of it itself.
o="$(beat_dryrun omp unblocked '{"session_id":"he11","kb_call":"approval:t_1","kb_scope":"call"}')"
[ "$(jget "$o" '.detail | tojson')" = '{"call":"approval:t_1","scope":"call"}' ] && ok "omp: unblocked names the question that is over" || bad "omp unblocked (got: $o)"
o="$(beat_dryrun omp unblocked '{"session_id":"he11","kb_call":"has space","kb_scope":"session"}')"
[ "$(jget "$o" .event)" = unblocked ] && [ "$(jget "$o" 'has("detail")')" = false ] && ok "omp: malformed names are dropped" || bad "omp malformed (got: $o)"
o="$(beat_dryrun omp turn_end '{"session_id":"he11","kb_stopped":true}')"
[ "$(jget "$o" .detail.stopped)" = true ] && ok "omp: kb_stopped is a turn a person stopped" || bad "omp stopped (got: $o)"
o="$(beat_dryrun omp turn_end '{"session_id":"he11","kb_stopped":"yes"}')$(beat_dryrun omp prompt '{"session_id":"he11","kb_stopped":true}')$(beat_dryrun codex turn_end '{"session_id":"he11","kb_stopped":true}')"
case "$o" in *stopped*) bad "stopped leaked: $o" ;; *) ok "stopped: only true, only on a turn end of claude or omp" ;; esac

# What it costs when nobody asks: the end of a batch is builtins only, whatever its size.
exec_shims "$EXB"
ex_batch="$(head -c 300000 /dev/zero | tr '\0' 'x' | jq -Rsc '. as $big
  | {session_id:"he12",transcript_path:"/t",cwd:"/w",hook_event_name:"PostToolBatch",tool_calls:[{tool_name:"Read",tool_input:{},tool_use_id:"t",tool_response:$big}]}')"
: >"$EXEC_LOG"
printf '%s' "$ex_batch" 2>/dev/null | env PATH="$EXB" "$BEAT_THROTTLE" claude close >/dev/null 2>&1
[ "$(exec_names)" = bash ] && ok "a batch without a question starts no program but the hook" || bad "batch cost: $(exec_names)"
hook_asks "$(marker_path he12)" add "" "Bash:1"
hk_is "with one, the whole payload is read" "unblocked - - agent - -" "$(hk PostToolBatch "$ex_batch")"

# --- which session omp made this one out of -----------------------------------
cf_in='{"session_id":"s-new","cwd":"/tmp/proj-a","came_from":{"session_id":"s-old","kind":"way","more":1}}'
o="$(beat_dryrun omp start "$cf_in")"
[ "$(jq -c '.came_from' <<<"$o" 2>/dev/null)" = '{"session_id":"s-old","kind":"way"}' ] \
  && ok "came_from: the start beat of omp says it" || bad "came_from (got: $o)"
cf_bad=0
for cf in "omp prompt" "omp end" "claude start"; do
  o="$(beat_dryrun ${cf% *} "${cf#* }" "$cf_in")"
  [ "$(jget "$o" 'has("came_from")')" = "false" ] || { cf_bad=1; echo "        [$cf] sent: $o"; }
done
for cf in '"s-old"' '{"session_id":"s-old"}' '{"kind":"way"}' 'null' '[1]'; do
  o="$(beat_dryrun omp start '{"session_id":"s-new","cwd":"/tmp/proj-a","came_from":'"$cf"'}')"
  [ "$(jget "$o" '.event')" = "start" ] && [ "$(jget "$o" 'has("came_from")')" = "false" ] \
    || { cf_bad=1; echo "        [$cf] sent: $o"; }
done
[ "$cf_bad" -eq 0 ] && ok "came_from: no other beat has it, and one it cannot read is left out" || bad "came_from refusals"

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
