#!/usr/bin/env bash
# kb-beat-permission.sh -- Claude's PermissionRequest hook, OBSERVE ONLY (GLANCE2).
# It tells the live board WHAT is waiting for the operator: a blocked beat whose
# `detail.request` is {kind: "permission", tool, summary}, where summary is the
# Bash command's first line, else the file tool's path or the address that
# would be opened, else nothing.
#
# The beat also names the call that asks (`kb_call`: the tool and a hash of its
# input, never the input), so that the end of that call can say it was answered.
#
# It never decides. It prints NOTHING to stdout and exits 0 on EVERY path (no
# JSON decision, never exit 2), so Claude Code's own permission dialog is
# unchanged. The beat's own stdout (the KB_BEAT_DRYRUN body) goes to
# ${KB_BEAT_PERMISSION_LOG:-/dev/null}, so even a dry run prints nothing here.
# stderr is silenced for the whole script.
#
# The beat is the same detached, time-bounded curl kb-beat.sh always sends. A
# hung or dead daemon cannot slow the dialog beyond that script's own return.
# Kill switches: KB_BEAT=0, KB_BEAT_HEARTBEAT=0 (shared with the other mid-turn
# beats), no KB_SESSIONS_DIR, no jq. KB_BEAT_CONTENT=0 sends kind + tool only.
#
# Usage: kb-beat-permission.sh   (stdin = the PermissionRequest payload)
set -u
export KB_BEAT_PID="$PPID" # the harness, not this script (see kb-beat.sh)
_us="${EPOCHREALTIME:-}" _us="${_us/[.,]/}"
export KB_BEAT_AT_MS="${_us:0:13}" # when it asked: an answer may overtake this beat
exec 2>/dev/null

case "${KB_BEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
case "${KB_BEAT_HEARTBEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

HOOK_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 0
BEAT_SH="$HOOK_DIR/kb-beat.sh"
[ -r "$BEAT_SH" ] || exit 0

input="$(cat 2>/dev/null)" || input=""
[ -n "$input" ] || exit 0

content=1
[ "${KB_BEAT_CONTENT:-}" != "0" ] || content=0

# Which call asks. The end of the same call says that it was answered.
. "$HOOK_DIR/kb-hook-lib.sh" 2>/dev/null || true
call=""
if command -v hook_call_key >/dev/null 2>&1; then
  call="$(printf '%s' "$input" | hook_call_key)" || call=""
fi

beat_in="$(printf '%s' "$input" | jq -c --argjson content "$content" --arg call "$call" '
  def clean: if type != "string" then ""
    else gsub("[\t\r\n]"; " ") | gsub("[\u0001-\u001f\u007f]"; "") | gsub("\\s+"; " ")
         | sub("^ +"; "") | sub(" +$"; "") end;
  if type != "object" then empty
  elif (.session_id | type) != "string" or .session_id == "" then empty
  elif (.tool_name | type) != "string" or (.tool_name | test("^[A-Za-z0-9_.:-]{1,128}$") | not) then empty
  else
    (.tool_input | if type == "object" then . else {} end) as $ti
    | (if $content == 0 then ""
       elif .tool_name == "Bash" then
         ([ $ti.command | strings | split("\n")[] | clean | select(length > 0) ] | .[0] // "")
       else ($ti.file_path // $ti.notebook_path // $ti.url | clean) end | .[0:120]) as $summary
    # A subagent asks: name it. The main thread has no agent_id (a session
    # started with --agent has agent_type alone, and is not a subagent).
    | (if $content == 0 or ((.agent_id // "") == "") then ""
       else (.agent_type | clean | .[0:64]) end) as $asker
    | { session_id, cwd, model, transcript_path, permission_mode, agent_id,
        hook_event_name: "PermissionRequest", tool_name,
        kb_call: (if $call != "" then $call else null end),
        kb_request: ({kind: "permission", tool: .tool_name}
                     + (if $summary != "" then {summary: $summary} else {} end)
                     + (if $asker != "" then {asked_by: $asker} else {} end)) }
    | with_entries(select(.value != null))
  end' 2>/dev/null)" || beat_in=""
[ -n "$beat_in" ] || exit 0

printf '%s' "$beat_in" | "$BEAT_SH" claude blocked >>"${KB_BEAT_PERMISSION_LOG:-/dev/null}" 2>/dev/null
exit 0
