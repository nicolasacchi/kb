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
# sent and, on its second line, the epoch it was sent at. The tool call never
# waits for the beat (kb-hook-lib.sh hook_beat_detached). Same fail-open contract as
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
# forwarded to `kb-beat.sh <harness> tool start` when sent)
set -u
export KB_BEAT_PID="$PPID" # the harness, not this script (see kb-beat.sh)
_us="${EPOCHREALTIME:-}" _us="${_us/[.,]/}"
export KB_BEAT_AT_MS="${KB_BEAT_AT_MS:-${_us:0:13}}" # omp sets its own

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

HOOK_DIR="${BASH_SOURCE[0]%/*}"
[ "$HOOK_DIR" != "${BASH_SOURCE[0]}" ] || HOOK_DIR=.
. "$HOOK_DIR/kb-hook-lib.sh" 2>/dev/null || exit 0
BEAT_SH="$HOOK_DIR/kb-beat.sh"

harness="${1:-claude}"

hook_tool_input || exit 0
tool="$in_tool"
[ -n "$in_sid" ] || exit 0
[ -n "$tool" ] || exit 0
[ -z "$in_agent" ] || exit 0

# GLANCE2: a pending question / plan approval is a block carrying its request.
if [ "$harness" = "claude" ]; then
  case "$tool" in
    AskUserQuestion | ExitPlanMode)
      content=1
      [ "${KB_BEAT_CONTENT:-}" != "0" ] || content=0
      beat_in="$(printf '%s' "$in_payload" | jq -c --argjson content "$content" '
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
            kb_call: (.tool_name + ":-"), kb_request: $r }
        | with_entries(select(.value != null))' 2>/dev/null)" || beat_in=""
      [ -z "$beat_in" ] || printf '%s' "$beat_in" | "$BEAT_SH" "$harness" blocked
      exit 0
      ;;
  esac
fi

marker_dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
[ -d "$marker_dir" ] || mkdir -p "$marker_dir" 2>/dev/null || exit 0
marker="$marker_dir/beat-tool-$(hook_sid_key "$in_sid")"
now="${EPOCHSECONDS:-$(date +%s)}"
[ -n "$now" ] || exit 0

if [ -f "$marker" ]; then
  last=""
  last_at=""
  { IFS= read -r last; IFS= read -r last_at; } 2>/dev/null <"$marker" || true
  if [ "$last" = "$tool" ] && hook_marker_fresh "$marker" "$last_at" "$now" "$MIN_INTERVAL"; then
    exit 0
  fi
fi

{ printf '%s\n%s\n' "$tool" "$now" >"$marker"; } 2>/dev/null || true
hook_beat_detached "$in_payload" "$BEAT_SH" "$harness" tool start
exit 0
