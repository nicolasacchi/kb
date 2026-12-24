#!/usr/bin/env bash
# kb-beat-pretool.sh — a deduped tool-START beat, registered under Claude's
# PreToolUse (OL IDEA4). It lets a quiet live session say what it last
# started: the Now band and `kb sessions status` print `last: Bash · 38m`
# beside `stalled?`, so a 45-minute `cargo build --release` reads as work
# and not as a corpse. The daemon keeps the NAME and the instant, in memory
# only; started is not running, and the label says so.
#
# One beat per change of tool name, or per KB_BEAT_TOOLS_MIN_INTERVAL_SECS
# (default 180) while the same tool repeats. A marker file holds the last name
# sent; its mtime is the interval clock. Same fail-open contract as
# kb-beat-throttle.sh: every failure path is "send nothing, exit 0". A
# PreToolUse hook must NEVER block or deny a tool, so this script never exits
# 2 and never prints to stdout (apart from kb-beat.sh's own DRYRUN body).
#
# Only the tool NAME is read from the payload (`tool_name`), never
# `tool_input` -- with ONE exception (GLANCE2): a main-thread AskUserQuestion or
# ExitPlanMode is a BLOCK, not a heartbeat, so that call builds a bounded
# `kb_request` (the first question + up to 4 option labels, or the plan's first
# line; never the plan body) and sends `kb-beat.sh claude blocked` instead. It
# skips the same-tool dedupe and writes no marker (each ask is its own block).
# Every other tool's `tool_input` stays unread. KB_BEAT_CONTENT=0 builds the
# request without any text (kind + tool only). A payload with a non-empty `agent_id` is a subagent's tool
# call: it never names the parent's last tool, so it sends nothing and the
# parent's own `Agent`/`Task` start stays the evidence.
#
# Kill switches: KB_BEAT=0 (every beat), KB_BEAT_HEARTBEAT=0 (a tool-start beat
# is a mid-turn beat, so silencing the heartbeat silences this too) and
# KB_BEAT_TOOLS=0 (only this).
#
# Usage: kb-beat-pretool.sh <harness>   (stdin = the PreToolUse payload,
# forwarded to `kb-beat.sh <harness> tool start` unmodified when sent)
set -u
export KB_BEAT_PID="$PPID" # the harness, not this script (see kb-beat.sh)

case "${KB_BEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
case "${KB_BEAT_HEARTBEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
case "${KB_BEAT_TOOLS:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

MIN_INTERVAL="${KB_BEAT_TOOLS_MIN_INTERVAL_SECS:-180}"
case "$MIN_INTERVAL" in '' | *[!0-9]*) MIN_INTERVAL=180 ;; esac

HOOK_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 0
. "$HOOK_DIR/kb-hook-lib.sh" 2>/dev/null || exit 0
BEAT_SH="$HOOK_DIR/kb-beat.sh"

harness="${1:-claude}"

input="$(cat 2>/dev/null)" || input=""
[ -n "$input" ] || exit 0

# ONE jq call. The separator is the ASCII unit separator, NOT a tab: tab is IFS
# whitespace, so `read` would collapse an empty tool_name into the next field
# and a subagent payload could be mistaken for a main-thread one.
fields="$(printf '%s' "$input" | jq -r '[.session_id, .tool_name, .agent_id] | map(if type == "string" then . else "" end) | join("\u001f")' 2>/dev/null)" || exit 0
sid=""
tool=""
agent=""
IFS=$'\x1f' read -r sid tool agent <<<"$fields" || true
[ -n "$sid" ] || exit 0
[ -n "$tool" ] || exit 0
[ -z "$agent" ] || exit 0

# GLANCE2: a pending question / plan approval is a block carrying its request.
if [ "$harness" = "claude" ]; then
  case "$tool" in
    AskUserQuestion | ExitPlanMode)
      content=1
      [ "${KB_BEAT_CONTENT:-}" != "0" ] || content=0
      beat_in="$(printf '%s' "$input" | jq -c --argjson content "$content" '
        def clean: if type != "string" then ""
          else gsub("[\t\r\n]"; " ") | gsub("[\u0001-\u001f\u007f]"; "") | gsub("\\s+"; " ")
               | sub("^ +"; "") | sub(" +$"; "") end;
        (.tool_input | if type == "object" then . else {} end) as $ti
        | (if .tool_name == "AskUserQuestion" then
            ([ $ti.questions | arrays | .[] | objects ] | .[0] // {}) as $q
            | {kind: "question", tool: "AskUserQuestion"}
              + (if $content == 1 then
                  ( (if ($q.question | clean | length) > 0 then {question: ($q.question | clean | .[0:240])} else {} end)
                  + ([ $q.options | arrays | .[]
                       | (if type == "object" then .label else . end) | clean
                       | select(length > 0) | .[0:80] ] | .[0:4]
                     | if length > 0 then {options: .} else {} end) )
                 else {} end)
          else
            {kind: "plan", tool: "ExitPlanMode"}
              + (if $content == 1 then
                  ([ $ti.plan | strings | split("\n")[] | sub("^[\\s#]+"; "") | clean | select(length > 0) ]
                   | .[0] // "" | .[0:240]) as $line
                  | (if $line != "" then {question: $line} else {} end)
                 else {} end)
          end) as $r
        | { session_id, cwd, model, transcript_path, permission_mode, hook_event_name, tool_name,
            kb_request: $r }
        | with_entries(select(.value != null))' 2>/dev/null)" || beat_in=""
      [ -z "$beat_in" ] || printf '%s' "$beat_in" | "$BEAT_SH" "$harness" blocked
      exit 0
      ;;
  esac
fi

marker_dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
mkdir -p "$marker_dir" 2>/dev/null || exit 0
marker="$marker_dir/beat-tool-$(hook_sid_key "$sid")"

send=1
if [ -f "$marker" ]; then
  last="$(cat "$marker" 2>/dev/null)" || last=""
  if [ "$last" = "$tool" ]; then
    now="$(date -u +%s)" || exit 0
    mtime="$(stat -c %Y "$marker" 2>/dev/null || stat -f %m "$marker" 2>/dev/null || echo 0)"
    case "$mtime" in '' | *[!0-9]*) mtime=0 ;; esac
    [ $((now - mtime)) -ge "$MIN_INTERVAL" ] || send=0
  fi
fi
[ "$send" -eq 1 ] || exit 0

printf '%s' "$input" | "$BEAT_SH" "$harness" tool start
printf '%s' "$tool" >"$marker" 2>/dev/null || true
exit 0
