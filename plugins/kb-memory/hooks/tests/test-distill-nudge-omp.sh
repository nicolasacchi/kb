#!/usr/bin/env bash
# test-distill-nudge-omp.sh — self-contained test matrix for
# kb-distill-nudge-omp.sh, reading the Oh My Pi session JSONL encoding
# (session header / message entries / toolCall arguments.command). Runs the
# REAL script against the checked-in omp-session-{commit,remembered}.jsonl
# fixtures: a commit-without-remembered session fires once (marker-gated)
# and appends to the shared distill-pending ledger; a remembered session is
# suppressed (MI-W0.3 success-aware suppression); no-commit sessions are
# silent no-ops.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-distill-nudge-omp.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
NUDGE="$HOOKS_DIR/kb-distill-nudge-omp.sh"
COMMIT_FIXTURE="$SCRIPT_DIR/fixtures/omp-session-commit.jsonl"
REMEMBERED_FIXTURE="$SCRIPT_DIR/fixtures/omp-session-remembered.jsonl"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-nudge-omp-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

export KB_SESSIONS_DIR="$TMPROOT/sessions"   # same gate every capture hook uses
export XDG_CACHE_HOME="$TMPROOT/cache"
unset KB_KEEP_EVERY_HOURS
mkdir -p "$KB_SESSIONS_DIR"

SID="fx01a034-0000-0000-0000-000000000001"

echo "== kb-distill-nudge-omp.sh test matrix =="
echo "tmp root: $TMPROOT"
echo

# --- 1. commit without a successful remember -> fires, appends ledger ------
out="$(printf '{"session_file":"%s","session_id":"%s","cwd":"/tmp/kb-omp-fixture"}\n' \
  "$COMMIT_FIXTURE" "$SID" | "$NUDGE" 2>/dev/null)"
if printf '%s' "$out" | grep -q 'commits were made since the last saved memory'; then
  ok "commit-without-remember prints the one-line nudge"
else
  bad "expected nudge output, got: [$out]"
fi

ledger="$XDG_CACHE_HOME/kb/distill-pending"
line="$(tail -1 "$ledger" 2>/dev/null || true)"
if printf '%s' "$line" | grep -qE "^omp $SID [0-9]+$"; then
  ok "ledger line appended as 'omp <sid> <epoch>'"
else
  bad "ledger line wrong: [$line]"
fi

if [ -e "$XDG_CACHE_HOME/kb/distill-nudged-omp-$SID" ]; then
  ok "marker written"
else
  bad "marker missing"
fi

# --- 2. second run for the same session -> silent (just reminded) ------------
out2="$(printf '{"session_file":"%s","session_id":"%s"}\n' "$COMMIT_FIXTURE" "$SID" \
  | "$NUDGE" 2>/dev/null)"
lines="$(wc -l <"$ledger" | tr -d ' ')"
if [ -z "$out2" ] && [ "$lines" = "1" ]; then
  ok "second run is a silent no-op (no duplicate ledger entry)"
else
  bad "second run not suppressed (out=[$out2] lines=$lines)"
fi

# --- 3. remembered marker present -> suppressed -----------------------------
sid2="fx01a034-0000-0000-0000-000000000002"
out3="$(printf '{"session_file":"%s","session_id":"%s"}\n' "$REMEMBERED_FIXTURE" "$sid2" \
  | "$NUDGE" 2>/dev/null)"
if [ -z "$out3" ] && [ "$(wc -l <"$ledger" | tr -d ' ')" = "1" ]; then
  ok "successful 'remembered <12-hex>' suppresses the nudge"
else
  bad "remembered fixture was not suppressed (out=[$out3])"
fi

# --- 4. no git commit at all -> silent --------------------------------------
sed 's/git commit -m \\"fix: repair the widget\\"/echo nothing to see/' \
  "$COMMIT_FIXTURE" >"$TMPROOT/nocommit.jsonl"
sid4="fx01a034-0000-0000-0000-000000000004"
out4="$(printf '{"session_file":"%s","session_id":"%s"}\n' "$TMPROOT/nocommit.jsonl" "$sid4" \
  | "$NUDGE" 2>/dev/null)"
if [ -z "$out4" ] && ! grep -q "$sid4" "$ledger" 2>/dev/null; then
  ok "session without git commits stays silent"
else
  bad "no-commit session fired (out=[$out4])"
fi

# --- 5. CLI mode derives sid from the session header ------------------------
rm -f "$XDG_CACHE_HOME/kb/distill-nudged-omp-$SID"
out5="$("$NUDGE" "$COMMIT_FIXTURE" 2>/dev/null)"
if printf '%s' "$out5" | grep -q 'commits were made since the last saved memory' \
   && tail -1 "$ledger" | grep -q "^omp $SID "; then
  ok "CLI mode reads sid from the file's own header"
else
  bad "CLI mode failed (out=[$out5])"
fi

# --- 5b. a commit appended after a scan still nudges, once -------------------
sid5="fx01a034-0000-0000-0000-000000000005"
grep -v 'git commit' "$COMMIT_FIXTURE" >"$TMPROOT/growing.jsonl"
grow() { printf '{"session_file":"%s","session_id":"%s"}\n' "$TMPROOT/growing.jsonl" "$sid5" | "$NUDGE" 2>/dev/null; }
g1="$(grow)"
grep 'git commit' "$COMMIT_FIXTURE" >>"$TMPROOT/growing.jsonl"
g2="$(grow)"
g3="$(grow)"
if [ -z "$g1$g3" ] && printf '%s' "$g2" | grep -q 'commits were made since the last saved memory' \
   && [ "$(grep -c "^omp $sid5 " "$ledger")" = 1 ]; then
  ok "a commit appended after a scan nudges, once"
else
  bad "appended commit (1=[$g1] 2=[$g2] 3=[$g3])"
fi

# --- 6. missing file / empty stdin -> exit 0, silent ------------------------
printf '{}\n' | "$NUDGE" >/dev/null 2>&1; rc6=$?
"$NUDGE" /nonexistent/file.jsonl >/dev/null 2>&1; rc7=$?
if [ "$rc6" = "0" ] && [ "$rc7" = "0" ]; then
  ok "missing payload fields / nonexistent file still exit 0"
else
  bad "non-silent failure paths (rc=$rc6/$rc7)"
fi

# --- 7. the reminder comes back (fake times in the state, no sleeping) -----
KD="$XDG_CACHE_HOME/kb"
ago() { echo $(($(date +%s) - $1 * 3600)); }
G="$TMPROOT/keep.jsonl"
# Without its own (old) time: the state below decides what is new.
commit_line="$(grep 'git commit' "$COMMIT_FIXTURE" | head -1 | sed 's/"timestamp":"[^"]*",//')"
saved_line='{"type":"message","message":{"role":"toolResult","content":[{"type":"text","text":"remembered abc123def456  (/kb/memory/x.html)"}]}}'
keep() { # <sid> [env...]
  local sid="$1"
  shift
  printf '{"session_file":"%s","session_id":"%s"}\n' "$G" "$sid" | env "$@" "$NUDGE" 2>/dev/null
}
set_state() { printf '%s %s %s\n' "$(ago "$2")" "$3" "$4" >"$KD/distill-keep-omp-$1"; }
check() { if eval "$2"; then ok "$1"; else bad "$1 (out=[$out] state=$(cat "$KD/distill-keep-omp-k1" 2>/dev/null))"; fi; }
MARK="commits were made since the last saved memory"

printf '%s\n' "$commit_line" >"$G"
out="$(keep k1)"
check "first commit, no save: reminds at once" '[[ $out == *"$MARK"* ]]'
check "the text is at most 400 characters and does not say to stop" '[ "${#out}" -le 400 ] && [[ $out != *[Ss]top* ]]'
set_state k1 1 0 1
printf '%s\n' "$commit_line" >>"$G"
out="$(keep k1)"
check "a second commit 1 hour later is silent" '[ -z "$out" ]'
set_state k1 21 1 1
out="$(keep k1)"
check "due 21 hours after the reminder" '[[ $out == *"$MARK"* ]]'
check "one ledger entry per session" '[ "$(grep -c "^omp k1 " "$ledger")" = 1 ]'
printf '%s\n' "$saved_line" >>"$G"
set_state k1 30 1 1
out="$(keep k1)"
read -r at pending _ <"$KD/distill-keep-omp-k1"
check "a save resets the clock" '[ -z "$out" ] && [ "$pending" = 0 ] && [ $(($(date +%s) - at)) -lt 60 ]'
set_state k1 100 0 1
out="$(keep k1)"
check "no new commit means silence" '[ -z "$out" ]'

printf '%s\n' "$commit_line" >"$G"
out="$(keep z1 KB_KEEP_EVERY_HOURS=0)"
check "=0: the first commit reminds" '[[ $out == *"$MARK"* ]]'
printf '%s\n' "$commit_line" >>"$G"
out="$(keep z1 KB_KEEP_EVERY_HOURS=0)"
check "=0: never a second time" '[ -z "$out" ] && [ ! -f "$KD/distill-keep-omp-z1" ]'

printf '%s\n' "$commit_line" >"$G"
: >"$KD/distill-nudged-omp-old1"
out="$(keep old1)"
check "a fresh old marker: silent" '[ -z "$out" ]'
: >"$KD/distill-nudged-omp-old2"
touch -d "@$(ago 21)" "$KD/distill-nudged-omp-old2"
out="$(keep old2)"
check "a 21 h old marker: a commit reminds" '[[ $out == *"$MARK"* ]]'
printf '%s\n' "$commit_line" "$saved_line" "$commit_line" >"$G"
printf 'done\n' >"$KD/distill-scan-omp-old3"
touch -d "@$(ago 21)" "$KD/distill-scan-omp-old3"
out="$(keep old3)"
check "a 21 h old done state: a commit after the save reminds" '[[ $out == *"$MARK"* ]]'
printf 'garbage\n' >"$KD/distill-keep-omp-b1"
out="$(keep b1; echo "rc=$?")"
check "a broken state file exits 0, silent" '[ "$out" = rc=0 ]'

# The kb_remember tool prints JSON, not `remembered <id>`: its success is a save.
tool_result() { # <text> <isError>
  jq -nc --arg t "$1" --argjson e "$2" \
    '{type:"message", message:{role:"toolResult", toolCallId:"c", toolName:"kb_remember", content:[{type:"text", text:$t}], isError:$e}}'
}
printf '%s\n' "$commit_line" >"$G"
tool_result $'{\n  "id": "abc123def456",\n  "path": "x.html"\n}' false >>"$G"
out="$(keep t1)"
check "a save through the kb_remember tool counts" '[ -z "$out" ] && [ -f "$KD/distill-keep-omp-t1" ]'
out="$(keep t1z KB_KEEP_EVERY_HOURS=0)"
check "=0: it settles the session too" '[ -z "$out" ] && [ "$(cat "$KD/distill-scan-omp-t1z")" = done ]'
printf '%s\n' "$commit_line" >"$G"
tool_result $'kb exited 1\n\n{\n  "error": "connection refused"\n}' true >>"$G"
tool_result $'{\n  "queued": true,\n  "id": null\n}' false >>"$G"
out="$(keep t2)"
check "a failed or queued one does not" '[[ $out == *"$MARK"* ]]'

# omp rewrites a session file shorter: its old lines are read again.
at_time() { sed "s/{/{\"timestamp\":\"$(date -u -d "@$(ago "$1")" +%Y-%m-%dT%H:%M:%S).000Z\",/"; }
{ printf '%s\n' "$commit_line" | at_time 40; printf '{"type":"custom","pad":"%0500d"}\n' 0; } >"$G"
keep s1 >/dev/null
set_state s1 21 0 1
printf '%s\n' "$commit_line" | at_time 40 >"$G"
out="$(keep s1)"
check "an old commit read again is not a new one" '[ -z "$out" ]'
printf '%s\n' "$commit_line" | at_time 1 >>"$G"
out="$(keep s1)"
check "a new one after it reminds" '[[ $out == *"$MARK"* ]]'

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
