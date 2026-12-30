#!/usr/bin/env bash
# kb-perm.sh -- Claude's PermissionRequest hook, per-time approval (DISP42).
#
# Asks the kb daemon whether the operator allows THIS ONE tool call. The daemon
# queues a permission card in Needs you; the operator taps Allow once or Deny
# (an optional short message reaches the model). This script polls for that
# decision and prints the decision JSON Claude Code reads.
#
# What was OBSERVED (the spike this is built on):
#   - the native permission dialog shows immediately, IN PARALLEL with this
#     hook, and the human wins the race: the hook is then an orphan, so every
#     poll checks that its parent still lives and the daemon answers `gone`
#     once the request can no longer be answered here;
#   - a bare allow covers ONE call: the allow JSON carries no `updatedInput`
#     and no `updatedPermissions` (nothing is remembered, no "don't ask again");
#   - printing nothing leaves the native dialog; a hook killed by its timeout
#     leaves the dialog open too;
#   - deny plus a message reaches the model.
#
# FAIL OPEN TO THE HUMAN, NEVER TO AN ALLOW. On EVERY path other than a real
# `allow` or `deny` answer this prints NOTHING and exits 0: the kill switch, no
# kb configured, no jq/curl, empty or malformed stdin, an unreachable daemon,
# any non-2xx (404 = the feature is off, 503 = a global pause, 409 = the
# session is hands-off), an unparseable answer, `gone`, the hard deadline, an
# orphaned process. It never exits 2.
#
# INERT BY DEFAULT: the daemon answers 404 unless `[dispatch] enabled` and
# `[dispatch] permission_hook` are both on, and this script prints nothing on a
# 404. Installing the hook changes nothing until the operator turns the key on.
#
# Wire:  POST ${KB_DAEMON_URL:-http://127.0.0.1:4000}/api/dispatch/perm
#          {session_id, tool_name, tool_input, wait_secs}  -> 202 {id}
#          (?asked_by=<name> when a subagent asks; ?call=<tool>:<hash> names
#          the call as the blocked beat does, so both are one question)
#        GET  .../api/dispatch/perm/<id>?session_id=<sid> -> {state, message?}
#          state: pending | allow | deny | gone
#        POST .../api/dispatch/perm/<id>/giveup {session_id} -> {state, message?}
#          sent ONCE when this script leaves without an answer (its deadline,
#          its parent gone, a signal, a poll error): a final poll, so a tap in
#          the last second is not lost, and it closes the request so the card
#          leaves Needs you. A killed script cannot send it; the daemon then
#          closes the request itself a few seconds after `wait_secs`.
#
# Env:
#   KB_PERM=0                kill switch.
#   KB_SESSIONS_DIR          required; the same "kb is set up here" gate the
#                             other hooks use.
#   KB_DAEMON_URL            daemon base URL. Only a loopback URL, or the one
#                             stored in ${XDG_CONFIG_HOME:-~/.config}/kb/daemon-url,
#                             is ever contacted (kb-hook-lib.sh hook_daemon_init):
#                             an `allow` from any other server would approve a
#                             tool call the operator never saw.
#   KB_TERM_DAEMON_URL       the daemon of the terminals, when they have one of
#                             their own: it is asked instead, and only when it is
#                             a loopback URL (hook_term_daemon_init). Its token:
#                             KB_TERM_TOKEN_FILE.
#   KB_PERM_WAIT_SECS        hard deadline of the whole wait (default 120,
#                             clamped to 5..300). hooks.json gives this hook
#                             130 s; raise both together.
#   KB_PERM_POLL_SECS        seconds between polls (default 1, clamped 1..5) for
#                             the first 15 seconds, then every 2 seconds (or this
#                             value when it is longer).
#
# Every JSON body is built by jq from stdin; no argument is ever placed on a
# command line or evaluated. There is no eval anywhere in this file. The token
# reaches curl through a pipe (hook_curl), never on its command line.
#
# Usage: kb-perm.sh   (stdin = the PermissionRequest payload)
set -u
exec 2>/dev/null

case "${KB_PERM:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0
command -v curl >/dev/null 2>&1 || exit 0

id=""
orphan=0
# A signal (Claude's own timeout, a shutdown) is a way of leaving too: tell
# the daemon, print nothing, exit 0.
on_signal() {
  orphan=1
  [ -z "$id" ] || giveup
  exit 0
}
trap on_signal TERM INT HUP

input="$(cat 2>/dev/null)" || input=""
[ -n "$input" ] || exit 0

wait_secs="${KB_PERM_WAIT_SECS:-120}"
[[ "$wait_secs" =~ ^[0-9]{1,6}$ ]] || wait_secs=120
[ "$wait_secs" -ge 5 ] || wait_secs=5
[ "$wait_secs" -le 300 ] || wait_secs=300

# One body, built from stdin only. String values are cut at 4000 characters so
# a huge Write cannot push the request over the daemon's body cap; the command,
# which the operator decides on, at 16000. A value that was cut ends in the
# daemon's own mark, so the card says that there is more.
body="$(printf '%s' "$input" | jq -c --argjson wait "$wait_secs" '
  def w($n): if type == "object" then map_values(w($n))
         elif type == "array" then map(w($n))
         elif type == "string" and length > $n then .[0:$n] + "...[truncated]"
         else . end;
  def capped: . as $t | w(4000)
         | if type == "object" and ($t.command | type) == "string"
           then .command = ($t.command | w(16000)) else . end;
  if type != "object" then empty
  elif (.session_id | type) != "string" or .session_id == "" then empty
  elif (.tool_name | type) != "string" or .tool_name == "" then empty
  else {session_id, tool_name, tool_input: ((.tool_input // {}) | capped), wait_secs: $wait} end' 2>/dev/null)" || body=""
[ -n "$body" ] || exit 0

sid="$(printf '%s' "$body" | jq -r '.session_id' 2>/dev/null)" || sid=""
[[ "$sid" =~ ^[A-Za-z0-9._-]{1,128}$ ]] || exit 0

poll_secs="${KB_PERM_POLL_SECS:-1}"
[[ "$poll_secs" =~ ^[0-9]$ ]] || poll_secs=1
[ "$poll_secs" -ge 1 ] || poll_secs=1
[ "$poll_secs" -le 5 ] || poll_secs=5

# Without the shared library there is no rule for the daemon URL and no safe
# way to send the token: the native dialog decides.
hook_dir="${BASH_SOURCE[0]%/*}"
[ "$hook_dir" != "${BASH_SOURCE[0]}" ] || hook_dir=.
. "$hook_dir/kb-hook-lib.sh" 2>/dev/null || exit 0
hook_term_daemon_init
[ -n "$hook_daemon_trusted" ] || exit 0
base="$hook_daemon/api/dispatch/perm"

export NO_PROXY="127.0.0.1,localhost${NO_PROXY:+,$NO_PROXY}"
export no_proxy="127.0.0.1,localhost${no_proxy:+,$no_proxy}"
unset HTTP_PROXY HTTPS_PROXY http_proxy https_proxy ALL_PROXY all_proxy

start="${EPOCHSECONDS:-}"
[ -n "$start" ] || start="$(date +%s)" || exit 0
[[ "$start" =~ ^[0-9]+$ ]] || exit 0
deadline=$((start + wait_secs))
parent="$PPID"

# remaining: sets LEFT to the seconds before the deadline (0 when past)
LEFT=0
remaining() {
  local now="${EPOCHSECONDS:-}"
  LEFT=0
  [ -n "$now" ] || now="$(date +%s)" || return 0
  [[ "$now" =~ ^[0-9]+$ ]] || return 0
  [ "$now" -ge "$deadline" ] || LEFT=$((deadline - now))
}

# call <method> <url> [stdin-body-flag]: sets CODE and RESP. A transport
# failure leaves CODE empty. The body sent is $PAYLOAD. The deadline bounds
# every call except the final one ($FINAL=1: the giveup, capped at 3 s).
CODE=""
RESP=""
PAYLOAD="$body"
FINAL=0
call() {
  local method="$1" url="$2" withbody="${3:-}" maxt out
  maxt=3
  if [ "$FINAL" != 1 ]; then
    remaining
    [ "$LEFT" -gt 0 ] || { CODE=""; RESP=""; return 1; }
    [ "$LEFT" -ge "$maxt" ] || maxt="$LEFT"
  fi
  local -a args=(-s --max-time "$maxt" --connect-timeout 1 -w '\n%{http_code}' -X "$method")
  if [ -n "$withbody" ]; then
    args+=(-H "Content-Type: application/json" --data-binary @-)
    out="$(printf '%s' "$PAYLOAD" | hook_curl "${args[@]}" "$url" 2>/dev/null)" || { CODE=""; RESP=""; return 1; }
  else
    out="$(hook_curl "${args[@]}" "$url" 2>/dev/null </dev/null)" || { CODE=""; RESP=""; return 1; }
  fi
  CODE="${out##*$'\n'}"
  RESP="${out%$'\n'*}"
  [ "$out" != "$CODE" ] || RESP=""
  [[ "$CODE" =~ ^[0-9]{3}$ ]] || { CODE=""; return 1; }
  return 0
}

# A subagent asks: the card names it. It rides the query, not the body: an
# older daemon refuses an unknown body field but ignores a query, so the card
# still appears there.
asker="$(printf '%s' "$input" | jq -r '
  if ((.agent_id // "") == "") or ((.agent_type | type) != "string") then ""
  else .agent_type | .[0:64] | @uri end' 2>/dev/null)" || asker=""

call_key="$(printf '%s' "$input" | hook_call_key)" || call_key=""
query="${asker:+&asked_by=$asker}${call_key:+&call=$call_key}"

call POST "$base${query:+?${query#&}}" body || exit 0
[ "$CODE" = "202" ] || exit 0
rid="$(printf '%s' "$RESP" | jq -r '.id // empty' 2>/dev/null)" || rid=""
[[ "$rid" =~ ^d-[0-9]{1,18}$ ]] || exit 0

emit_allow() {
  jq -nc '{hookSpecificOutput:{hookEventName:"PermissionRequest",decision:{behavior:"allow"}}}'
}
emit_deny() {
  jq -nc --arg m "$1" '{hookSpecificOutput:{hookEventName:"PermissionRequest",decision:({behavior:"deny"} + (if $m == "" then {} else {message:$m} end))}}'
}

# answer_of <reply>: sets STATE to the reply's state ('' for anything but the
# four words the daemon sends) and prints the decision when it is allow or
# deny. Returns 0 when something was printed.
STATE=""
answer_of() {
  local reply msg=""
  # Line 1 = the state, the rest = the message.
  reply="$(printf '%s' "$1" | jq -r '
    (.state | if . == "pending" or . == "allow" or . == "deny" or . == "gone" then . else "" end),
    (.message // "" | tostring)' 2>/dev/null)" || reply=""
  STATE="${reply%%$'\n'*}"
  case "$STATE" in
    allow)
      emit_allow
      return 0
      ;;
    deny)
      [ "$reply" = "$STATE" ] || msg="${reply#*$'\n'}"
      emit_deny "$msg"
      return 0
      ;;
  esac
  return 1
}

# giveup: the one final call when leaving without an answer. It is a last
# poll (a decision in the last second comes back, and is printed unless this
# process is an orphan) and it closes the request daemon-side.
gave_up=0
giveup() {
  [ "$gave_up" = 0 ] || return 0
  gave_up=1
  PAYLOAD="$(jq -cn --arg s "$sid" '{session_id: $s}' 2>/dev/null)" || return 0
  FINAL=1
  call POST "$base/$id/giveup" body || return 0
  [ "$CODE" = "200" ] || return 0
  [ "$orphan" = 0 ] || return 0
  answer_of "$RESP" || true
  return 0
}

# From here on, leaving without an answer tells the daemon (giveup).
id="$rid"

while :; do
  # An orphaned hook (Claude moved on, the human answered at the dialog) ends.
  if ! kill -0 "$parent" 2>/dev/null; then
    orphan=1
    giveup
    exit 0
  fi
  remaining
  if [ "$LEFT" -le 0 ]; then
    giveup
    exit 0
  fi
  if ! call GET "$base/$id?session_id=$sid" || [ "$CODE" != "200" ]; then
    giveup
    exit 0
  fi
  if answer_of "$RESP"; then exit 0; fi
  case "$STATE" in
    pending) ;;
    gone) exit 0 ;;
    *)
      giveup
      exit 0
      ;;
  esac
  remaining
  if [ "$LEFT" -le 0 ]; then
    giveup
    exit 0
  fi
  pause="$poll_secs"
  [ $((wait_secs - LEFT)) -lt 15 ] || [ "$pause" -ge 2 ] || pause=2
  [ "$LEFT" -ge "$pause" ] || pause="$LEFT"
  # In the background, so that a signal is answered at once and not after the
  # pause. Its output is closed: the harness reads this hook's until it ends.
  sleep "$pause" </dev/null >/dev/null &
  wait "$!"
done
