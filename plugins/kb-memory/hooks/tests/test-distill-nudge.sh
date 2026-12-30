#!/usr/bin/env bash
# test-distill-nudge.sh — self-contained test matrix for
# kb-distill-nudge.sh (MI-W0.3): success-aware suppression (a `kb remember`
# that FAILED must not suppress the nudge) + Task-tool subagent sidecar
# scanning (a commit made entirely inside a subagent must still trigger
# it). Runs the REAL script against mktemp fixture transcripts, with a
# fake `kb` on PATH (only `command -v kb` needs to succeed — this script
# never actually calls it).
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-distill-nudge.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
NUDGE="$HOOKS_DIR/kb-distill-nudge.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-distill-nudge-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT

mkdir -p "$TMPROOT/bin"
export KB_CALL_SPY="$TMPROOT/kb-calls.log"
cat >"$TMPROOT/bin/kb" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"${KB_CALL_SPY:-/dev/null}"
exit 0
EOF
chmod +x "$TMPROOT/bin/kb"
export PATH="$TMPROOT/bin:$PATH"
unset KB_KEEP_EVERY_HOURS
export KB_SESSIONS_DIR="$TMPROOT/sessions"
mkdir -p "$KB_SESSIONS_DIR"

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

# run_nudge <transcript-path> <session-id> <cache-dir>
run_nudge() {
  local tpath="$1" sid="$2" cache="$3"
  export XDG_CACHE_HOME="$cache"
  mkdir -p "$cache"
  printf '%s' "{\"transcript_path\":\"$tpath\",\"session_id\":\"$sid\"}" | "$NUDGE"
}

# fires <desc> <transcript-path> <session-id>
fires() {
  local desc="$1" tpath="$2" sid="$3" out
  out="$(run_nudge "$tpath" "$sid" "$TMPROOT/cache-$sid")"
  if printf '%s' "$out" | grep -q '"systemMessage"'; then
    ok "$desc"
  else
    bad "$desc (expected a systemMessage; got: $out)"
  fi
}

# suppressed <desc> <transcript-path> <session-id>
suppressed() {
  local desc="$1" tpath="$2" sid="$3" out
  out="$(run_nudge "$tpath" "$sid" "$TMPROOT/cache-$sid")"
  if [ -z "$out" ]; then
    ok "$desc"
  else
    bad "$desc (expected silence; got: $out)"
  fi
}

# --- fixtures -------------------------------------------------------------

# t1: git commit, no `kb remember` at all.
mkdir -p "$TMPROOT/t1"
cat >"$TMPROOT/t1/transcript.jsonl" <<'JSONL'
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"do a commit"}]}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu1","name":"Bash","input":{"command":"git add -A && git commit -m 'wip'"}}]}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu1","content":[{"type":"text","text":"[main abc1234] wip"}]}]}}
JSONL

# t2: t1 + a SUCCESSFUL kb remember (the success marker present).
mkdir -p "$TMPROOT/t2"
cp "$TMPROOT/t1/transcript.jsonl" "$TMPROOT/t2/transcript.jsonl"
cat >>"$TMPROOT/t2/transcript.jsonl" <<'JSONL'
{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu2","name":"Bash","input":{"command":"kb remember 'fact'"}}]}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu2","content":[{"type":"text","text":"remembered abc123def456  (/kb/memory/x.html)"}]}]}}
JSONL

# t3: parent transcript is clean; the commit happened inside a Task-tool
# subagent sidecar.
mkdir -p "$TMPROOT/t3/sess-3/subagents"
cat >"$TMPROOT/t3/transcript.jsonl" <<'JSONL'
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"delegate to a subagent"}]}}
{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"spawning a subagent"}]}}
JSONL
cat >"$TMPROOT/t3/sess-3/subagents/agent1.jsonl" <<'JSONL'
{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu9","name":"Bash","input":{"command":"git commit -m 'from subagent'"}}]}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu9","content":[{"type":"text","text":"[main def5678] from subagent"}]}]}}
JSONL

# t4: regression fixture for the old bug — the `kb remember` COMMAND is
# present but it FAILED (no success marker in the output). The nudge
# must still fire.
mkdir -p "$TMPROOT/t4"
cp "$TMPROOT/t1/transcript.jsonl" "$TMPROOT/t4/transcript.jsonl"
cat >>"$TMPROOT/t4/transcript.jsonl" <<'JSONL'
{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu3","name":"Bash","input":{"command":"kb remember 'fact'"}}]}}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu3","content":[{"type":"text","text":"Error: daemon unreachable (connection refused)"}]}]}}
JSONL

echo "== kb-distill-nudge.sh test matrix (MI-W0.3) =="
echo "tmp root: $TMPROOT"
echo

fires      "commit, no success marker -> fires"                                "$TMPROOT/t1/transcript.jsonl" "sess-1"
suppressed "commit + success marker -> suppressed"                             "$TMPROOT/t2/transcript.jsonl" "sess-2"
fires      "sidecar-only commit -> fires"                                      "$TMPROOT/t3/transcript.jsonl" "sess-3"
fires      "regression: kb remember command present but FAILED -> still fires" "$TMPROOT/t4/transcript.jsonl" "sess-4"
fires      "no sidecar dir present -> unchanged single-file behavior"          "$TMPROOT/t1/transcript.jsonl" "sess-nosidecar"

# A second run: a reminder was just given, so a second run against the SAME cache dir must
# stay silent even though the transcript still matches.
out2="$(run_nudge "$TMPROOT/t1/transcript.jsonl" "sess-1" "$TMPROOT/cache-sess-1")"
if [ -z "$out2" ]; then
  ok "a second Stop right after a reminder is silent"
else
  bad "a second Stop right after a reminder is silent (got: $out2)"
fi

# --- a Stop reads only what was appended since the last one -----------------
line_text='{"type":"user","message":{"role":"user","content":[{"type":"text","text":"hello"}]}}'
line_commit='{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tuN","name":"Bash","input":{"command":"git commit -m later"}}]}}'
line_remembered='{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tuR","content":[{"type":"text","text":"remembered abc123def456  (/kb/memory/x.html)"}]}]}}'
mkdir -p "$TMPROOT/inc/sess-inc/subagents"
T="$TMPROOT/inc/transcript.jsonl"

printf '%s\n' "$line_text" >"$T"
suppressed "first Stop, no commit yet -> silent" "$T" "sess-inc"
printf '%s\n' "$line_commit" >>"$T"
fires      "a commit appended after a scan -> fires" "$T" "sess-inc"
suppressed "and once only" "$T" "sess-inc"

printf '%s\n' "$line_text" >"$T"
suppressed "before the subagent starts -> silent" "$T" "sess-inc-sub"
mkdir -p "$TMPROOT/inc/sess-inc-sub/subagents"
printf '%s\n' "$line_commit" >"$TMPROOT/inc/sess-inc-sub/subagents/agent1.jsonl"
fires      "a commit in a subagent file that appeared after a scan -> fires" "$T" "sess-inc-sub"

# A scan that ends inside a line must not lose what is split across it.
printf '%s\n%s' "$line_text" "${line_commit%ommit -m later*}" >"$T"
suppressed "a half-written commit line -> silent" "$T" "sess-inc-half"
printf '%s\n' "ommit -m later${line_commit##*ommit -m later}" >>"$T"
fires      "its second half arrives -> fires" "$T" "sess-inc-half"

# A remember resets the clock: a commit right after it is silent.
printf '%s\n%s\n' "$line_commit" "$line_remembered" >"$T"
suppressed "commit and remember -> silent" "$T" "sess-inc-done"
printf '%s\n' "$line_commit" >>"$T"
suppressed "another commit within 20 h of the remember -> silent" "$T" "sess-inc-done"

# A rewritten, shorter transcript is read again from the start.
{ for _ in 1 2 3 4 5; do printf '%s\n' "$line_text"; done; } >"$T"
suppressed "five lines, no commit -> silent" "$T" "sess-inc-short"
printf '%s\n' "$line_commit" >"$T"
fires      "a shorter transcript with a commit -> fires" "$T" "sess-inc-short"

# The saving itself: bytes already read are not read again. The commit here is
# swapped into the old part, where only a second full read would find it.
pad="$(printf '%*s' $(( ${#line_commit} - ${#line_text} )) '')"
printf '%s\n' "$line_text$pad" >"$T"
suppressed "old part without a commit -> silent" "$T" "sess-inc-read"
printf '%s\n%s\n' "$line_commit" "$line_text" >"$T"
suppressed "bytes read before are not read again" "$T" "sess-inc-read"

# SLATE2: a firing nudge posts nothing to the slate (the ask lane holds
# questions only) — the fake `kb` must never have been called with `slate`.
if grep -q '^slate' "$KB_CALL_SPY" 2>/dev/null; then
  bad "the nudge never posts a slate ask (kb calls: $(cat "$KB_CALL_SPY"))"
else
  ok "the nudge never posts a slate ask"
fi

# --- the reminder that comes back (fake times in the state, no sleeping) ----
RECALL="$HOOKS_DIR/kb-recall.sh"
KC="$TMPROOT/keep"
K="$KC/kb"
mkdir -p "$K"
T="$TMPROOT/keep.jsonl"
ago() { echo $(($(date +%s) - $1 * 3600)); }
# keep <sid> [env...] - one Stop; prints the hook's stdout.
keep() {
  local sid="$1"
  shift
  printf '{"transcript_path":"%s","session_id":"%s"}' "$T" "$sid" \
    | env XDG_CACHE_HOME="$KC" "$@" "$NUDGE"
  RC=$?
}
note() { [ -f "$K/distill-keep-note-$1" ]; }
state() { cat "$K/distill-keep-$1" 2>/dev/null; }
# set_state <sid> <hours ago> <commit pending> <reminded>
set_state() { printf '%s %s %s\n' "$(ago "$2")" "$3" "$4" >"$K/distill-keep-$1"; }
check() { if eval "$2"; then ok "$1"; else bad "$1 (state: $(state k1) $(ls "$K" | tr '\n' ' '))"; fi; }

printf '%s\n' "$line_commit" >"$T"
out="$(keep k1)"
check "first commit, no save: reminds at once, to the person" '[[ $out == *systemMessage*"commits were made since the last saved memory"* ]]'
check "and leaves a pending line for the agent" 'note k1'
text="$(printf '%s' "$out" | jq -r .systemMessage)"
check "the text is at most 400 characters and does not say to stop" '[ "${#text}" -le 400 ] && [[ $text != *[Ss]top* ]] && [[ $text == *"at most 3 facts"*"--summary"*"kb recall"* ]]'
check "one ledger entry" '[ "$(grep -c "^claude k1 " "$K/distill-pending")" = 1 ]'
rm -f "$K/distill-keep-note-k1"

set_state k1 1 0 1
printf '%s\n' "$line_commit" >>"$T"
out="$(keep k1)"
check "a second commit 1 hour later is silent" '[ -z "$out" ] && ! note k1'
set_state k1 21 1 1
out="$(keep k1)"
check "that commit is still due 21 hours after the reminder, with nothing new read" 'note k1'
check "a later reminder prints no systemMessage" '[ -z "$out" ]'
check "the ledger keeps one entry per session" '[ "$(grep -c "^claude k1 " "$K/distill-pending")" = 1 ]'
rm -f "$K/distill-keep-note-k1"
set_state k1 21 0 1
printf '%s\n' "$line_commit" >>"$T"
keep k1 >/dev/null
check "a commit 21 hours after the reminder reminds again" 'note k1'

printf '%s\n' "$line_text" "$line_remembered" >>"$T"
set_state k1 30 1 1
keep k1 >/dev/null
read -r at pending _ <"$K/distill-keep-k1"
check "a save resets the clock and drops the pending line" '[ "$pending" = 0 ] && [ $(($(date +%s) - at)) -lt 60 ] && ! note k1'
printf '%s\n' "$line_commit" >>"$T"
keep k1 >/dev/null
check "a commit right after the save is silent" '! note k1'
set_state k1 21 1 1
keep k1 >/dev/null
check "and reminds 20 hours after the save" 'note k1'
rm -f "$K/distill-keep-note-k1"
set_state k1 100 0 1
printf '%s\n' "$line_text" >>"$T"
out="$(keep k1)"
check "no new commit means silence, however long ago" '[ -z "$out" ] && ! note k1'
set_state k1 2 1 1
keep k1 KB_KEEP_EVERY_HOURS=1 >/dev/null
check "KB_KEEP_EVERY_HOURS sets the interval" 'note k1'
rm -f "$K/distill-keep-note-k1"

# KB_KEEP_EVERY_HOURS=0: once per session, and a save settles it.
printf '%s\n' "$line_commit" >"$T"
out="$(keep z1 KB_KEEP_EVERY_HOURS=0)"
check "=0: the first commit reminds" '[[ $out == *systemMessage* ]] && note z1'
printf '%s\n' "$line_commit" >>"$T"
out="$(keep z1 KB_KEEP_EVERY_HOURS=0)"
check "=0: never a second time" '[ -z "$out" ] && [ ! -f "$K/distill-keep-z1" ]'
printf '%s\n' "$line_commit" "$line_remembered" >"$T"
keep z2 KB_KEEP_EVERY_HOURS=0 >/dev/null
printf '%s\n' "$line_commit" >>"$T"
out="$(keep z2 KB_KEEP_EVERY_HOURS=0)"
check "=0: a save settles the session" '[ -z "$out" ] && [ "$(cat "$K/distill-scan-z2")" = done ]'

# State of the old version counts as a reminder at its file time.
printf '%s\n' "$line_commit" >"$T"
: >"$K/distill-nudged-old1"
keep old1 >/dev/null
check "a fresh old marker: silent" '! note old1'
: >"$K/distill-nudged-old2"
touch -d "@$(ago 21)" "$K/distill-nudged-old2"
out="$(keep old2)"
check "a 21 h old marker: a commit reminds, not as the first time" '[ -z "$out" ] && note old2'
printf '%s\n' "$line_commit" "$line_remembered" "$line_commit" >"$T"
printf 'done\n' >"$K/distill-scan-old3"
keep old3 >/dev/null
check "a fresh old done state: silent" '! note old3'
printf 'done\n' >"$K/distill-scan-old4"
touch -d "@$(ago 21)" "$K/distill-scan-old4"
keep old4 >/dev/null
check "a 21 h old done state: a commit after the save reminds" 'note old4'
printf '%s\n' "$line_text" >>"$T"
keep old4 >/dev/null
check "and a finished scan goes on reading" '[ "$(cat "$K/distill-scan-old4")" != done ]'

printf '%s\n' "$line_commit" >"$T"
printf 'garbage here\n' >"$K/distill-keep-b1"
out="$(keep b1; echo "rc=$?")"
check "a broken state file exits 0, silent, and is rewritten" '[ "$out" = rc=0 ] && [[ $(state b1) =~ ^[0-9]+\ [01]\ [01]$ ]]'
mkdir -p "$K/distill-keep-b2"
out="$(keep b2; echo "rc=$?")"
check "a state that cannot be written never reminds" '[ "$out" = rc=0 ] && ! note b2'
out="$(printf '{"transcript_path":"%s","session_id":"sub1","agent_id":"a1"}' "$T" | XDG_CACHE_HOME="$KC" "$NUDGE")"
check "a subagent gets no reminder" '[ -z "$out" ] && ! note sub1'

# Lines count by their own time, not by the order the files are read in.
at_time() { # <hours ago> <line>
  printf '%s\n' "{\"timestamp\":\"$(date -u -d "@$(ago "$1")" +%Y-%m-%dT%H:%M:%S).000Z\",${2#\{}"
}
mkdir -p "$TMPROOT/o1/subagents"
at_time 2 "$line_remembered" >"$T"
at_time 3 "$line_commit" >"$TMPROOT/o1/subagents/agent-a.jsonl"
keep o1 >/dev/null
check "a subagent's commit before the parent's save leaves nothing pending" '[[ $(state o1) == *" 0 0" ]]'
at_time 1 "$line_commit" >>"$TMPROOT/o1/subagents/agent-a.jsonl"
set_state o1 21 0 1
keep o1 >/dev/null
check "one after it reminds" 'note o1'
# A transcript that shrank is read again in full.
{ at_time 40 "$line_commit"; at_time 39 "$line_remembered"; printf '%s\n' "$line_text" "$line_text"; } >"$T"
keep o2 >/dev/null
set_state o2 21 0 1
{ at_time 40 "$line_commit"; at_time 39 "$line_remembered"; } >"$T"
keep o2 >/dev/null
read -r at _ <"$K/distill-keep-o2"
check "an old save read again does not reset the clock" '[ $(($(date +%s) - at)) -gt 72000 ]'
at_time 1 "$line_commit" >>"$T"
keep o2 >/dev/null
check "and the next commit reminds" 'note o2'

# --- the pending line reaches the next real prompt of THIS session ----------
prompt() { # <sid> <prompt>
  jq -n --arg s "$1" --arg p "$2" '{session_id:$s, cwd:"/tmp", prompt:$p}' \
    | env XDG_CACHE_HOME="$KC" KB_HOOK_FMT=plain KB_TURN=0 "$RECALL" 2>/dev/null
}
printf '%s\n' "$line_commit" >"$T"
keep p1 >/dev/null
MARK="commits were made since the last saved memory"
out="$(prompt other "please fix the login test")"
check "another session never sees it" '[[ $out != *"$MARK"* ]] && note p1'
out="$(prompt p1 "<task-notification>
<task-id>t</task-id>
</task-notification>")"
check "a background-task notice does not use it up" '[[ $out != *"$MARK"* ]] && note p1'
out="$(jq -n '{session_id:"p1", cwd:"/tmp", prompt:"ok"}' | env XDG_CACHE_HOME="$KC" KB_TURN=0 "$RECALL" 2>/dev/null)"
check "the next real prompt carries it in additionalContext" '[[ $(jq -r .hookSpecificOutput.additionalContext <<<"$out") == *"$MARK"* ]] && ! note p1'
out="$(prompt p1 "please fix the login test")"
check "and only that one" '[[ $out != *"$MARK"* ]]'

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
