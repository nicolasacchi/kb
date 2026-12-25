#!/usr/bin/env bash
# kb-status-tee.sh -- a pass-through wrapper for Claude Code's statusLine
# command that also feeds the daemon's typed `status` beat.
#
#   kb-status-tee.sh -- <your existing statusLine command and args>
#
# What it does, in this order:
#   1. reads the statusLine JSON from stdin ONCE (byte-exact);
#   2. runs the wrapped command with that same stdin, its stdout and stderr
#      going straight through and its exit code returned unchanged -- the
#      visible status line is whatever the wrapped command prints, nothing else;
#   3. then forks ONE detached background job that derives the status object
#      (model, context %, cost, git branch, plan windows) and hands it to
#      `kb-beat.sh <harness> status`, which owns the floor/dedupe marker and the
#      curl. Nothing in step 3 can delay, alter or fail the visible line. A
#      status line is redrawn far more often than it changes, so the job stops
#      after its first jq when a beat was sent within the floor, or when these
#      same values were already looked at within it (a second marker,
#      status-checked-<session>). A changed value is held back only by the floor
#      since the last beat.
#
# No wrapped command: prints nothing, exits 0. KB_BEAT=0, KB_BEAT_STATUS=0, no
# KB_SESSIONS_DIR, no jq/curl, or a daemon that is down: a silent pure
# pass-through (the beat is fire-and-forget).
#
# The field paths are the documented statusLine payload (model.display_name /
# model.id, context_window.used_percentage, cost.total_cost_usd,
# workspace.current_dir / cwd, and for a subscription after its first answer
# rate_limits.five_hour / .seven_day {used_percentage, resets_at}). The
# permission mode is NOT a statusLine field;
# kb-beat.sh sends it from the prompt / turn_end hook input. An absent, null,
# non-numeric or out-of-range field is omitted, never null-, zero- or
# clamp-filled (used_percentage is documented as null early in a session).
#
# The statusLine `session_name` (when present) is forwarded as a top-level
# `title` on the same beat; kb-beat.sh caps it (one line, <=70) and drops it under
# KB_BEAT_CONTENT=0.
#
# Env: KB_STATUS_MIN_INTERVAL_SECS (5), KB_STATUS_REFRESH_SECS (120),
# KB_STATUS_NOW (epoch override, tests) -- read by kb-beat.sh.
set -u

[ "${1:-}" = "--" ] && shift

# Byte-exact stdin (command substitution would strip trailing newlines).
input="$(cat 2>/dev/null; printf x)"
input="${input%x}"

rc=0
if [ "$#" -gt 0 ]; then
  printf '%s' "$input" | "$@"
  rc=$?
fi

# --- status feed: cheap gates only in the foreground. ----------------------
case "${KB_BEAT:-}" in 0 | false | FALSE | no | NO) exit "$rc" ;; esac
[ "${KB_BEAT_STATUS:-}" != "0" ] || exit "$rc"
[ -n "${KB_SESSIONS_DIR:-}" ] || exit "$rc"
command -v jq >/dev/null 2>&1 || exit "$rc"
command -v curl >/dev/null 2>&1 || exit "$rc"
[ -n "$input" ] || exit "$rc"

_tee_dir="${BASH_SOURCE[0]%/*}"
[ "$_tee_dir" != "${BASH_SOURCE[0]}" ] || _tee_dir=.
[ -x "$_tee_dir/kb-beat.sh" ] || exit "$rc"

(
  # Fail open on every step: this job may never touch the caller's stdio.
  if [ -r "$_tee_dir/kb-hook-lib.sh" ]; then . "$_tee_dir/kb-hook-lib.sh" 2>/dev/null || true; fi
  # Three outputs: the derived object, the session id, the cwd (last: only it
  # could hold a newline). Rounded as the beat rounds, so that a change too
  # small to be sent does not count as one.
  content=1
  [ "${KB_BEAT_CONTENT:-}" != "0" ] || content=0
  lines="$(printf '%s' "$input" | jq -r --argjson content "$content" '
    def num: if type == "number" then . else null end;
    def pct: num | if . != null and . >= 0 and . <= 100 then round else null end;
    def usd: num | if . != null and . >= 0 then ((. * 100 | round) / 100) else null end;
    def str: if type == "string" and . != "" then . else null end;
    # 100 only when all of it is used: 99.6 is not.
    def win: if type != "object" then null
      else (.used_percentage | num) as $u | (.resets_at | num) as $r
        | if $u != null and $r != null and $u >= 0 and $u <= 100
          then {used_pct: (if $u == 100 then 100 else ([$u | round, 99] | min) end), resets_at: ($r | floor)}
          else null end end;
    def get(f): try f catch null;
    { session_id: get(.session_id | str),
      title: (if $content == 1 then get(.session_name | str) else null end),
      cwd: get((.workspace.current_dir // .cwd) | str),
      status: ({ model: get((.model | if type == "object" then (.display_name // .id) else . end) | str),
                 context_pct: get(.context_window.used_percentage | pct),
                 cost_usd: get(.cost.total_cost_usd | usd),
                 rate_limits: get(.rate_limits
                   | {five_hour: (.five_hour | win), seven_day: (.seven_day | win)}
                   | with_entries(select(.value != null))
                   | if length > 0 then . else null end) }
               | with_entries(select(.value != null))) }
    | select(.session_id != null)
    | tojson, .session_id, (.cwd // "")' 2>/dev/null)" || exit 0
  [ -n "$lines" ] || exit 0
  derived="${lines%%$'\n'*}"
  rest="${lines#*$'\n'}"
  sid="${rest%%$'\n'*}"
  cwd=""
  [ "$rest" = "$sid" ] || cwd="${rest#*$'\n'}"

  # Cheap pre-gate: a send inside the floor is held anyway (kb-beat.sh decides
  # for real), so skip the git + jq work while the marker is fresh.
  min="${KB_STATUS_MIN_INTERVAL_SECS:-5}"
  case "$min" in '' | *[!0-9]*) min=5 ;; esac
  if command -v hook_sid_key >/dev/null 2>&1; then
    now="${KB_STATUS_NOW:-${EPOCHSECONDS:-$(date +%s 2>/dev/null)}}"
    within_floor() { # <epoch> - exit 0 when it is less than the floor ago
      case "$1:$now" in *[!0-9:]* | :* | *:) return 1 ;; esac
      [ $((now - $1)) -ge 0 ] && [ $((now - $1)) -lt "$min" ]
    }
    cache="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
    key="$(hook_sid_key "$sid")"
    sent_at=""
    [ -r "$cache/status-$key" ] && { IFS= read -r sent_at <"$cache/status-$key"; }
    if within_floor "$sent_at"; then exit 0; fi
    checked_at=""
    checked=""
    [ -r "$cache/status-checked-$key" ] \
      && { IFS= read -r checked_at; IFS= read -r checked; } <"$cache/status-checked-$key"
    if [ "$checked" = "$derived" ] && within_floor "$checked_at"; then exit 0; fi
    [ -d "$cache" ] || mkdir -p "$cache"
    printf '%s\n%s\n' "$now" "$derived" >"$cache/status-checked-$key"
  fi

  branch=""
  if [ -n "$cwd" ] && command -v git >/dev/null 2>&1; then
    if command -v timeout >/dev/null 2>&1; then
      branch="$(timeout 1 git -C "$cwd" branch --show-current 2>/dev/null)" || branch=""
    else
      branch="$(git -C "$cwd" branch --show-current 2>/dev/null)" || branch=""
    fi
  fi
  payload="$(printf '%s' "$derived" | jq -c --arg br "$branch" \
    '.status += (if $br != "" then {branch: $br} else {} end)
     | select((.status | length) > 0 or (.title | type) == "string")' 2>/dev/null)" || exit 0
  [ -n "$payload" ] || exit 0
  printf '%s' "$payload" | "$_tee_dir/kb-beat.sh" claude status
) </dev/null >/dev/null 2>&1 &
disown 2>/dev/null || true

exit "$rc"
