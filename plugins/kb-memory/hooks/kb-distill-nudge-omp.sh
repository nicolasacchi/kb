#!/usr/bin/env bash
# kb-distill-nudge-omp — the Oh My Pi twin of kb-distill-nudge.sh /
# kb-distill-nudge-codex.sh: when the session ran
# `git commit` but `kb remember` never SUCCEEDED, surface a one-line
# suggestion to distill the session into durable memory.
#
# Deterministic and LLM-free: a grep over the omp session JSONL named by
# .session_file, no daemon round-trip. In hook mode only what was appended since
# the last stop is read (kb-hook-lib.sh hook_scan_new). An omp assistant toolCall block carries
# its shell command as plain text inside .arguments.command, so this selects
# bash toolCalls via jq (from the few lines that name `git commit` at all) and
# greps those commands for `git commit`; the
# `remembered <12-hex-id>` success marker is plain text either way. The kb_remember
# tool prints JSON instead, so its result counts too (HOOK_SAVED_RE).
#
# Output channel differs from Claude/codex: omp session_stop stdout reaches
# nobody, so the CALLER (plugins/kb-memory/hooks/kb-omp.ts) shows this
# script's stdout via ctx.ui.notify. Independently of that, a hit appends
# `omp <sid> <epoch>` to the shared $XDG_CACHE_HOME/kb/distill-pending ledger,
# so the next interactive session's wake (any harness) surfaces it too —
# same relay grok uses for its headless sessions.
# SLATE2 — a firing nudge posts NOTHING to the slate: the ask lane holds
# questions only, and distill debt is already carried by the pending ledger
# above and `kb sessions list --undistilled`.
#
# In hook mode the reminder comes back (kb-hook-lib.sh hook_keep_run): the first
# one is at once after a commit with no save; later ones need a commit after the
# last reminder or save and KB_KEEP_EVERY_HOURS (default 20) since it.
# KB_KEEP_EVERY_HOURS=0 keeps it at once per session, as does a copy without the
# lib. A line on stdout is one reminder: the caller follows it.
#
# Modes:
#   hook mode : stdin carries {session_file, session_id, cwd}   (from kb-omp.ts)
#   CLI mode  : kb-distill-nudge-omp.sh <session.jsonl>         (backfill/tests;
#               sid read from the file's own session header; always reads the
#               whole file)
set -u

# Shared helpers; a standalone copy without the lib runs without them.
hook_dir="${0%/*}"
[ "$hook_dir" != "$0" ] || hook_dir=.
. "$hook_dir/kb-hook-lib.sh" 2>/dev/null || true
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

marker_dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
ledger="$marker_dir/distill-pending"

KEEP_TEXT="${HOOK_KEEP_TEXT:-kb: commits were made since the last saved memory. If something durable was decided, shipped or failed, save at most 3 facts with \`kb remember\` (with \`--summary\`), after checking with \`kb recall\` that they are not there already. If nothing is durable, go on with your task.}"

SAVED_RE="${HOOK_SAVED_RE:-remembered [0-9a-f]{12\}}"

# Did the session run git commit through a Bash tool call? (stdin: transcript
# lines; arguments.command is plain text inside the omp toolCall block)
has_commit() {
  LC_ALL=C grep -aF 'git commit' 2>/dev/null \
    | jq -r 'select(.type == "message") | .message.content[]?
            | select(.type == "toolCall"
                     and ((.name // "") | ascii_downcase) == "bash")
            | .arguments.command // empty' 2>/dev/null \
    | grep -q 'git commit'
}

check_one() { # <session file> <session id> <hook|cli>
  local tpath="$1" sid="$2" mode="$3" lines scan="" every=0
  [ -f "$tpath" ] || return 0
  [ -n "$sid" ] || return 0

  [ -d "$marker_dir" ] || mkdir -p "$marker_dir" 2>/dev/null || return 0
  local marker="$marker_dir/distill-nudged-omp-$sid"
  local state="$marker_dir/distill-keep-omp-$sid"
  if [ "$mode" = hook ] && command -v hook_keep_run >/dev/null 2>&1; then
    hook_keep_every
    every="$hook_keep_secs"
  fi

  if [ "$every" -gt 0 ]; then
    hook_keep_run "$state" "$marker_dir/distill-scan-omp-$sid" has_commit "$marker" -- "$tpath" || return 0
  else
    # Once per session, like the codex nudge.
    [ -e "$marker" ] && return 0
    [ "$mode" = cli ] || [ ! -f "$state" ] || return 0

    # The lines that can matter. In hook mode the new ones are enough: the first
    # remember or the first commit settles the session.
    if [ "$mode" = hook ] && command -v hook_scan_new >/dev/null 2>&1; then
      scan="$marker_dir/distill-scan-omp-$sid"
      lines="$(hook_scan_new "$scan" "$tpath")" || return 0
    else
      lines="$(LC_ALL=C grep -aE "git commit|$SAVED_RE" -- "$tpath" 2>/dev/null)"
    fi
    [ -n "$lines" ] || return 0

    if LC_ALL=C grep -qaE "$SAVED_RE" <<<"$lines"; then
      [ -z "$scan" ] || hook_scan_done "$scan"
      return 0
    fi
    has_commit <<<"$lines" || return 0
  fi

  # Marked first: a reminder that cannot be recorded would come back every stop.
  { : >"$marker"; } 2>/dev/null || return 0

  printf '%s\n' "$KEEP_TEXT"

  # Shared cross-harness relay, one entry per session.
  grep -qF "omp $sid " "$ledger" 2>/dev/null \
    || printf 'omp %s %s\n' "$sid" "$(date +%s)" >>"$ledger" 2>/dev/null || true
  return 0
}

if [ "$#" -gt 0 ]; then
  for arg in "$@"; do
    sid="$(head -c 262144 "$arg" 2>/dev/null \
      | jq -r 'select(.type == "session") | .id // ""' 2>/dev/null \
      | head -1)"
    check_one "$arg" "$sid" cli
  done
else
  # ONE jq, reading the hook's stdin itself. The third field only ends the second.
  fields="$(jq -r '[(.session_file // .transcript_path), .session_id, ""] | map(. // "" | tostring) | join("\u001f")' 2>/dev/null)" || true
  tpath=""
  sid=""
  IFS=$'\x1f' read -r -d '' tpath sid _ <<<"$fields" || true
  check_one "$tpath" "$sid" hook
fi
exit 0
