#!/usr/bin/env bash
# kb-capture-throttle — LF-3a / D2: a min-interval gate in front of
# kb-capture.sh, registered under PostToolUse (and PreCompact) so a
# long-running session gets a FRESH capture every few minutes instead of
# only at Stop — the universal floor that makes the staleness badge (R9b)
# and the M3/Tier-0 presence chip honest at minutes-granularity, in prod,
# through the normal scrubbed capture pipeline (memo R9/LF-1 Tier 0).
#
# Opt-in, DEFAULT OFF (D2, week-1 caution): gated on KB_CAPTURE_LIVE=1 —
# hooks.json ALWAYS registers this entry (mirrors kb-capture.sh's own
# KB_SESSIONS_DIR gate: the script decides whether to act, not the hook
# registration), so enabling live capture is a settings/env flip, never a
# code or hooks.json change.
#
# PostToolUse and Stop carry the SAME payload shape (session_id,
# transcript_path, cwd on stdin) — this script reads it exactly like
# kb-capture.sh does. PreCompact fires once, right before Claude Code
# rewrites the transcript for compaction: it is the ONE moment a
# pre-compaction tail would otherwise be lost forever, so it rides the
# SAME gate + interval logic (a fresh capture right before compaction is
# always worth taking, same cost model as any other throttled fire).
#
# CAPFIX: the mid-turn capture (PostToolUse / PreCompact) is spawned DETACHED
# (`kb-capture.sh --worker --nowait`, own session, stdio to /dev/null) and this
# hook returns at once, so a slow capture is never killed by the harness'
# 20 s hook deadline. Single-flight per transcript: the worker takes the
# per-transcript capture lock without waiting, so a trigger that finds a capture
# already running exits. Any outcome (marker `capture-state-<sid>`, written by
# the worker and by Stop) holds the next trigger back for the min interval, so a
# failing kb is retried every interval, not on every tool call. That marker is
# read first: inside the interval no capture file is looked for or opened. (A
# capture file deleted by hand is therefore written again only at the next
# interval.) Without a marker the capture file's own mtime is the clock.
#
# kb-capture.sh keeps its Stop contract: this is a thin gate
# in FRONT of it, using the identical envelope + one-file-per-sid reuse
# contract (#11 multi-capture) — every read (list/why/recollect/…) already
# newest-capture-scopes, so a mid-run capture is invisible to any existing
# consumer except by making it MORE current.
#
# `--blocked` (argv 1; kb-beat.sh passes it for a Claude blocked beat that
# passed its notification filter): keep every gate above, SKIP the interval
# check so a pending question/permission text reaches the newest capture, and
# debounce instead with a per-session marker file (default 20 s,
# KB_CAPTURE_BLOCKED_DEBOUNCE_SECS). A marker write failure fails open.
set -u

blocked=0
[ "${1:-}" = "--blocked" ] && blocked=1

case "${KB_CAPTURE_LIVE:-}" in
  1 | true | TRUE | yes | YES) ;;
  *) exit 0 ;;
esac

[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

MIN_INTERVAL="${KB_CAPTURE_MIN_INTERVAL_SECS:-240}"

HOOK_DIR="${BASH_SOURCE[0]%/*}"
[ "$HOOK_DIR" != "${BASH_SOURCE[0]}" ] || HOOK_DIR=.
CAPTURE_SH="$HOOK_DIR/kb-capture.sh"

# ONE jq, reading the hook's stdin itself: line 1 = the session id, line 2 = the
# three fields kb-capture.sh reads. The rest of a PostToolUse payload is a whole
# tool result, which nothing here needs.
fields="$(jq -r 'if type != "object" then empty else
    (.session_id // "" | tostring | gsub("\n"; "")),
    ({session_id, transcript_path, cwd} | tojson)
  end' 2>/dev/null)" || true
[ -n "$fields" ] || exit 0
raw_sid="${fields%%$'\n'*}"
input="${fields#*$'\n'}"

spawn_capture() {
  if command -v hook_detach_run >/dev/null 2>&1; then
    hook_detach_run "$input" "$CAPTURE_SH" --worker --nowait
  else
    printf '%s' "$input" | "$CAPTURE_SH" --worker --nowait
  fi
}

# Resolve the session's existing capture. The file-name key is the ONE shared
# `hook_sid_key` (v0.45 N4): `kb sessions capture` (Rust `sanitize_sid`) names
# its file with the identical algorithm, pinned by a golden table on both
# sides - the interval check must compare against the exact file the capture
# would rewrite. The standalone copy (no lib beside this script) carries an
# inline copy of the same function.
. "$HOOK_DIR/kb-hook-lib.sh" 2>/dev/null || {
  hook_sid_key() {
    local raw="$1" safe h
    safe="$(printf '%s' "$raw" | tr -c 'a-zA-Z0-9' '-')"
    if [ -n "$raw" ] && [ "$safe" = "$raw" ] && [ "${#raw}" -le 80 ]; then
      printf '%s' "$raw"
      return 0
    fi
    if command -v sha256sum >/dev/null 2>&1; then
      h="$(printf '%s' "$raw" | sha256sum | cut -c1-16)"
    elif command -v shasum >/dev/null 2>&1; then
      h="$(printf '%s' "$raw" | shasum -a 256 | cut -c1-16)"
    else
      h="$(printf '%s' "$raw" | cksum | tr ' ' '-')"
    fi
    safe="$(printf '%s' "$safe" | cut -c1-48)"
    printf '%s-%s' "${safe:-session}" "$h"
  }
  hook_sid_key_lossy() { printf '%s' "$1" | tr -c 'a-zA-Z0-9' '-' | cut -c1-80; }
}

# No session id at all — nothing to throttle against; let kb-capture.sh
# make its own (identical) determination from the transcript.
if [ -z "$raw_sid" ]; then
  spawn_capture
  exit 0
fi

sid="$(hook_sid_key "$raw_sid")"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
now="${EPOCHSECONDS:-$(date +%s)}"

# The sessionId JSON literal embedded in a capture's head ('' when none).
# Depends on the envelope keeping transcript quotes unescaped inside the <pre>;
# pinned by sessions_capture::capture_envelope_keeps_session_id_json_literal_unescaped_in_head.
file_sid_literal() {
  head -c 262144 "$1" 2>/dev/null \
    | grep -o -m1 '"sessionId": *"\([^"\\]\|\\.\)*"' \
    | head -1 | sed 's/^"sessionId": *//'
}

if [ "$blocked" -eq 1 ]; then
  debounce="${KB_CAPTURE_BLOCKED_DEBOUNCE_SECS:-20}"
  case "$debounce" in '' | *[!0-9]*) debounce=20 ;; esac
  bmarker="$cache/capture-blocked-$sid"
  if [ -f "$bmarker" ]; then
    bm="$(stat -c %Y "$bmarker" 2>/dev/null || stat -f %m "$bmarker" 2>/dev/null || echo 0)"
    [ $((now - bm)) -ge "$debounce" ] || exit 0
  fi
  if mkdir -p "$cache" 2>/dev/null; then
    : >"$bmarker" 2>/dev/null || true
  fi
  printf '%s' "$input" | "$CAPTURE_SH"
  exit 0
fi

# CAPFIX: whatever its outcome, a capture is not repeated inside the interval.
cstate="$cache/capture-state-$sid"
if [ -r "$cstate" ]; then
  cs=""
  ca=""
  while IFS= read -r line; do
    case "$line" in
      state=*) cs="${line#state=}" ;;
      at=*) ca="${line#at=}" ;;
    esac
  done 2>/dev/null <"$cstate"
  case "$ca" in '' | *[!0-9]*) ca="" ;; esac
  case "$cs" in
    ok | refused | failed) [ -n "$ca" ] && [ $((now - ca)) -lt "$MIN_INTERVAL" ] && exit 0 ;;
  esac
fi

raw_lit="$(printf '%s' "$raw_sid" | jq -Rs . 2>/dev/null)"
out=""
# Current name: `session-<16-char ts>-<key>.html`, take the newest whose
# embedded id (when it has one) is this session's - a pre-v0.45 lossy name was
# shared by distinct ids, so a name match alone must not adopt a stranger's file.
for f in "$KB_SESSIONS_DIR"/session-????????T??????Z-"$sid.html"; do
  [ -f "$f" ] || continue
  lit="$(file_sid_literal "$f")"
  if [ -z "$lit" ] || [ "$lit" = "$raw_lit" ]; then out="$f"; fi
done

# MIGRATION: a capture written under the pre-v0.45 lossy name still throttles
# its own session, but ONLY when the file's embedded id equals this raw id.
if [ -z "$out" ]; then
  lossy="$(hook_sid_key_lossy "$raw_sid")"
  if [ "$lossy" != "$sid" ]; then
    for f in "$KB_SESSIONS_DIR"/session-????????T??????Z-"$lossy.html" \
             "$KB_SESSIONS_DIR"/session-????????T??????Z-"$lossy-.html"; do
      [ -f "$f" ] || continue
      [ "$(file_sid_literal "$f")" = "$raw_lit" ] && out="$f"
    done
  fi
fi

if [ -z "$out" ]; then
  # First capture for this session - nothing to throttle against, fire.
  spawn_capture
  exit 0
fi

mtime="$(stat -c %Y "$out" 2>/dev/null || stat -f %m "$out" 2>/dev/null || echo 0)"
age=$((now - mtime))

if [ "$age" -ge "$MIN_INTERVAL" ]; then
  spawn_capture
fi
# else: too soon since the last capture — skip silently, exit 0.
exit 0
