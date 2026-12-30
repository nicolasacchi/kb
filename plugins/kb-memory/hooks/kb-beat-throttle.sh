#!/usr/bin/env bash
# kb-beat-throttle.sh — a min-interval gate in front of kb-beat.sh's
# `tool` event, registered under PostToolUse. Design §11 names this
# exact mitigation: "Beat volume. Per-tool beats would be hundreds per
# session. Beat on turn boundaries and lifecycle only, with a throttled
# mid-turn heartbeat reusing kb-capture-throttle.sh's pattern."
#
# Why a heartbeat at all, rather than omitting PostToolUse entirely: the
# design's own worked example (§3) is a 20-minute `cargo build` inside
# ONE turn — no Stop fires until it's done, so without a mid-turn beat
# the daemon's only signal is the `prompt` beat that opened the turn.
# `lease_secs` would then have to be long enough to cover every plausible
# single tool call, which weakens the `stalled?` (45min-silent) signal
# design §3 defines as the honest "still agent's turn, silence is not
# evidence otherwise" label. A periodic heartbeat keeps the lease fresh
# without per-tool volume.
#
# Unlike kb-capture-throttle.sh (which stats the session's own capture
# HTML file), there is no artifact to check the mtime of here, so the
# gate is a per-session marker file holding the epoch of the last beat (a
# marker without one is dated by its mtime). Same fail-open
# contract as kb-beat.sh: every failure path degrades to "skip silently,
# exit 0" — this script only decides WHETHER to invoke kb-beat.sh, then
# hands it the payload without the tool's result, which no beat reads
# (kb-beat.sh owns all field extraction / body construction / posting).
# A `tool` beat is sent detached (kb-hook-lib.sh hook_beat_detached): the next
# model step does not wait for it. An `unblocked` beat is sent in the
# foreground, because its order of arrival is its meaning.
#
# Default ON (unlike kb-capture-throttle.sh's default-off
# KB_CAPTURE_LIVE gate) — a beat is a few-hundred-byte fire-and-forget
# POST, not a multi-MB transcript re-serialize + reindex, so the cost
# profile that justified capture's opt-in default doesn't apply here.
# Two independent kill switches: KB_BEAT=0 (kills every beat, matching
# kb-beat.sh) and KB_BEAT_HEARTBEAT=0 (kills only this mid-turn
# heartbeat, keeping lifecycle beats).
#
# Blocked-on-you resolution. No harness here says "permission granted", so the
# end of the call that asked says it, with an `unblocked` lifecycle beat. It
# bypasses the interval gate and the KB_BEAT_HEARTBEAT=0 switch (it is not a
# heartbeat). kb-beat.sh keeps the open questions in beat-blocked-<sid>.
#   claude       PostToolUse and PostToolUseFailure end the question of the SAME
#                agent and call (kb-hook-lib.sh hook_asks): another call that ran
#                beside it ends nothing. `close` as second argument is for the
#                events that only end questions and are never a heartbeat:
#                PostToolBatch and SubagentStop (all of that agent, so also a
#                refused call, which has no end of its own) and ElicitationResult
#                (the MCP form).
#   codex, grok  the FIRST PostToolUse of the agent that asked.
#
# Usage: kb-beat-throttle.sh <harness> [close]   (stdin = the hook payload,
# forwarded to `kb-beat.sh <harness> tool` when not throttled)
set -u
export KB_BEAT_PID="$PPID" # the harness, not this script (see kb-beat.sh)
_us="${EPOCHREALTIME:-}" _us="${_us/[.,]/}"
export KB_BEAT_AT_MS="${KB_BEAT_AT_MS:-${_us:0:13}}" # omp sets its own

case "${KB_BEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

MIN_INTERVAL="${KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS:-180}"
case "$MIN_INTERVAL" in '' | *[!0-9]*) MIN_INTERVAL=180 ;; esac

HOOK_DIR="${BASH_SOURCE[0]%/*}"
[ "$HOOK_DIR" != "${BASH_SOURCE[0]}" ] || HOOK_DIR=.
. "$HOOK_DIR/kb-hook-lib.sh" 2>/dev/null || {
  # No shared lib => no unified session key: fail open (no heartbeat).
  exit 0
}
BEAT_SH="$HOOK_DIR/kb-beat.sh"

harness="${1:-claude}"
marker_dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"

if [ "${2:-}" = close ]; then
  # Runs after every batch of tools, nearly always with nothing to end, and the
  # payload holds every result. The session id is in its first bytes, so builtins
  # alone find out that no question is open.
  head=""
  LC_ALL=C IFS= read -r -d '' -N 4096 head 2>/dev/null || true
  if [[ "$head" =~ \"session_id\"[[:space:]]*:[[:space:]]*\"([A-Za-z0-9-]+)\" ]]; then
    [ -e "$marker_dir/beat-blocked-$(hook_sid_key "${BASH_REMATCH[1]}")" ] || exit 0
  fi
  hook_tool_input < <(printf '%s' "$head"; cat) || exit 0
  [ -n "$in_sid" ] || exit 0
else
  hook_tool_input || exit 0
fi

[ -n "$in_sid" ] || {
  # No session id to throttle against — let kb-beat.sh make its own
  # (identical) determination rather than silently drop the beat.
  hook_beat_detached "$in_payload" "$BEAT_SH" "$harness" tool
  exit 0
}

[ -d "$marker_dir" ] || mkdir -p "$marker_dir" 2>/dev/null || exit 0
now="${EPOCHSECONDS:-$(date +%s)}"
[ -n "$now" ] || exit 0
safe_sid="$(hook_sid_key "$in_sid")"
marker="$marker_dir/beat-heartbeat-$safe_sid"
stamp() { { printf '%s\n' "$now" >"$marker"; } 2>/dev/null || true; }

# Upgrade compatibility: a heartbeat marker written under the pre-v0.45 lossy
# name still throttles (its mtime is read), so no extra beat fires after the
# upgrade. The new marker is always written under the unified key.
gate="$marker"
if [ ! -f "$marker" ]; then
  legacy="$marker_dir/beat-heartbeat-$(hook_sid_key_lossy "$in_sid")"
  [ "$legacy" != "$marker" ] && [ -f "$legacy" ] && gate="$legacy"
fi

# kb-beat.sh writes the blocked marker under the id it resolved; for codex that
# is the rollout's session_meta.payload.id, which may differ from the hook
# payload's own session_id. Resolve it the same way here.
blocked_key="$safe_sid"
if [ "$harness" = "codex" ] && [ -n "$in_tpath" ] && [ -f "$in_tpath" ]; then
  _meta_line=""
  IFS= read -r _meta_line 2>/dev/null <"$in_tpath" || true
  _meta_id="$(printf '%s' "$_meta_line" \
    | jq -r 'select(.type == "session_meta") | .payload.id // empty' 2>/dev/null)"
  [ -z "$_meta_id" ] || blocked_key="$(hook_sid_key "$_meta_id")"
fi
blocked_marker="$marker_dir/beat-blocked-$blocked_key"
# unblock [payload] - in the foreground: its order of arrival is its meaning.
unblock() {
  printf '%s' "${1:-$in_payload}" | "$BEAT_SH" "$harness" unblocked
}
if [ "$harness" = "claude" ]; then
  # A person cut this call of the main thread off: the turn is over, and its own
  # end (Interrupt) says so, questions included. That runs beside this hook, and
  # an `unblocked` or a heartbeat that lands after it would say that the agent works.
  [ -z "$in_interrupt" ] || [ -n "$in_agent" ] || exit 0
  if [ -f "$blocked_marker" ]; then
    ended=1
    case "${2:-}:$in_hook" in
      close:ElicitationResult) hook_asks "$blocked_marker" form || ended=0 ;;
      close:*)
        # A subagent that has no name must not end what the main thread asks.
        if [ "$in_hook" = SubagentStop ] && [ -z "$in_agent" ]; then ended=0
        else hook_asks "$blocked_marker" agent "$in_agent" || ended=0; fi
        ;;
      *) hook_asks "$blocked_marker" call "$in_agent" "$(printf '%s' "$in_payload" | hook_call_key)" || ended=0 ;;
    esac
    if [ "$ended" = 1 ]; then
      over="$(printf '%s' "$in_payload" | jq -c --arg scope "$ASK_SCOPE" --arg agent "$ASK_AGENT" --arg call "$ASK_CALL" \
        '{session_id, cwd, model, agent_id: $agent, kb_scope: $scope, kb_call: $call}' 2>/dev/null)" || over=""
      [ -z "$over" ] || unblock "$over"
      if [ "${2:-}" != close ]; then
        stamp
        gate="$marker"
      fi
    fi
  fi
  [ "${2:-}" != close ] || exit 0
  [ -z "$in_interrupt" ] || exit 0
elif hook_inferred_unblock "$harness" && [ -f "$blocked_marker" ]; then
  marker_agent=""
  IFS= read -r marker_agent 2>/dev/null <"$blocked_marker" || true
  if [ "$marker_agent" = "$in_agent" ]; then
    rm -f "$blocked_marker" 2>/dev/null
    unblock
    stamp
    gate="$marker"
  fi
fi

# OL PRES2 (generalised by PRES4 to every harness `hook_write_tool` names) —
# a write-tool call (Claude Edit/Write/MultiEdit/NotebookEdit,
# codex apply_patch, omp/opencode edit/write)
# is a file-presence beat, not a heartbeat: it bypasses the min-interval
# gate (and KB_BEAT_HEARTBEAT=0; it runs AFTER the blocked-on-you resolution,
# so an edit by the blocked agent still emits `unblocked` first) and goes straight to kb-beat.sh, so one
# hook process tree serves each edit instead of a second PostToolUse
# group. KB_BEAT_PATHS=0 removes the paths from the beat, so there is
# nothing to report and such a call stays an ordinary throttled tool call.
if [ "${KB_BEAT_PATHS:-}" != "0" ] && hook_write_tool "$harness" "$in_tool"; then
  stamp
  hook_beat_detached "$in_payload" "$BEAT_SH" "$harness" tool
  exit 0
fi

case "${KB_BEAT_HEARTBEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac

if [ -f "$gate" ]; then
  last_at=""
  IFS= read -r last_at 2>/dev/null <"$gate" || true
  hook_marker_fresh "$gate" "$last_at" "$now" "$MIN_INTERVAL" && exit 0
fi

stamp
hook_beat_detached "$in_payload" "$BEAT_SH" "$harness" tool
exit 0
