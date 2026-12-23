#!/usr/bin/env bash
# test-recall-turn.sh — v0.44 F6: kb-recall.sh's KB_TURN=1 path (ONE `kb turn`
# call instead of `kb context` + `kb recall`).
#
#   1. KB_TURN=1 injects exactly the daemon's `text`, and never spawns
#      `kb recall` / `kb context` when the turn call answered.
#   2. A degraded lane is NAMED in one trailing line, not dropped silently.
#   3. Turn 1 asks for lanes recall,context; later turns ask for recall only.
#   4. ANY failure of `kb turn` (older daemon, unreachable, bad JSON) falls
#      back to the old two-call path, whose output is unchanged.
#   5. Without KB_TURN=1, `kb turn` is never called (the flag is the A/B gate),
#      and a non-v2 KB_RECALL_LAYOUT takes the old path (the route speaks v2).
#   7. The prompt is the LAST argument of every call, after a literal `--`, so
#      a prompt that starts with a dash is a query and never an option.
#   8. The daemon URL rule for the CLI calls: loopback leaves KB_CONFIG_DIR
#      alone, a URL stored beside the token pins it there, any other URL points
#      it at no token.
#
# Fake `kb` on PATH logs its argv; `jq` is real.
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-recall-turn.sh
set -u
# SG-Q3: these cases test rendering/lanes, not the trivial-prompt skip (their
# prompts are deliberately short); test-recall-dedup.sh covers the skip.
export KB_RECALL_SKIP_TRIVIAL=0

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
RECALL="$HOOKS_DIR/kb-recall.sh"
V2="$SCRIPT_DIR/fixtures/recall-layout-v2.txt"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-recall-turn-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

mkdir -p "$TMPROOT/bin"
export LOG="$TMPROOT/calls.log"
cat >"$TMPROOT/bin/kb" <<'EOF2'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$LOG"
case "$1" in
  turn)
    [ "${TURN_FAIL:-0}" = "1" ] && exit 1
    [ -n "${TURN_JSON:-}" ] && { printf '%s' "$TURN_JSON"; exit 0; }
    exit 1
    ;;
  recall)
    printf '%s' '{"hits":[{"title":"OLD","kb":"main","id":"abc123def456"}]}'
    exit 0
    ;;
  context)
    printf '%s' '{"scent":"2 prior sessions"}'
    exit 0
    ;;
esac
exit 0
EOF2
chmod +x "$TMPROOT/bin/kb"
export PATH="$TMPROOT/bin:$PATH"
export XDG_CACHE_HOME="$TMPROOT/cache"

n=0
hook() { # <extra env assignments...> ; prints the injected block (plain shape)
  n=$((n + 1))
  : >"$LOG"
  printf '%s' "{\"session_id\":\"s-turn-$n\",\"cwd\":\"/tmp\",\"prompt\":\"q\"}" \
    | env KB_HOOK_FMT=plain "$@" "$RECALL" 2>/dev/null
}
gold="$(cat "$V2")"
text_json="$(jq -n --arg t "$gold" '{text:$t, recalled:[], })' 2>/dev/null || true)"
text_json="$(jq -n --arg t "$gold" '{text:$t, recalled:[]}')"

echo "== kb-recall.sh KB_TURN=1 =="

# --- 1. injects the daemon text; the two old calls are not made ----------
out="$(hook KB_TURN=1 TURN_JSON="$text_json")"
if [ "$out" = "$gold" ]; then ok "KB_TURN=1 injects the daemon's text byte-for-byte"; else bad "text not injected verbatim"; printf '%s\n' "$out" | head -5; fi
if grep -q '^turn ' "$LOG" && ! grep -qE '^(recall|context) ' "$LOG"; then ok "only kb turn ran (no kb recall / kb context)"; else bad "unexpected calls: $(tr '\n' '|' <"$LOG")"; fi

# --- 3. lanes: first turn recall,context ; later turn recall -------------
if grep -q -- '--lanes recall,context' "$LOG"; then ok "turn 1 asks for lanes recall,context"; else bad "turn 1 lanes wrong: $(cat "$LOG")"; fi
if grep -q -- '--deadline-ms' "$LOG"; then ok "a deadline is passed to the daemon"; else bad "no --deadline-ms"; fi
n=$((n + 1)); : >"$LOG"
printf '%s' '{"session_id":"s-turn-repeat","cwd":"/tmp","prompt":"q"}' | KB_HOOK_FMT=plain KB_TURN=1 TURN_JSON="$text_json" "$RECALL" >/dev/null 2>&1
printf '%s' '{"session_id":"s-turn-repeat","cwd":"/tmp","prompt":"q2"}' | KB_HOOK_FMT=plain KB_TURN=1 TURN_JSON="$text_json" "$RECALL" >/dev/null 2>&1
if grep -E -- '^turn .* -- q2$' "$LOG" | grep -qE -- '--lanes recall,slate --'; then ok "turn 2+ asks for lanes recall,slate (no context scent)"; else bad "later-turn lanes wrong: $(cat "$LOG")"; fi

# --- 2. a degraded lane is named -----------------------------------------
deg_json="$(jq -n --arg t "$gold" '{text:$t, recalled:[], degraded:[{kb:"turn",lane:"recall",error_class:"timeout"}], degraded_note:"kb: recall skipped (timeout)"}')"
out="$(hook KB_TURN=1 TURN_JSON="$deg_json")"
last="$(printf '%s\n' "$out" | tail -n 1)"
if [ "$last" = "kb: recall skipped (timeout)" ]; then ok "a degraded lane is named in one trailing line"; else bad "degraded line missing (last: $last)"; fi
if [ "$(printf '%s\n' "$out" | head -n -2)" = "$gold" ]; then ok "the named line is appended AFTER the untouched block"; else bad "block altered by the degraded line"; fi
empty_deg="$(jq -n '{text:"", recalled:[], degraded_note:"kb: recall skipped (timeout)"}')"
out="$(hook KB_TURN=1 TURN_JSON="$empty_deg")"
if [ "$out" = "kb: recall skipped (timeout)" ]; then ok "an all-lanes-failed turn still says so (not silence)"; else bad "empty-turn note lost: $out"; fi

# --- 4. failure falls back to the old path --------------------------------
out="$(hook KB_TURN=1 TURN_FAIL=1)"
case "$out" in
  *"OLD"*) ok "kb turn failing falls back to kb recall" ;;
  *) bad "no fallback (got: $out)" ;;
esac
if grep -q '^recall ' "$LOG"; then ok "fallback spawned kb recall"; else bad "fallback never called recall"; fi
out="$(hook KB_TURN=1 TURN_JSON='not json')"
case "$out" in
  *"OLD"*) ok "bad JSON from kb turn falls back" ;;
  *) bad "bad JSON not handled (got: $out)" ;;
esac

# --- 5. the flag gates it; non-v2 layouts keep the old path ---------------
out="$(hook TURN_JSON="$text_json")"
if ! grep -q '^turn ' "$LOG"; then ok "without KB_TURN=1, kb turn is never called"; else bad "kb turn called without the flag"; fi
case "$out" in *"OLD"*) ok "default path output unchanged" ;; *) bad "default path changed: $out" ;; esac
out="$(hook KB_TURN=1 KB_RECALL_LAYOUT=v1 TURN_JSON="$text_json")"
if ! grep -q '^turn ' "$LOG"; then ok "KB_RECALL_LAYOUT=v1 bypasses kb turn"; else bad "kb turn used under layout v1"; fi

# --- 6. the slate lane rides the turn call (v0.44 X6) ----------------------
# Golden: with the same slate text, KB_TURN=1 and the legacy two-lane path
# inject byte-identical output; the cursor advances from the turn's head_seq;
# `kb slate` is never spawned when the turn served the lane.
SLATE_TXT="slate: now pruning the north rows"
cat >"$TMPROOT/bin/kb" <<'EOF2'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$LOG"
case "$1" in
  turn)
    [ -n "${TURN_JSON:-}" ] && { printf '%s' "$TURN_JSON"; exit 0; }
    exit 1
    ;;
  recall) printf '%s' "$RECALL_PACK"; exit 0 ;;
  context) printf '%s' '{"scent":"no prior context"}'; exit 0 ;;
  slate) printf '%s' "$SLATE_RESP"; exit 0 ;;
esac
exit 0
EOF2
chmod +x "$TMPROOT/bin/kb"
export RECALL_PACK
RECALL_PACK="$(cat "$SCRIPT_DIR/fixtures/recall-pack-5.json")"
export SLATE_RESP
SLATE_RESP="$(jq -n --arg t "$SLATE_TXT" '{text:$t, head_seq:7}')"
slate_turn_json="$(jq -n --arg t "$gold"$'\n\n'"$SLATE_TXT" '{text:$t, recalled:[], head_seq:7}')"

legacy="$(hook TURN_JSON="$slate_turn_json")"
legacy_log="$(cat "$LOG")"
turned="$(hook KB_TURN=1 TURN_JSON="$slate_turn_json")"
turn_log="$(cat "$LOG")"
if [ "$legacy" = "$turned" ]; then ok "KB_TURN=1 with a slate lane is byte-identical to the legacy path"; else bad "slate golden differs"; diff <(printf '%s' "$legacy") <(printf '%s' "$turned") | head; fi
case "$legacy_log" in *"slate open"*) ok "legacy path spawned kb slate" ;; *) bad "legacy path never called kb slate: $legacy_log" ;; esac
case "$turn_log" in *"slate"*"--lanes"*|*"--lanes"*"slate"*) ok "the turn call asked for the slate lane" ;; *) bad "no slate lane in: $turn_log" ;; esac
if ! printf '%s\n' "$turn_log" | grep -q '^slate '; then ok "no separate kb slate spawn when the turn served the lane"; else bad "kb slate spawned despite the turn lane: $turn_log"; fi
cf="$(ls "$XDG_CACHE_HOME"/kb/slate-cursor-s-turn-* 2>/dev/null | tail -1)"
if [ -n "$cf" ] && [ "$(cat "$cf")" = "7" ]; then ok "the cursor advances to the turn's head_seq"; else bad "cursor not advanced (file: ${cf:-none})"; fi
# A following prompt of the SAME session sends the cursor as --slate-since.
: >"$LOG"
printf '%s' '{"session_id":"s-slate-cursor","cwd":"/tmp","prompt":"q"}' | KB_HOOK_FMT=plain KB_TURN=1 TURN_JSON="$slate_turn_json" "$RECALL" >/dev/null 2>&1
: >"$LOG"
printf '%s' '{"session_id":"s-slate-cursor","cwd":"/tmp","prompt":"q2"}' | KB_HOOK_FMT=plain KB_TURN=1 TURN_JSON="$slate_turn_json" "$RECALL" >/dev/null 2>&1
if grep -q -- '--slate-since 7' "$LOG"; then ok "the second prompt sends --slate-since <cursor>"; else bad "no --slate-since: $(cat "$LOG")"; fi

# --- 7. a prompt that starts with a dash is the query, in every call ---------
# One argument per line, one file per call. `turn` always fails so the same run
# also reaches `context` and `recall`; SKEW makes the calls that carry the
# dedup flags fail as an older CLI would, so both retries run too.
export ARGV_DIR="$TMPROOT/argv"
cat >"$TMPROOT/bin/kb" <<'EOF2'
#!/usr/bin/env bash
i=1
while [ -e "$ARGV_DIR/$1.$i" ]; do i=$((i + 1)); done
printf '%s\n' "$@" >"$ARGV_DIR/$1.$i"
printf '%s\n' "${KB_CONFIG_DIR-unset}" >"$ARGV_DIR/$1.$i.env"
if [ "${SKEW:-}" = 1 ] && printf '%s\n' "$@" | grep -qx -- '--dedup-session'; then
  echo "error: unexpected argument '--dedup-session' found" >&2
  exit 2
fi
case "$1" in
  recall) printf '%s' '{"hits":[{"title":"HIT","kb":"main","id":"abc123def456"}]}' ;;
  context) printf '%s' '{"scent":"no prior context"}' ;;
  turn) exit 1 ;;
esac
exit 0
EOF2
chmod +x "$TMPROOT/bin/kb"
n=100
argv_hook() { # <prompt> <env assignments...>: one first-turn prompt; sets out
  local p="$1"
  shift
  n=$((n + 1))
  rm -rf "$ARGV_DIR"
  mkdir -p "$ARGV_DIR"
  out="$(jq -n --arg s "s-argv-$n" --arg p "$p" '{session_id:$s, cwd:"/tmp", prompt:$p}' \
    | env KB_HOOK_FMT=plain "$@" "$RECALL" 2>"$TMPROOT/argv.err")"
}
query_last() { # <file> <prompt>: the prompt is the last argument, `--` the one before, and nowhere else
  [ -f "$1" ] && [ "$(tail -n 1 "$1")" = "$2" ] && [ "$(tail -n 2 "$1" | head -n 1)" = "--" ] \
    && [ "$(grep -cxF -- "$2" "$1")" = 1 ]
}
for p in "- fix the parser" "--help" "--daemon=https://other.example"; do
  argv_hook "$p" KB_TURN=1
  miss=""
  for f in turn.1 context.1 recall.1; do query_last "$ARGV_DIR/$f" "$p" || miss="$miss $f"; done
  if [ -z "$miss" ]; then ok "prompt '$p' reaches kb turn, context and recall as the query"; else bad "prompt '$p' misplaced in:$miss ($(tr '\n' ' ' <"$ARGV_DIR/recall.1" 2>/dev/null))"; fi
  case "$out" in *HIT*) ok "prompt '$p' keeps its memories" ;; *) bad "prompt '$p' lost its memories (got: $out)" ;; esac
  argv_hook "$p" KB_TURN=1 SKEW=1
  if query_last "$ARGV_DIR/turn.2" "$p" && query_last "$ARGV_DIR/recall.2" "$p"; then
    ok "prompt '$p' is the query in both retries too"
  else bad "prompt '$p' misplaced in a retry ($(ls "$ARGV_DIR" | tr '\n' ' '))"; fi
done

# --- 8. which daemon URL lets the CLI find the token --------------------------
CFG="$TMPROOT/config"
mkdir -p "$CFG/kb"
unset KB_CONFIG_DIR
cfg_seen() { sort -u "$ARGV_DIR"/*.env | tr '\n' ' '; }
argv_hook "which port" XDG_CONFIG_HOME="$CFG"
if [ "$(cfg_seen)" = "unset " ] && [ ! -s "$TMPROOT/argv.err" ]; then ok "no KB_DAEMON_URL: the CLI environment is untouched, nothing is logged"; else bad "default daemon: $(cfg_seen) $(cat "$TMPROOT/argv.err")"; fi
argv_hook "which port" XDG_CONFIG_HOME="$CFG" KB_DAEMON_URL="http://127.0.0.1:4999"
if [ "$(cfg_seen)" = "unset " ] && [ ! -s "$TMPROOT/argv.err" ] && grep -qx 'http://127.0.0.1:4999' "$ARGV_DIR/recall.1"; then ok "a loopback URL keeps the token"; else bad "loopback daemon: $(cfg_seen)"; fi
argv_hook "which port" XDG_CONFIG_HOME="$CFG" KB_DAEMON_URL="https://other.example"
if [ "$(cfg_seen)" = "/nonexistent/kb " ]; then ok "another URL: every kb call runs without a token file"; else bad "untrusted daemon: $(cfg_seen)"; fi
if [ "$(grep -c 'the kb token is not sent' "$TMPROOT/argv.err")" = 1 ] && ! grep -q 'other.example' "$TMPROOT/argv.err"; then ok "another URL logs one line, without the URL"; else bad "untrusted log: $(cat "$TMPROOT/argv.err")"; fi
printf 'https://other.example/\n' >"$CFG/kb/daemon-url"
argv_hook "which port" XDG_CONFIG_HOME="$CFG" KB_DAEMON_URL="https://other.example"
if [ "$(cfg_seen)" = "$CFG/kb " ] && [ ! -s "$TMPROOT/argv.err" ]; then ok "the URL stored beside the token gets that token"; else bad "stored daemon: $(cfg_seen) $(cat "$TMPROOT/argv.err")"; fi
# The session-start hook applies the same rule.
wake_seen() {
  rm -rf "$ARGV_DIR"
  mkdir -p "$ARGV_DIR"
  printf '%s' '{"session_id":"s-wake-url","cwd":"/tmp"}' \
    | env XDG_CONFIG_HOME="$CFG" KB_DAEMON_URL="$1" "$HOOKS_DIR/kb-wake.sh" >/dev/null 2>&1
  cat "$ARGV_DIR/recall.1.env" 2>/dev/null
}
if [ "$(wake_seen "https://third.example")" = "/nonexistent/kb" ] && [ "$(wake_seen "http://localhost:4000")" = "unset" ]; then
  ok "kb-wake.sh applies the same rule"
else bad "kb-wake.sh token rule"; fi

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
