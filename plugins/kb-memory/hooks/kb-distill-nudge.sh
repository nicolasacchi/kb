#!/usr/bin/env bash
# Stop hook — nudge, not capture: when the finished session ran git commits
# but wrote no kb memory, surface a one-line suggestion to run /kb-distill
# (the episodic→semantic bridge). 9 of the 12 July-2026 kb sessions matched
# exactly that pattern — real work, zero curated facts.
#
# Deterministic and LLM-free: a grep over what was appended to the local
# transcript JSONL since the last Stop (kb-hook-lib.sh hook_scan_new, state in
# distill-scan-<session>), plus
# any Task-tool subagent sidecars (MI-W0.3) — no daemon round-trip, so it
# fires on the very first Stop and with the daemon down. Matches the Bash
# tool's serialized input (`"command":"…git commit`), not prose mentions. A
# marker file caps the nudge at once per session. Every failure path exits
# 0 — a nudge must never block.
#
# MI-W0.3 — suppression is now SUCCESS-aware: a session only suppresses the
# nudge when the transcript shows `kb remember` actually SUCCEEDED (its own
# stdout line, `remembered <12-hex-id>  (<path>)`), not merely that the
# command was invoked. The old command-presence check silently swallowed a
# FAILED remember (daemon down, 400, …) — the fact was lost and the nudge
# never fired again for that session. Deliberate bias: a `kb remember
# --json` success prints no such line, so this can now emit a spurious
# nudge on a session that DID successfully remember via --json —
# acceptable; losing a fact silently was the worse failure mode.
#
# MI-W0.3 — both greps (the git-commit trigger and the success-marker
# suppression) also scan Task-tool subagent sidecar transcripts, which live
# at "$(dirname "$tpath")/<session-id>/subagents/"*.jsonl — a commit (or a
# `kb remember`) made entirely inside a subagent was previously invisible
# to this script (parent-transcript-only grep). No sidecar dir → the file
# list is just the parent transcript, byte-identical to the prior behavior.
# Claude's Stop fires at the end of EVERY assistant turn, not only the last,
# so the systemMessage can land mid-session; the nudge is therefore also
# appended `claude <sid> <epoch>` to the shared distill-pending
# ledger ($XDG_CACHE_HOME/kb/distill-pending, same line grok/omp
# already write). The next SessionStart's kb-wake.sh surfaces and consumes
# it. Deduped by session id, same as queue_distill_pending. Best-effort:
# a ledger failure must not block the nudge, and a nudge must never block.
#
# SLATE2 — a firing nudge posts NOTHING to the slate: the ask lane holds
# questions only, and distill debt is already carried by the pending ledger
# above and `kb sessions list --undistilled`.
#
# Gated like kb-capture.sh on KB_SESSIONS_DIR (no sessions corpus → nothing
# to distill from) and on `kb` being installed (the skill needs it).
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v kb >/dev/null 2>&1 || exit 0

# Shared helpers (hook_sid_key, hook_marker_seen, hook_scan_new).
hook_dir="${0%/*}"
[ "$hook_dir" != "$0" ] || hook_dir=.
. "$hook_dir/kb-hook-lib.sh" 2>/dev/null || {
  # No shared lib => no unified session key: fail open (nothing to do).
  exit 0
}

# ONE jq, reading the hook's stdin itself. The third field only ends the second.
fields="$(jq -r '[.transcript_path, .session_id, ""] | map(. // "" | tostring) | join("\u001f")' 2>/dev/null)" || true
IFS=$'\x1f' read -r -d '' tpath sid _ <<<"$fields" || true
[ -n "$tpath" ] && [ -f "$tpath" ] && [ -n "$sid" ] || exit 0

marker_dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
marker="$marker_dir/distill-nudged-$(hook_sid_key "$sid")"
hook_marker_seen "$marker_dir/distill-nudged-" "$sid" && exit 0

# Parent transcript + any subagent sidecars (the -f test drops the literal
# pattern a glob leaves behind when there are none).
files=("$tpath")
tdir=.
case "$tpath" in */*) tdir="${tpath%/*}" ;; esac
for f in "$tdir/$sid/subagents"/*.jsonl; do
  [ -f "$f" ] && files+=("$f")
done

# Only new lines are read. That is enough: a session is settled by the first
# successful remember (hook_scan_done) or by the first commit without one (the
# marker), so nothing found earlier is ever still open.
scan="$marker_dir/distill-scan-$(hook_sid_key "$sid")"
lines="$(hook_scan_new "$scan" "${files[@]}")" || exit 0
[ -n "$lines" ] || exit 0
if LC_ALL=C grep -qaE 'remembered [0-9a-f]{12}' <<<"$lines"; then
  hook_scan_done "$scan"
  exit 0
fi
# The `([^"\\]|\\.)*` prefix walks escaped quotes/backslashes inside the JSON
# string, so `echo "x" && git commit …` still matches.
LC_ALL=C grep -qaE '"command":"([^"\\]|\\.)*git commit' <<<"$lines" || exit 0

mkdir -p "$marker_dir" 2>/dev/null && : >"$marker" 2>/dev/null
# Shared ledger relay. Marker above already caps this at once per session;
# the grep is the same session-id dedup grok uses if the marker is gone.
ledger="$marker_dir/distill-pending"
if [ -f "$ledger" ] && grep -qF "claude $sid " "$ledger" 2>/dev/null; then
  :
else
  printf 'claude %s %s\n' "$sid" "$(date +%s)" >>"$ledger" 2>/dev/null || true
fi
jq -n --arg sid "$sid" '{systemMessage:
  ("kb: this session has commits but no curated memory — run /kb-distill "
   + $sid + " to keep what was decided/shipped (--dry-run to preview). "
   + "This will be replayed at the next session start.")}' \
  2>/dev/null || exit 0
