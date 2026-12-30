#!/usr/bin/env bash
# kb-hook-lib.sh — helpers every kb-memory hook shares (v0.44 F6, closing the
# H1 carry-over: divergent copies of the distill-nudge helpers and per-call
# caps that did not add up against the hooks.json timeouts).
#
# SOURCED, never executed. Every consumer sources it fail-open:
#
#   . "$(dirname "$0")/kb-hook-lib.sh" 2>/dev/null || { <inline no-op stubs>; }
#
# so a standalone copy of one hook (README "Mode 1") that lacks this file
# degrades to unbounded calls instead of breaking the turn.
#
# One deadline model, two knobs:
#   KB_HOOK_BUDGET_SECS  total wall budget for the hook (default 13, which is
#                        below the 15s UserPromptSubmit/SessionStart timeouts
#                        in hooks.json — test-hook-deadlines.sh pins that).
#   run_to <cap> cmd...  runs cmd under min(cap, what is left of the budget);
#                        a call with nothing left is skipped (rc 124 = a miss,
#                        never a kill).
# The clock is milliseconds when the shell can supply them, so a hook that
# starts at x.9s is not credited a whole phantom second.

# Milliseconds since the epoch. EPOCHREALTIME (bash 5) is the cheap path; GNU
# date +%s%N next; whole seconds as the last resort.
hook_now_ms() {
  if [ -n "${EPOCHREALTIME:-}" ]; then
    local s="${EPOCHREALTIME%[.,]*}" f="${EPOCHREALTIME#*[.,]}"
    f="${f}000"
    printf '%s' "$((10#$s * 1000 + 10#${f:0:3}))"
    return 0
  fi
  local n
  n="$(date +%s%N 2>/dev/null)"
  case "$n" in
    '' | *[!0-9]*) printf '%s' "$(($(date +%s 2>/dev/null || echo 0) * 1000))" ;;
    *) printf '%s' "$((n / 1000000))" ;;
  esac
}

hook_deadline_start() {
  hook_t0_ms="$(hook_now_ms)"
  hook_budget_ms=$((${KB_HOOK_BUDGET_SECS:-13} * 1000))
}

# Start the shared deadline. Call once, early, in the hook's own shell: it also
# probes timeout(1), and most run_to calls sit inside a $(...) whose variables
# are lost.
hook_deadline_init() {
  hook_deadline_start
  hook_timeout_probe
}

# Milliseconds left on the shared deadline (never negative).
hook_left_ms() {
  [ -n "${hook_t0_ms:-}" ] || hook_deadline_start
  local left=$((hook_budget_ms - ($(hook_now_ms) - hook_t0_ms)))
  [ "$left" -gt 0 ] || left=0
  printf '%s' "$left"
}

# Fractional-seconds support in timeout(1), probed once. rc 124 means it
# accepted 0.01 and then ran out of it (a busy machine).
hook_timeout_frac=""
hook_timeout_probe() {
  [ -z "$hook_timeout_frac" ] || return 0
  hook_timeout_frac=0
  command -v timeout >/dev/null 2>&1 || return 0
  timeout 0.01 true >/dev/null 2>&1
  case "$?" in 0 | 124) hook_timeout_frac=1 ;; esac
  return 0
}
hook_fmt_secs() { # <ms> -> seconds string timeout(1) accepts
  local ms="$1"
  hook_timeout_probe
  if [ "$hook_timeout_frac" = 1 ]; then
    printf '%d.%03d' "$((ms / 1000))" "$((ms % 1000))"
  else
    printf '%d' "$(((ms + 999) / 1000))"
  fi
}

run_to() {
  local cap="$1" left cap_ms
  shift
  left="$(hook_left_ms)"
  [ "$left" -gt 0 ] || return 124
  cap_ms=$((cap * 1000))
  [ "$left" -lt "$cap_ms" ] && cap_ms="$left"
  if command -v timeout >/dev/null 2>&1; then
    hook_timeout_probe # here, not only inside the $(...) below
    timeout "$(hook_fmt_secs "$cap_ms")" "$@"
  else
    "$@"
  fi
}

# Export the session identity every `kb` CLI write resolves first
# (KB_SESSION_ID, then KB_HARNESS — crates/kb-cli/src/session_identity.rs), so
# a shell `kb remember` / `kb slate ...` run by or beside this hook is
# attributed to THIS session instead of falling to the last-writer-wins marker.
#
#   hook_export_identity <session-id> [harness]
#
# * exports into the hook's own environment (children it spawns);
# * on Claude Code's SessionStart, $CLAUDE_ENV_FILE is the one channel that
#   carries an export into the AGENT's later Bash tool calls, so the same two
#   lines are appended there (values %q-quoted; a missing/unwritable file is
#   silently skipped);
# * an unknown harness is never guessed: KB_HARNESS is left as the caller
#   already had it (the CLI then falls back to the session env, then `claude`).
# A blank session id is a no-op. Never fails.
hook_export_identity() {
  local sid="${1:-}" harness="${2:-}"
  [ -n "$sid" ] || return 0
  export KB_SESSION_ID="$sid"
  [ -n "$harness" ] && export KB_HARNESS="$harness"
  if [ -n "${CLAUDE_ENV_FILE:-}" ]; then
    {
      printf 'export KB_SESSION_ID=%q\n' "$sid"
      [ -n "$harness" ] && printf 'export KB_HARNESS=%q\n' "$harness"
    } >>"$CLAUDE_ENV_FILE" 2>/dev/null || true
  fi
  return 0
}

# --- daemon URL and bearer token ---------------------------------------------
# THE rule for which daemon may receive the operator's token. KB_DAEMON_URL is
# an environment variable, and a repository can set one (omp loads the launch
# directory's `.env`; a project settings file has an `env` block), so the URL
# alone proves nothing. The token goes out only when the URL is
#   * a loopback address (HOOK_LOOPBACK_URL_RE), or
#   * exactly the first line of `daemon-url` in the directory that holds
#     `token`: ${XDG_CONFIG_HOME:-$HOME/.config}/kb. The operator writes it.
# kb-omp.ts applies the same rule (daemonTokenAllowed); tests/test-omp-perm.sh
# runs one table of URLs through both.
# The pattern is deliberately narrow: no user info, query, fragment or
# backslash, so no part of the text can move the host.
HOOK_LOOPBACK_URL_RE='^https?://(localhost|127\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}|\[::1\])(:[0-9]{1,5})?(/[A-Za-z0-9._~/-]*)?$'

# hook_config_dir_init - sets hook_config_dir. A relative XDG_CONFIG_HOME is
# invalid by the XDG spec, and would resolve inside whatever directory the
# harness runs in.
hook_config_dir_init() {
  case "${XDG_CONFIG_HOME:-}" in
    /*) hook_config_dir="$XDG_CONFIG_HOME/kb" ;;
    *) hook_config_dir="${HOME:-/nonexistent}/.config/kb" ;;
  esac
}

# hook_daemon_init - resolve KB_DAEMON_URL against the rule. Sets:
#   hook_daemon          base URL without a trailing slash
#   hook_daemon_trusted  loopback | stored | "" (neither)
#   hook_config_dir      where `token` and `daemon-url` are read from
#   hook_token           the token, or "" (none stored, or not trusted)
# An untrusted URL logs one line (hook_token_withheld_note). Builtins only: it
# runs on every beat. Never fails.
hook_daemon_init() {
  local stored=""
  hook_daemon="${KB_DAEMON_URL:-http://127.0.0.1:4000}"
  while [ "${hook_daemon%/}" != "$hook_daemon" ]; do hook_daemon="${hook_daemon%/}"; done
  hook_daemon_trusted=""
  hook_token=""
  hook_config_dir_init
  if [[ "$hook_daemon" =~ $HOOK_LOOPBACK_URL_RE ]]; then
    hook_daemon_trusted="loopback"
  elif [ -r "$hook_config_dir/daemon-url" ]; then
    read -r stored <"$hook_config_dir/daemon-url" || true
    while [ "${stored%/}" != "$stored" ]; do stored="${stored%/}"; done
    [ -n "$stored" ] && [ "$stored" = "$hook_daemon" ] && hook_daemon_trusted="stored"
  fi
  if [ -z "$hook_daemon_trusted" ]; then
    hook_token_withheld_note
  elif [ -r "$hook_config_dir/token" ]; then
    read -r hook_token <"$hook_config_dir/token" || true
  fi
  return 0
}

# --- a second daemon for the terminals ---------------------------------------
# KB_TERM_DAEMON_URL names the daemon that serves the web terminals when it is
# not the one that holds the memories (docs/kb-term-install.md, "Terminals on a
# daemon of their own"). Unset, or equal to KB_DAEMON_URL, there is one daemon
# and hook_term_daemon_init IS hook_daemon_init.
#
# The rules for the second one are narrower, because it answers permission
# requests: only a loopback URL is contacted, never one stored in a file, and
# nothing falls back to the first daemon. Its token is the first line of the
# file KB_TERM_TOKEN_FILE names (an absolute path; a daemon that runs on this
# host needs none). The token of one daemon never goes to the other: the shared
# `token` file is not read as this one's, and a value equal to it is withheld.
# kb-omp.ts (termLane) and crates/kb-cli/src/term_lane.rs apply the same rules.
HOOK_TOKEN_RE='^[A-Za-z0-9._~+/=-]{1,512}$'

# hook_term_split - exit 0 when the terminals have a daemon of their own.
hook_term_split() {
  local term="${KB_TERM_DAEMON_URL:-}" main="${KB_DAEMON_URL:-http://127.0.0.1:4000}"
  [ -n "$term" ] || return 1
  while [ "${term%/}" != "$term" ]; do term="${term%/}"; done
  while [ "${main%/}" != "$main" ]; do main="${main%/}"; done
  [ -n "$term" ] && [ "$term" != "$main" ]
}

# hook_term_daemon_init - hook_daemon_init for the daemon of the terminals. Sets
# the same variables; hook_daemon_trusted is "" when it must not be contacted.
hook_term_daemon_init() {
  local own="" shared=""
  if ! hook_term_split; then
    hook_daemon_init
    return 0
  fi
  hook_daemon="$KB_TERM_DAEMON_URL"
  while [ "${hook_daemon%/}" != "$hook_daemon" ]; do hook_daemon="${hook_daemon%/}"; done
  hook_daemon_trusted=""
  hook_token=""
  hook_config_dir_init
  if ! [[ "$hook_daemon" =~ $HOOK_LOOPBACK_URL_RE ]]; then
    hook_token_withheld_note term
    return 0
  fi
  hook_daemon_trusted="loopback"
  case "${KB_TERM_TOKEN_FILE:-}" in /*) ;; *) return 0 ;; esac
  [ -f "$KB_TERM_TOKEN_FILE" ] && [ -r "$KB_TERM_TOKEN_FILE" ] || return 0
  read -r own <"$KB_TERM_TOKEN_FILE" || true
  own="${own%$'\r'}"
  [[ "$own" =~ $HOOK_TOKEN_RE ]] || return 0
  if [ -r "$hook_config_dir/token" ]; then read -r shared <"$hook_config_dir/token" || true; fi
  # Without the \r of a file saved with CRLF, or the same token looks like another.
  [ "$own" = "${shared%$'\r'}" ] || hook_token="$own"
  return 0
}

# hook_token_withheld_note - the one line an untrusted KB_DAEMON_URL logs: on
# stderr, and in <cache>/kb/token-withheld.log (overwritten, never appended)
# for the hooks that must keep stderr silent. The URL itself is left out: it
# may have been written by a repository. `term`: the same for KB_TERM_DAEMON_URL.
hook_token_withheld_note() {
  local dir="${XDG_CACHE_HOME:-${HOME:-/nonexistent}/.cache}/kb" line
  line="kb hooks: KB_DAEMON_URL is not a loopback address and is not the URL stored in $hook_config_dir/daemon-url, so the kb token is not sent to it."
  if [ "${1:-}" = term ]; then
    line="kb hooks: KB_TERM_DAEMON_URL is not a loopback address, so nothing is sent to it."
  fi
  printf '%s\n' "$line" >&2
  [ -d "$dir" ] && { printf '%s\n' "$line" >"$dir/token-withheld.log"; } 2>/dev/null
  return 0
}

# hook_kb_daemon_env - the same rule for the `kb` calls of a hook that passes
# `--daemon "$KB_DAEMON_URL"`. The CLI reads the token file itself, whatever
# the URL is, so the rule is applied by pointing KB_CONFIG_DIR of this process:
# at the directory the stored URL came from (one directory supplies both), or
# at none for an untrusted URL. A no-op without KB_DAEMON_URL or on loopback.
hook_kb_daemon_env() {
  [ -n "${KB_DAEMON_URL:-}" ] || return 0
  hook_daemon_init
  case "$hook_daemon_trusted" in
    loopback) ;;
    stored) export KB_CONFIG_DIR="$hook_config_dir" ;;
    *) export KB_CONFIG_DIR=/nonexistent/kb ;;
  esac
  return 0
}

# hook_curl <curl args...> - curl, with the bearer header when hook_token is
# set. The header travels through a pipe that curl opens itself (`-H @file`):
# an argument is readable by every local user in the process list. Request
# bodies go the same way, on stdin with `--data-binary @-`.
hook_curl() {
  if [ -n "${hook_token:-}" ]; then
    curl -H @<(printf 'Authorization: Bearer %s\n' "$hook_token") "$@"
  else
    curl "$@"
  fi
}

# hook_capture_term - for a capture adapter that a harness hook started: hand the
# kb terminal it runs in to `kb sessions capture`, in KB_CAPTURE_TERM. Not for a
# backfill: the terminal it is typed in is not the one those sessions ran in. An
# older `kb` ignores the variable. The letters are spelled out because a range
# can match accented letters in some locales.
hook_capture_term() {
  local id="${KB_TERM_ID:-}"
  case "$id" in '' | *[!abcdefghijklmnopqrstuvwxyz0123456789]*) id="" ;; esac
  [ "${#id}" -le 32 ] || id=""
  export KB_CAPTURE_TERM="$id"
}

# hook_capture_parent [own-session-id] - like hook_capture_term, for the session
# whose agent started this one: its id is in the environment that every program
# an agent runs inherits. `kb sessions capture` keeps it for a one-shot run only
# (`claude -p`, `codex exec`, `omp -p`). kb-omp.ts writes its own id over
# KB_SESSION_ID, so it says in KB_LAUNCHED_BY what stood there before, and an
# empty one means nobody. A hint, like the terminal.
hook_capture_parent() {
  local own="${1:-}" id by=""
  for id in "${KB_LAUNCHED_BY-${KB_SESSION_ID:-}}" "${CLAUDE_CODE_SESSION_ID:-}" "${GROK_SESSION_ID:-}" "${CODEX_THREAD_ID:-}"; do
    if [ -n "$id" ] && [ "$id" != "$own" ] && [ "${#id}" -le 128 ]; then
      case "$id" in
        [!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789]*) ;;
        *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._:-]*) ;;
        *) by="$id" ;;
      esac
    fi
    # What omp says is the whole answer.
    if [ -n "$by" ] || [ -n "${KB_LAUNCHED_BY+said}" ]; then break; fi
  done
  export KB_CAPTURE_PARENT="$by"
}

# --- capture spool (v0.44 X6) ------------------------------------------------
# When `kb sessions capture` fails, a capture hook must NOT hand-write the raw
# transcript into the corpus (that path skipped the secrets scrub). It parks the
# raw transcript in a private spool OUTSIDE every corpus instead; the next
# successful capture (or `kb sessions capture --replay-spool`) pushes it through
# the normal scrubbed path and deletes it. The dir resolution mirrors
# `sessions_capture::spool_dir` in kb-cli exactly:
#   $KB_CAPTURE_SPOOL > $KB_CACHE_DIR/capture-spool >
#   $XDG_CACHE_HOME/kb/capture-spool > $HOME/.cache/kb/capture-spool

hook_spool_dir() {
  if [ -n "${KB_CAPTURE_SPOOL:-}" ]; then
    printf '%s' "$KB_CAPTURE_SPOOL"
  elif [ -n "${KB_CACHE_DIR:-}" ]; then
    printf '%s/capture-spool' "$KB_CACHE_DIR"
  elif [ -n "${XDG_CACHE_HOME:-}" ]; then
    printf '%s/kb/capture-spool' "$XDG_CACHE_HOME"
  elif [ -n "${HOME:-}" ]; then
    printf '%s/.cache/kb/capture-spool' "$HOME"
  else
    return 1
  fi
}

# hook_plain_id <raw-session-id> - exit 0 when the id can be its own file name:
# 1 to 80 characters of [A-Za-z0-9-], which every UUID is. Builtins only (it runs
# on every tool call). The letters are spelled out because a range such as a-z
# can match accented letters in some locales.
hook_plain_id() {
  case "$1" in
    '' | *[!ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-]*) return 1 ;;
  esac
  [ "${#1}" -le 80 ]
}

# hook_spool_key <raw-session-id>
# The spool file stem. A plain id (hook_plain_id) keeps
# its own name; anything else gets a sanitised prefix PLUS a hash of the FULL
# raw id, so two distinct ids ("a_b" vs "a-b", or two ids sharing an 80-char
# prefix) can never share one spool slot and overwrite each other.
hook_spool_key() {
  local raw="$1" safe h
  if hook_plain_id "$raw"; then
    printf '%s' "$raw"
    return 0
  fi
  safe="$(printf '%s' "$raw" | tr -c 'a-zA-Z0-9' '-')"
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

# hook_sid_key <raw-session-id>
# THE per-session file-name key for every hook marker, throttle file and
# adapter capture name. Identical to the spool key: a plain id (every UUID)
# is unchanged, any other id carries a hash of the FULL raw id, so the lossy
# `tr -c ... | cut -c1-80` form (which maps "a_b" and "a-b", or two ids that
# share an 80-char prefix, to ONE name) is no longer used for per-session state.
hook_sid_key() { hook_spool_key "$1"; }

# hook_write_tool <harness> <tool_name> - exit 0 when the tool is one whose
# call names a file it edits (OL PRES4). The names are each harness's own,
# not translated: claude Edit|Write|MultiEdit|NotebookEdit,
# codex apply_patch, omp and opencode edit|write. Grok's edit tool
# (`search_replace`) is deliberately absent: its argument keys are not in
# grok's hook documentation, so no path is read for it.
hook_write_tool() {
  case "$1:$2" in
    claude:Edit | claude:Write | claude:MultiEdit | claude:NotebookEdit) return 0 ;;
    codex:apply_patch) return 0 ;;
    omp:edit | omp:write | opencode:edit | opencode:write) return 0 ;;
  esac
  return 1
}

# hook_last_line_harness <harness> - exit 0 for a harness whose turn_end hook
# input carries the final answer as a string `last_assistant_message` (claude's
# Stop payload; omp's extension builds one from the text blocks). grok, codex
# and opencode send nothing.
hook_last_line_harness() {
  case "$1" in claude | omp) return 0 ;; esac
  return 1
}

# hook_blocked_tool_field <harness> - exit 0 for a harness whose blocked hook
# input names the tool in `tool_name` (codex PermissionRequest; omp's
# tool_approval_requested). claude's tool comes from its notification text.
hook_blocked_tool_field() {
  case "$1" in codex | omp) return 0 ;; esac
  return 1
}

# hook_inferred_unblock <harness> - exit 0 for a harness whose hook surface
# has a permission-request event but NO resolution event, so the unblock is
# inferred from the first PostToolUse after the block (codex, grok), or from the
# end of the call that asked (claude, see hook_asks).
# omp and opencode report the resolution explicitly.
hook_inferred_unblock() {
  case "$1" in claude | codex | grok) return 0 ;; esac
  return 1
}

# hook_sid_key_lossy <raw-session-id>
# The pre-v0.44 lossy key. Kept ONLY so a cleanup can recognise legacy files.
# A plain id is its own lossy key too.
hook_sid_key_lossy() { if hook_plain_id "$1"; then printf '%s' "$1"; else printf '%s' "$1" | tr -c 'a-zA-Z0-9' '-' | cut -c1-80; fi; }

# hook_marker_seen <path-prefix> <raw-session-id>
# True when a once-per-session marker exists under the unified key OR (upgrade
# compatibility) under the pre-v0.45 lossy name, so a session nudged/waked
# before the upgrade is not nudged a second time. Markers are empty files, so
# the legacy name cannot be verified against an embedded id: a colliding id
# (e.g. "a_b" vs "a-b") may inherit the other's legacy marker, which at worst
# suppresses one nudge - the failure direction the marker already had.
# New markers are always written under the unified key.
hook_marker_seen() {
  local prefix="$1" raw="$2" key legacy
  key="$(hook_sid_key "$raw")"
  [ -f "${prefix}${key}" ] && return 0
  legacy="$(hook_sid_key_lossy "$raw")"
  [ "$legacy" != "$key" ] && [ -f "${prefix}${legacy}" ] && return 0
  return 1
}

# --- tool-call hooks (kb-beat-pretool.sh, kb-beat-throttle.sh) ----------------
# Both run on EVERY tool call and nearly always decide to send nothing, so their
# quiet path is bash plus one jq: everything below is a builtin.

# hook_tool_input - read the PreToolUse / PostToolUse payload from stdin. Sets
#   in_sid in_tool in_agent in_tpath   the fields the gates need ('' if absent)
#   in_hook in_interrupt               the event's name; 1 when a person cut the call off
#   in_payload                         the payload for kb-beat.sh, one line,
#                                      without the tool's result
# rc 1 = no JSON object. jq reads the hook's stdin itself: a harness may hand
# over a socket, which `$(</dev/stdin)` cannot open. The result is dropped because
# it can be megabytes and no beat reads it. The separator is the ASCII unit
# separator, NOT a tab: tab is IFS whitespace, so `read` would collapse an empty
# field into the next one.
hook_tool_input() {
  local out head
  in_sid="" in_tool="" in_agent="" in_tpath="" in_hook="" in_interrupt="" in_payload=""
  out="$(jq -r '
    def s: if type == "string" then gsub("[\n\u001f]"; "") else "" end;
    if type != "object" then empty else
      ([(.session_id // .sessionId), (.tool_name // .toolName), .agent_id, .transcript_path,
        .hook_event_name, (if .is_interrupt == true then "1" else "" end)]
        | map(s) | join("\u001f")),
      (del(.tool_response, .toolResponse, .tool_result, .toolResult, .tool_calls, .error) | tojson)
    end' 2>/dev/null)" || true
  [ -n "$out" ] || return 1
  head="${out%%$'\n'*}"
  in_payload="${out#*$'\n'}"
  IFS=$'\x1f' read -r in_sid in_tool in_agent in_tpath in_hook in_interrupt <<<"$head" || true
  return 0
}

# --- which question an answer belongs to (Claude Code) ------------------------
# Claude says that it asks, but not that it was answered: the end of the call
# says so. The questions that are open are kept in one file per session,
# beat-blocked-<sid>, one line each: agent TAB call. The agent is empty for the
# main thread. The call is empty when nobody said which call asks (a sandboxed
# command that wants the network is announced by the Notification alone).

# The call of an MCP form. Neither its notification nor its end says which form.
HOOK_FORM_CALL="elicitation:-"

# hook_call_key - print the name of the call in the hook payload on stdin:
# <tool>:<16 hex over the sorted tool_input>. PermissionRequest carries no
# tool_use_id, so the input is what it shares with the end of the call. The
# answers change the input of the two tools that ask by themselves: they have no
# hash. Prints nothing without a tool name or a sha256 program.
hook_call_key() {
  local out tool h
  out="$(jq -cS 'objects | (.tool_name | strings), (.tool_input // {})' 2>/dev/null)" || return 0
  tool="${out%%$'\n'*}"
  tool="${tool#\"}"
  tool="${tool%\"}"
  [[ "$tool" =~ ^[A-Za-z0-9_.:-]{1,128}$ ]] || return 0
  case "$tool" in
    AskUserQuestion | ExitPlanMode)
      printf '%s:-' "$tool"
      return 0
      ;;
  esac
  h="$(printf '%s' "${out#*$'\n'}" | { sha256sum || shasum -a 256; } 2>/dev/null)" || h=""
  h="${h:0:16}"
  [[ "$h" =~ ^[0-9a-f]{16}$ ]] || return 0
  printf '%s:%s' "$tool" "$h"
}

# hook_asks <file> <op> [agent] [call] - change the file of open questions.
#   add    one more question. Without a call (a question that may be one kb
#          knows already) only when none is open; one of a tool that asks by
#          itself (`:-`) once. Two calls with one input ask twice under one name.
#          Keeps the last 8.
#   call   the call of this agent ended. Of two under one name, one is left, and
#          nothing is said yet. A question without a call is not ended by it: a
#          call that ran beside it says nothing about it, the end of the batch does.
#   agent  every question of this agent is over.
#   form   the oldest MCP form was answered, whoever asked.
# rc 0 = added, or something is over. After a removal ASK_SCOPE (call | agent), ASK_AGENT
# and ASK_CALL say what is over. Several hooks run at once, so the file is read
# and replaced under a lock.
hook_asks() {
  local f="$1" op="$2" agent="${3:-}" call="${4:-}" tab=$'\t' line i hit="" named=0 left=0
  local -a all=() keep=()
  ASK_SCOPE="" ASK_AGENT="" ASK_CALL=""
  [ "$op" = add ] || [ -e "$f" ] || return 1
  [ -w "${f%/*}" ] || return 1
  # A holder that died leaves the lock: after half a second it is taken over.
  for ((i = 0; i < 25; i++)); do
    (set -C && : >"$f.lock") 2>/dev/null && break
    sleep 0.02
  done
  if [ -e "$f" ]; then
    # A file from before 0.15 holds the agent alone, without a tab, and is empty
    # for the main thread. Its question ends with any call of that agent: "*".
    while IFS= read -r line || [ -n "$line" ]; do
      case "$line" in *"$tab"*) ;; *) line="$line$tab*" ;; esac
      all+=("$line")
    done 2>/dev/null <"$f"
    [ "${#all[@]}" -gt 0 ] || all=("$tab*")
  fi
  case "$op" in
    add)
      [ -n "$call" ] || [ "${#all[@]}" -eq 0 ] || hit=1
      case "$call" in
        *:-) for line in ${all[@]+"${all[@]}"}; do [ "$line" != "$agent$tab$call" ] || hit=1; done ;;
      esac
      if [ -n "$hit" ]; then
        rm -f "$f.lock"
        return 1
      fi
      keep=(${all[@]+"${all[@]}"} "$agent$tab$call")
      [ "${#keep[@]}" -le 8 ] || keep=("${keep[@]:$((${#keep[@]} - 8))}")
      ;;
    call)
      for line in ${all[@]+"${all[@]}"}; do
        case "$line" in "$agent$tab*") ;; "$agent$tab"?*) named=1 ;; esac
        if [ -n "$call" ] && [ "$line" = "$agent$tab$call" ]; then hit="$line"; fi
      done
      if [ -n "$hit" ]; then
        ASK_SCOPE=call ASK_CALL="$call"
      elif [ "$named" = 0 ]; then
        ASK_SCOPE=agent hit="$agent$tab*"
      fi
      ASK_AGENT="$agent"
      i=0
      for line in ${all[@]+"${all[@]}"}; do
        if [ "$line" != "$hit" ]; then keep+=("$line")
        elif [ "$i" = 0 ]; then i=1
        else keep+=("$line") left=1; fi
      done
      ;;
    agent)
      ASK_SCOPE=agent ASK_AGENT="$agent"
      for line in ${all[@]+"${all[@]}"}; do [ "${line%%"$tab"*}" = "$agent" ] || keep+=("$line"); done
      ;;
    form)
      for line in ${all[@]+"${all[@]}"}; do
        if [ -z "$hit" ] && [ "${line#*"$tab"}" = "$HOOK_FORM_CALL" ]; then
          hit=1 ASK_SCOPE=call ASK_CALL="$HOOK_FORM_CALL" ASK_AGENT="${line%%"$tab"*}"
        else keep+=("$line"); fi
      done
      ;;
  esac
  if [ "$op" != add ] && [ "${#keep[@]}" -eq "${#all[@]}" ]; then
    ASK_SCOPE=""
    rm -f "$f.lock"
    return 1
  fi
  if [ "${#keep[@]}" -eq 0 ]; then
    rm -f "$f" "$f.lock"
  else
    { printf '%s\n' "${keep[@]}" >"$f.$$" && mv -f "$f.$$" "$f"; } 2>/dev/null
    rm -f "$f.$$" "$f.lock"
  fi
  if [ "$left" = 1 ]; then
    ASK_SCOPE=""
    return 1
  fi
  return 0
}

# hook_iso_now <var> - set <var> to the current UTC time, 2026-01-31T09:05:00Z.
hook_iso_now() {
  if [ -n "${EPOCHSECONDS:-}" ]; then
    TZ=UTC0 printf -v "$1" '%(%Y-%m-%dT%H:%M:%SZ)T' "$EPOCHSECONDS"
  else
    printf -v "$1" '%s' "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null)"
  fi
}

# hook_marker_fresh <marker> <stamp> <now> <interval> - exit 0 while the marker is
# younger than <interval> seconds. <stamp> is the epoch the marker holds. A marker
# from before markers held one is dated by its mtime, so an upgrade in the
# middle of a session keeps its throttle.
hook_marker_fresh() {
  local at="$2"
  case "$at" in
    '' | *[!0-9]*) at="$(stat -c %Y "$1" 2>/dev/null || stat -f %m "$1" 2>/dev/null)" ;;
  esac
  case "$at" in '' | *[!0-9]*) at=0 ;; esac
  [ $(($3 - 10#$at)) -lt "$4" ]
}

# hook_beat_detached <payload> <kb-beat.sh> <harness> <event> [phase] - send one
# tool beat without making the tool call wait for it. Two such beats can arrive in
# either order, so the time of the call travels with the beat (KB_BEAT_AT) and
# the daemon keeps the newer tool. A dry run stays in the foreground: its body
# goes to stdout. Blocked and unblocked beats never come through here, because
# their order of arrival is their meaning.
hook_beat_detached() {
  local payload="$1" call_at=""
  shift
  if [ "${KB_BEAT_DRYRUN:-}" = 1 ]; then
    printf '%s' "$payload" | "$@"
    return 0
  fi
  hook_iso_now call_at
  (printf '%s' "$payload" | KB_BEAT_AT="$call_at" "$@") </dev/null >/dev/null 2>&1 &
  disown 2>/dev/null || true
  return 0
}

# --- the distill nudges' transcript scan --------------------------------------
# The only lines the three nudges can act on. Each applies its own harness'
# exact test to the lines this prefilter lets through.
# HOOK_SAVED_RE is a successful save: the line `kb remember` prints, or the
# result of the omp tool kb_remember, which prints JSON with the new id (a queued
# or failed write has none).
HOOK_SAVED_RE='remembered [0-9a-f]{12}|"toolName":"kb_remember".*\\"id\\": ?\\"[0-9a-f]{12}\\"'
HOOK_DISTILL_RE="git commit|$HOOK_SAVED_RE"

# hook_scan_new <state-file> <file>... - print the matching lines
# (HOOK_DISTILL_RE) that were appended since the last call with this state file,
# so a Stop reads the turn and not the whole session. The state file holds one
# `<bytes read> <path>` line per file. rc 1 = the state file says `done`
# (hook_scan_done): there is nothing left to look for.
# A file read before starts at the LAST byte already read: when that byte is not
# a newline, the earlier read ended inside a line and the file is read again in
# full. So is a file that shrank. Losing the state file only costs a full read.
hook_scan_new() {
  local state="$1" line n f off
  shift
  if [ "${BASH_VERSINFO[0]:-0}" -lt 4 ]; then
    LC_ALL=C grep -ahE "$HOOK_DISTILL_RE" -- "$@" 2>/dev/null
    return 0
  fi
  local -A seen=() size=()
  local -a fresh=()
  if [ -r "$state" ]; then
    while IFS= read -r line; do
      [ "$line" != "done" ] || return 1
      n="${line%% *}"
      f="${line#* }"
      case "$n" in '' | *[!0-9]*) continue ;; esac
      [ -z "$f" ] || seen[$f]="$n"
    done <"$state"
  fi
  # Sizes first: a line appended during the scan is read again next time.
  while IFS= read -r line; do
    n="${line%% *}"
    f="${line#* }"
    case "$n" in '' | *[!0-9]*) continue ;; esac
    [ -z "$f" ] || size[$f]="$n"
  done < <(stat -c '%s %n' -- "$@" 2>/dev/null || stat -f '%z %N' -- "$@" 2>/dev/null)
  for f in "$@"; do
    n="${size[$f]:-0}"
    off="${seen[$f]:-0}"
    if [ "$off" -eq 0 ] || [ "$n" -lt "$off" ]; then
      fresh+=("$f")
    elif [ "$n" -gt "$off" ]; then
      tail -c "+$off" -- "$f" 2>/dev/null | {
        if IFS= read -r -N 1 line && [ "$line" = $'\n' ]; then
          LC_ALL=C grep -aE "$HOOK_DISTILL_RE"
        else
          LC_ALL=C grep -aE "$HOOK_DISTILL_RE" -- "$f"
        fi
      } 2>/dev/null
    fi
  done
  [ "${#fresh[@]}" -eq 0 ] || LC_ALL=C grep -ahE "$HOOK_DISTILL_RE" -- "${fresh[@]}" 2>/dev/null
  [ -d "${state%/*}" ] || mkdir -p "${state%/*}" 2>/dev/null
  {
    for f in "$@"; do
      [ -z "${size[$f]:-}" ] || printf '%s %s\n' "${size[$f]}" "$f"
    done >"$state"
  } 2>/dev/null
  return 0
}

# hook_scan_done <state-file> - a successful `kb remember` was seen: this session
# can never be nudged, so later calls of hook_scan_new read nothing.
hook_scan_done() {
  { printf 'done\n' >"$1"; } 2>/dev/null || true
}

# --- the save reminder that comes back ----------------------------------------
# kb-distill-nudge.sh and kb-distill-nudge-omp.sh remind a session again when a
# commit was seen after the last reminder or successful `kb remember` and
# KB_KEEP_EVERY_HOURS have passed since. The state file is one line,
# `<epoch of that time> <commit seen since: 0|1> <reminded before: 0|1>`; it is
# rewritten on every stop, so `kb doctor --hooks --fix` (prefix distill-keep-)
# never takes it from a session that is still in use.
HOOK_KEEP_TEXT='kb: commits were made since the last saved memory. If something durable was decided, shipped or failed, save at most 3 facts with `kb remember` (with `--summary`), after checking with `kb recall` that they are not there already. If nothing is durable, go on with your task.'

# hook_keep_every - sets hook_keep_secs from KB_KEEP_EVERY_HOURS (default 20).
# 0 = once per session, and a successful remember settles the session.
hook_keep_every() {
  local h="${KB_KEEP_EVERY_HOURS:-20}"
  case "$h" in *[!0-9]*) h=20 ;; esac
  [ "${#h}" -le 6 ] || h=20
  hook_keep_secs=$((10#$h * 3600))
}

_hook_keep_write() { # <state> <epoch> <pending> <reminded>
  [ -d "${1%/*}" ] || mkdir -p "${1%/*}" 2>/dev/null
  { printf '%s %s %s\n' "$2" "$3" "$4" >"$1"; } 2>/dev/null
}

# _hook_keep_order <epoch or ""> - transcript lines on stdin, printed in the order
# of their own timestamps, without those that are not later than <epoch>. The scan
# prints file after file, so a subagent's commit would come after the save its
# parent made later; and it reads a file again in full when that file shrank or
# the last read ended inside a line, so old lines come back. A line without a
# timestamp is kept, in its place.
_hook_keep_order() {
  local after="" tab=$'\t'
  if [ -n "$1" ]; then
    after="$(date -u -d "@$1" +%Y-%m-%dT%H:%M:%S 2>/dev/null || date -u -r "$1" +%Y-%m-%dT%H:%M:%S 2>/dev/null)"
  fi
  LC_ALL=C awk -v after="$after" '
    {
      if (match($0, /"timestamp":"[0-9][0-9T:.-]*Z"/)) {
        at = substr($0, RSTART + 13, RLENGTH - 14)
        if (after != "" && substr(at, 1, 19) <= after) next
      }
      print at "\t" $0
    }' | LC_ALL=C sort -s -t "$tab" -k 1,1 | cut -f 2-
}

# hook_keep_run <state> <scan-state> <has-commit fn> <old marker>... -- <file>...
# rc 0 = a reminder is due now; it is already recorded in <state>, so a state
# that cannot be written never reminds. <has-commit fn> reads transcript lines
# on stdin. Sets hook_keep_saved=1 when a successful remember was read, and
# hook_keep_first=1 for the first reminder of the session. A marker or a `done`
# scan state from before this file existed counts as that time, at its mtime.
hook_keep_run() {
  local state="$1" scan="$2" has_commit="$3" at="" pending=0 reminded=0
  local now lines="" n m line="" old_done=0
  shift 3
  local -a markers=()
  while [ "$#" -gt 0 ] && [ "$1" != -- ]; do
    markers+=("$1")
    shift
  done
  shift
  hook_keep_saved=0
  hook_keep_first=0
  now="${EPOCHSECONDS:-$(date +%s 2>/dev/null)}"
  case "$now" in '' | *[!0-9]*) return 1 ;; esac
  if [ -f "$state" ]; then
    { IFS=' ' read -r at pending reminded _ <"$state"; } 2>/dev/null
    case "$at:$pending:$reminded" in
      *[!0-9]*:[01]:[01] | :*) line=broken ;;
      *:[01]:[01]) ;;
      *) line=broken ;;
    esac
    # A broken state counts like an old marker.
    if [ "$line" = broken ] || [ "${#at}" -gt 12 ]; then
      at="$(_hook_mtime "$state")" pending=0 reminded=1
    fi
  else
    for m in "${markers[@]}"; do
      [ -f "$m" ] || continue
      at="$(_hook_mtime "$m")" reminded=1
      break
    done
    if [ -z "$at" ] && [ -f "$scan" ]; then
      { IFS= read -r line <"$scan"; } 2>/dev/null
      if [ "$line" = "done" ]; then
        # That state kept no offsets: read from the start, and only a commit
        # after the last remember counts.
        at="$(_hook_mtime "$scan")" old_done=1
        rm -f "$scan" 2>/dev/null
      fi
    fi
  fi
  lines="$(hook_scan_new "$scan" "$@")" || lines=""
  [ -z "$lines" ] || lines="$(_hook_keep_order "$at" <<<"$lines")"
  n="$(LC_ALL=C grep -naE "$HOOK_SAVED_RE" <<<"$lines" 2>/dev/null | tail -n 1)"
  if [ -n "$n" ]; then
    n="${n%%:*}"
    lines="$(tail -n "+$((n + 1))" <<<"$lines")"
    hook_keep_saved=1
    pending=0
    [ "$old_done" = 1 ] || at="$now"
  fi
  if "$has_commit" <<<"$lines"; then pending=1; fi
  if [ -z "$at" ]; then
    # Never reminded, never saved: a commit reminds at once.
    [ "$pending" = 1 ] || return 1
  elif [ "$pending" != 1 ] || [ $((now - 10#$at)) -lt "$hook_keep_secs" ]; then
    _hook_keep_write "$state" "$at" "$pending" "$reminded"
    return 1
  fi
  [ "$reminded" = 1 ] || hook_keep_first=1
  _hook_keep_write "$state" "$now" 0 1
}

# The capture engine's transcript cap (48 MiB, sessions.rs
# CAPTURE_MAX_TRANSCRIPT_BYTES). ONE literal for the spool refusal and the
# capture classifier below; tests/test-capture-refusal.sh greps the Rust side
# and fails on drift.
HOOK_CAPTURE_CAP_BYTES=50331648

# hook_spool_put <transcript> <raw-session-id> [cwd] [stamp] [harness]
# `stamp` (compact UTC, the session's true start time) and `harness` ride the
# .meta so a replayed capture keeps its start-time filename (v0.45 N4); the
# replay ignores keys it does not know. KB_SESSIONS_DIR rides it too, as
# `sessions_dir`, so the item lands in its own corpus and not in the one of
# whoever replays it. That line is always written, and last, because the replay
# takes the last one: a newline in another value cannot forge it. Empty = no
# corpus known (unset, or a path with a line break): the replay's --out.
# `term` is the kb terminal of the session (KB_CAPTURE_TERM), `parent` the
# session that started it (KB_CAPTURE_PARENT); each empty for none.
# `session_id` stays the first line (hook_spool_count_group reads it there).
# Dir 0700, files 0600, one item per session (latest snapshot wins, as the
# corpus file does). Refuses a transcript over the 48MiB capture cap. Returns
# non-zero when nothing was spooled; never writes anywhere but the spool.
hook_spool_put() {
  local tpath="$1" raw_sid="$2" cwd="${3:-}" stamp="${4:-}" harness="${5:-}" dir key tmp size
  local sdir="${KB_SESSIONS_DIR:-}"
  case "$sdir" in
    *[$'\n\r']*) sdir="" ;;
    '' | /* | '~' | '~/'*) ;;
    *) sdir="$PWD/$sdir" ;;
  esac
  dir="$(hook_spool_dir)" || return 1
  size="$(stat -c %s "$tpath" 2>/dev/null || wc -c <"$tpath" 2>/dev/null)"
  if [ -n "$size" ] && [ "$size" -gt "$HOOK_CAPTURE_CAP_BYTES" ]; then
    echo "kb-hook-lib: not spooling oversized transcript ($size bytes > 48MiB cap): $tpath" >&2
    return 1
  fi
  key="$(hook_spool_key "$raw_sid")"
  (
    umask 077
    mkdir -p "$dir" && chmod 700 "$dir" || exit 1
    tmp="$dir/.$key.jsonl.tmp.$$"
    cp "$tpath" "$tmp" || { rm -f "$tmp"; exit 1; }
    {
      printf 'session_id=%s\n' "$raw_sid"
      [ -n "$cwd" ] && printf 'cwd=%s\n' "$cwd"
      [ -n "$stamp" ] && printf 'stamp=%s\n' "$stamp"
      [ -n "$harness" ] && printf 'harness=%s\n' "$harness"
      # Always written, after the values that may hold a newline, so that none
      # of them can stand for it.
      printf 'term=%s\n' "${KB_CAPTURE_TERM:-}"
      printf 'parent=%s\n' "${KB_CAPTURE_PARENT:-}"
      printf 'sessions_dir=%s\n' "$sdir"
    } >"$dir/$key.meta" || { rm -f "$tmp"; exit 1; }
    mv -f "$tmp" "$dir/$key.jsonl"
  )
}

# hook_spool_drop <raw-session-id>
# Remove this session's spool item (same key as hook_spool_put). Called after a
# successful capture of the session: the spooled snapshot is older than what
# just landed, and replaying it would overwrite the newer corpus file.
hook_spool_drop() {
  local dir key legacy
  dir="$(hook_spool_dir)" || return 0
  key="$(hook_spool_key "$1")"
  rm -f "$dir/$key.jsonl" "$dir/$key.meta"
  # Parked subagent sidecars of this session (hook_spool_put_sidecars).
  case "$1" in "" | *[!A-Za-z0-9_-]*) ;; *) rm -rf "${dir:?}/$1" ;; esac
  # A spool item written before the hashed key existed sits under the lossy
  # name. For a non-plain id that name differs from `key`; drop it too, but
  # ONLY when its .meta records exactly this raw id (a colliding id's item
  # must survive).
  legacy="$(hook_sid_key_lossy "$1")"
  if [ "$legacy" != "$key" ] && [ -f "$dir/$legacy.meta" ] \
    && grep -qxF "session_id=$1" "$dir/$legacy.meta" 2>/dev/null; then
    rm -f "$dir/$legacy.jsonl" "$dir/$legacy.meta"
  fi
}

# hook_spool_drain_detached
# Replay the whole spool in a DETACHED background process, so a spool too big to
# land inside the hook's own budget (a transcript of tens of MB) still drains
# without the Stop hook waiting for it. The caller returns at once.
#   * one drainer at a time: `<spool>/.drain.lock` is a directory made with
#     mkdir (atomic); it holds the drainer's pid. A lock whose pid is dead, or
#     which is older than the runtime bound plus slack, is reclaimed;
#   * bounded: the replay runs under `timeout $KB_SPOOL_DRAIN_SECS` (default
#     600); without timeout(1) it runs unbounded (kb's replay terminates);
#   * never fails the hook: every error path is a silent return 0, and the
#     drainer has stdin/stdout/stderr closed so no harness pipe stays open.
# Needs KB_SESSIONS_DIR and `kb` on PATH.
hook_spool_drain_detached() {
  local dir lock pid secs stale_min
  dir="$(hook_spool_dir)" || return 0
  [ -d "$dir" ] || return 0
  secs="${KB_SPOOL_DRAIN_SECS:-600}"
  case "$secs" in "" | *[!0-9]*) secs=600 ;; esac
  lock="$dir/.drain.lock"
  stale_min=$((secs / 60 + 2))
  if [ -d "$lock" ]; then
    pid="$(cat "$lock/pid" 2>/dev/null)"
    if [ -n "$pid" ]; then
      if kill -0 "$pid" 2>/dev/null && [ -z "$(find "$lock" -maxdepth 0 -mmin "+$stale_min" 2>/dev/null)" ]; then
        return 0 # a live drainer already owns the spool
      fi
    elif [ -z "$(find "$lock" -maxdepth 0 -mmin "+$stale_min" 2>/dev/null)" ]; then
      return 0 # a drainer is between mkdir and writing its pid
    fi
    rm -rf "$lock"
  fi
  (umask 077; mkdir "$lock") 2>/dev/null || return 0 # lost the race to another hook
  (
    exec </dev/null >/dev/null 2>&1
    trap 'rm -rf "$lock"' EXIT
    trap 'exit 143' TERM HUP INT
    if command -v timeout >/dev/null 2>&1; then
      timeout "$secs" kb sessions capture --replay-spool --out "$KB_SESSIONS_DIR"
    else
      kb sessions capture --replay-spool --out "$KB_SESSIONS_DIR"
    fi
  ) </dev/null >/dev/null 2>&1 &
  printf '%s' "$!" >"$lock/pid" 2>/dev/null
  disown 2>/dev/null || true
  return 0
}

# hook_spool_replay
# Land every pending spool item after a successful capture. A first,
# synchronous attempt (`KB_SPOOL_SYNC_SECS`, default 10, still bounded by the
# hook budget) keeps the common case - small items - landing before the hook
# exits. If that attempt TIMES OUT (rc 124: a large item, or no budget left),
# the rest drains in the background (hook_spool_drain_detached) instead of
# staying spooled until an operator runs `--replay-spool` by hand.
hook_spool_replay() {
  local rc=0
  run_to "${KB_SPOOL_SYNC_SECS:-10}" kb sessions capture --replay-spool --out "$KB_SESSIONS_DIR" >/dev/null 2>&1 || rc=$?
  [ "$rc" = 124 ] && hook_spool_drain_detached
  return 0
}

# hook_spool_put_sidecars <raw-session-id> <subagents-dir>
# Park an adapter's translated subagent sidecars (agent-*.jsonl) next to its
# spooled main transcript, at <spool>/<raw-session-id>/subagents/ - exactly
# where `kb sessions capture` looks for them (transcript.parent()/<raw sid>/
# subagents), so a replay folds them into the capture with no further wiring.
# Only a plain id ([A-Za-z0-9_-]) is accepted as a directory name; anything
# else is refused (the main transcript still replays, sidecars are skipped).
# `kb sessions capture --replay-spool` removes the dir after a successful
# replay; hook_spool_drop removes it when a live capture lands first.
hook_spool_put_sidecars() {
  local raw="$1" src="$2" dir
  case "$raw" in "" | *[!A-Za-z0-9_-]*) return 1 ;; esac
  [ -d "$src" ] || return 1
  dir="$(hook_spool_dir)" || return 1
  (
    umask 077
    mkdir -p "$dir" && chmod 700 "$dir" || exit 1
    rm -rf "${dir:?}/$raw"
    mkdir -p "$dir/$raw/subagents" || exit 1
    cp "$src"/*.jsonl "$dir/$raw/subagents/" 2>/dev/null || true
  )
}

# hook_kb_in_path
# Put `kb` on PATH in THIS shell (a harness hook often runs with a minimal
# PATH): the usual install dirs are probed, then KB_BIN_DIR, as
# hook_adapter_land does inside its own call. rc 1 = not found. (v0.46 SEG-PR2:
# the segmented omp capture probes `kb sessions segment-plan` in the main
# shell, because hook_adapter_land runs in a subshell and its PATH change does
# not survive.)
# KB_BIN_DIR comes last and only when absolute: a repository's `.env` can set
# it, and must neither shadow an installed `kb` nor name its own directory.
hook_kb_in_path() {
  command -v kb >/dev/null 2>&1 && return 0
  local d
  for d in "${HOME:-}/.local/bin" "${HOME:-}/.cargo/bin" /usr/local/bin /opt/homebrew/bin "${KB_BIN_DIR:-}"; do
    case "$d" in /*) ;; *) continue ;; esac
    if [ -x "$d/kb" ]; then
      PATH="$d:$PATH"
      return 0
    fi
  done
  return 1
}

# hook_spool_count_group <raw-session-id>
# How many spool items belong to ONE segmented session: the bare raw id plus
# every `<raw id>-p<NN>` continuation part (matched on the `session_id=` first
# line of each item's .meta, never on the file name - a non-plain id's key
# carries a hash of the full part id, so parts share no name prefix). Prints
# the count. v0.46 SEG-PR2: the adapter caps the parked parts of one session.
hook_spool_count_group() {
  local dir
  dir="$(hook_spool_dir)" || { printf '0'; return 0; }
  # shellcheck disable=SC2231
  awk -v raw="$1" '
    FNR == 1 {
      want = "session_id=" raw
      if ($0 == want) c++
      else if (index($0, want "-p") == 1 && substr($0, length(want) + 3) ~ /^[0-9]+$/) c++
    }
    END { print c + 0 }
  ' "$dir"/*.meta 2>/dev/null || printf '0'
}

# hook_spool_group_ids <raw-session-id>
# The session ids (one per line) of every spool item of ONE segmented session:
# the bare raw id and each `<raw id>-p<NN>`; same matching as
# hook_spool_count_group (the `session_id=` first line of each .meta).
hook_spool_group_ids() {
  local dir
  dir="$(hook_spool_dir)" || return 0
  awk -v raw="$1" '
    FNR == 1 {
      want = "session_id=" raw
      if ($0 == want) print substr($0, 12)
      else if (index($0, want "-p") == 1 && substr($0, length(want) + 3) ~ /^[0-9]+$/) print substr($0, 12)
    }
  ' "$dir"/*.meta 2>/dev/null
  return 0
}

# hook_short_hash <string> - first 8 hex of sha256 (cksum fallback).
hook_short_hash() {
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s' "$1" | sha256sum | cut -c1-8
  elif command -v shasum >/dev/null 2>&1; then
    printf '%s' "$1" | shasum -a 256 | cut -c1-8
  else
    printf '%s' "$1" | cksum | tr ' ' '-'
  fi
}

# hook_agent_safe_name <agent-id> <agents-src-dir>
# The readable file-name stem for a subagent sidecar (omp: agent-<stem>.jsonl).
# NOT a session key: it names an agent, so it keeps the readable lossy form.
# Two different agent ids can map to the same stem ("Web UI & Tests" vs
# "Web-UI---Tests"). The choice depends ONLY on the SET of ids found as
# `<agents-src-dir>/*.jsonl`, never on discovery order: an id that already is
# its own stem keeps the plain name; any other id whose stem is shared with a
# different id gets `-<8 hex of sha256(id)>` appended; an id with a unique stem
# keeps the plain stem. Empty stem => returns 1 (caller skips the agent).
hook_agent_stem() { printf '%s' "$1" | tr -c 'a-zA-Z0-9' '-' | cut -c1-80; }
hook_agent_safe_name() {
  local base="$1" dir="$2" stem f other
  stem="$(hook_agent_stem "$base")"
  [ -n "$stem" ] || return 1
  # Already its own stem: nothing else can claim the plain name from it.
  [ "$stem" = "$base" ] && { printf '%s' "$stem"; return 0; }
  for f in "$dir"/*.jsonl; do
    [ -f "$f" ] || continue
    other="$(basename "$f" .jsonl)"
    [ "$other" = "$base" ] && continue
    if [ "$(hook_agent_stem "$other")" = "$stem" ]; then
      printf '%s-%s' "$stem" "$(hook_short_hash "$base")"
      return 0
    fi
  done
  printf '%s' "$stem"
}

# True when the spool holds at least one item.
hook_spool_pending() {
  local dir f
  dir="$(hook_spool_dir)" || return 1
  for f in "$dir"/*.jsonl; do
    [ -f "$f" ] && return 0
  done
  return 1
}

# hook_adapter_land <raw-session-id> <translated-jsonl> <cwd> <stamp> <harness>
# v0.45 N4 - the ONE landing path for the codex/opencode/omp/grok capture
# adapters. They translate their harness-native transcript into Claude-shaped
# JSONL (first record = `adapter-meta`, whose `harness` is the enrich ladder's
# rung 1, so the harness survives the Rust-written envelope) and hand the
# result here. It is pushed through `kb sessions capture` (envelope + secrets
# scrub, never a bash-written HTML); on success this session's older spool item
# is dropped and any other pending items are replayed. On failure, or with no
# `kb`, the UNSCRUBBED translation is parked in the private spool (0700/0600,
# outside every corpus) for the next success / `--replay-spool`. NOTHING raw
# is ever written to the corpus. The replay covers EVERY session's items while
# the caller holds only its own session's lock, so the Rust writer (not this
# lock) refuses to publish a spooled snapshot over a fresher capture. Returns 0 = landed in the corpus, 1 = spooled,
# 2 = neither (stderr says why). Callers that only run inside a hook ignore it:
# a hook never fails a turn.
# Needs KB_SESSIONS_DIR; cwd/stamp/harness may be empty.
hook_adapter_land() {
  local sid="$1" tj="$2" cwd="${3:-}" stamp="${4:-}" harness="${5:-}" ccwd=""
  [ -d "$cwd" ] && ccwd="$cwd"
  # A harness hook often runs with a minimal PATH: probe the usual install
  # dirs (and KB_BIN_DIR) before concluding `kb` is absent.
  if hook_kb_in_path; then
    # A `kb` older than the plugin has no `--stamp`: retry once without it
    # (the capture then gets a now-stamped name) before giving up to the spool.
    local attempt extra=() base=(--transcript "$tj" --session-id "$sid")
    [ -n "$ccwd" ] && base+=(--cwd "$ccwd")
    for attempt in stamped plain; do
      extra=()
      if [ "$attempt" = stamped ]; then
        [ -n "$stamp" ] || continue
        extra=(--stamp "$stamp")
      fi
      if run_to "${KB_HOOK_LAND_SECS:-20}" kb sessions capture "${base[@]}" ${extra[@]+"${extra[@]}"} \
        --out "$KB_SESSIONS_DIR" >/dev/null 2>&1; then
        # The spooled snapshot of THIS session is now older than what landed.
        hook_spool_drop "$sid"
        if hook_spool_pending; then
          hook_spool_replay
        fi
        return 0
      fi
    done
  fi
  if hook_spool_put "$tj" "$sid" "$cwd" "$stamp" "$harness"; then
    echo "kb-hook-lib: ${harness:-adapter} capture failed - spooled session $sid for replay" >&2
    return 1
  fi
  echo "kb-hook-lib: ${harness:-adapter} capture failed and the transcript could not be spooled (session $sid)" >&2
  return 2
}

# --- capture locks (v0.45 OC) -----------------------------------------------
# Per-session cross-process exclusion for a capture adapter (kb-capture-omp.sh).
# A growing session is captured from several triggers (every turn end, a
# compaction, shutdown) and from several omp processes at once; the Rust writer
# publishes through ONE fixed `<out>.tmp` name, so two concurrent captures of a
# session interleave and a stale one can rename after a fresher one. The lock
# therefore wraps the whole convert + land sequence, keyed on the canonical
# path of the session file (NOT on a session id the caller supplied).
#   $KB_CAPTURE_LOCKS > $KB_CACHE_DIR/capture-locks >
#   $XDG_CACHE_HOME/kb/capture-locks > $HOME/.cache/kb/capture-locks

hook_capture_lock_dir() {
  if [ -n "${KB_CAPTURE_LOCKS:-}" ]; then
    printf '%s' "$KB_CAPTURE_LOCKS"
  elif [ -n "${KB_CACHE_DIR:-}" ]; then
    printf '%s/capture-locks' "$KB_CACHE_DIR"
  elif [ -n "${XDG_CACHE_HOME:-}" ]; then
    printf '%s/kb/capture-locks' "$XDG_CACHE_HOME"
  elif [ -n "${HOME:-}" ]; then
    printf '%s/.cache/kb/capture-locks' "$HOME"
  else
    return 1
  fi
}

# hook_unsaved_dir - where kb keeps what an agent stopped writing to its own
# session file: `<session key>.jsonl` (a copy omp can open, written by
# kb-omp.ts) and `<session key>.note` (key=value lines, for `kb doctor
# --hooks`). Private, like the spool.
hook_unsaved_dir() {
  if [ -n "${KB_UNSAVED_DIR:-}" ]; then
    printf '%s' "$KB_UNSAVED_DIR"
  elif [ -n "${KB_CACHE_DIR:-}" ]; then
    printf '%s/unsaved-sessions' "$KB_CACHE_DIR"
  elif [ -n "${XDG_CACHE_HOME:-}" ]; then
    printf '%s/kb/unsaved-sessions' "$XDG_CACHE_HOME"
  elif [ -n "${HOME:-}" ]; then
    printf '%s/.cache/kb/unsaved-sessions' "$HOME"
  else
    return 1
  fi
}

# hook_capture_key <path> - 24 hex of sha256(realpath). Fails (rc 1) when the
# path cannot be canonicalised or hashed: the caller then runs unlocked.
hook_capture_key() {
  local rp h
  rp="$(realpath -- "$1" 2>/dev/null || readlink -f -- "$1" 2>/dev/null)" || return 1
  [ -n "$rp" ] || return 1
  if command -v sha256sum >/dev/null 2>&1; then
    h="$(printf '%s' "$rp" | sha256sum)"
  elif command -v shasum >/dev/null 2>&1; then
    h="$(printf '%s' "$rp" | shasum -a 256)"
  else
    return 1
  fi
  [ -n "$h" ] || return 1
  printf '%s' "${h:0:24}"
}

# ---------------------------------------------------------------------------
# CAPFIX - Claude capture: one per-transcript lock, a detached worker, a typed
# content-free outcome. Used by kb-capture.sh (Stop / --worker) and
# kb-capture-throttle.sh (the detached mid-turn trigger).
# ---------------------------------------------------------------------------

# Absolute, because a hook may change directory before it uses it.
_hook_lib_dir="${BASH_SOURCE[0]%/*}"
[ "$_hook_lib_dir" != "${BASH_SOURCE[0]}" ] || _hook_lib_dir=.
case "$_hook_lib_dir" in
  '' | /*) ;;
  *) _hook_lib_dir="$(cd "$_hook_lib_dir" 2>/dev/null && pwd)" ;;
esac

# hook_detach_run <payload> <cmd...> - run cmd with <payload> on stdin, fully
# detached (own session when setsid exists, stdio to /dev/null) so the calling
# hook returns at once and the harness' hook deadline never reaches the child.
# KB_CAPTURE_SYNC=1 runs it inline instead (tests and diagnostics only).
hook_detach_run() {
  local payload="$1"
  shift
  if [ "${KB_CAPTURE_SYNC:-}" = 1 ]; then
    printf '%s' "$payload" | "$@"
    return 0
  fi
  if command -v setsid >/dev/null 2>&1; then
    { printf '%s' "$payload" | setsid "$@"; } </dev/null >/dev/null 2>&1 &
  else
    { printf '%s' "$payload" | "$@"; } </dev/null >/dev/null 2>&1 &
  fi
  disown 2>/dev/null || true
  return 0
}

# hook_gc_daily - once a day, start the removal of hook state nobody uses any
# more (`kb doctor --hooks --fix --gc-only`: old session markers, idle capture
# lock sets, empty temporary files), detached and at low priority. The hook only
# pays for reading the day stamp. A `kb` without the flag does nothing.
# KB_HOOK_GC=0 turns it off.
hook_gc_daily() {
  local dir day last="" low=()
  [ "${KB_HOOK_GC:-}" != 0 ] || return 0
  command -v kb >/dev/null 2>&1 || return 0
  dir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
  day="$(date +%Y-%m-%d)"
  [ -r "$dir/hooks-gc-day" ] && IFS= read -r last <"$dir/hooks-gc-day"
  [ "$last" != "$day" ] || return 0
  # Stamped first: a cleanup that fails is tried again tomorrow, not at every start.
  mkdir -p "$dir" 2>/dev/null && { printf '%s\n' "$day" >"$dir/hooks-gc-day"; } 2>/dev/null || return 0
  command -v nice >/dev/null 2>&1 && low+=(nice -n 19)
  command -v ionice >/dev/null 2>&1 && low+=(ionice -c 3)
  command -v timeout >/dev/null 2>&1 && low+=(timeout 600)
  hook_detach_run "" ${low[@]+"${low[@]}"} kb doctor --hooks --fix --gc-only
  return 0
}

# _hook_mtime <path> - epoch seconds, 0 when it is gone. GNU stat has an -f of
# its own (the file system, as text): only a number counts.
_hook_mtime() {
  local m
  m="$(stat -c %Y "$1" 2>/dev/null)" || m="$(stat -f %m "$1" 2>/dev/null)"
  case "$m" in '' | *[!0-9]*) m=0 ;; esac
  printf '%s' "$m"
}

# _hook_create <file> <text> - rc 0 only for the one caller that made the file:
# noclobber opens it with O_EXCL. `mkdir` cannot decide that everywhere: the one
# of uutils (Ubuntu since 25.10) looks first, and of two at once both succeed.
_hook_create() { (set -C && printf '%s' "$2" >"$1") 2>/dev/null; }

# _hook_lock_drop <lockdir> <pid> - remove the mkdir lock this pid holds.
_hook_lock_drop() {
  [ "$(cat "$1/pid" 2>/dev/null)" = "$2" ] || return 0
  rm -f "$1/pid"
  rmdir "$1" 2>/dev/null
}

# _hook_lock_break <lockdir> <pid> <mtime> - remove a left-behind mkdir lock.
# <pid> and <mtime> are what the caller read BEFORE it judged the lock dead: a
# holder that finished in between has removed it, and the directory there now is
# the next holder's. So one waiter at a time looks again and removes only what
# was judged. rc 1 = nothing removed.
_hook_lock_break() {
  local brk="$1.break" rc=1 mt
  if ! _hook_create "$brk" "$$"; then
    # A waiter killed half way leaves it behind; it lasts milliseconds.
    mt="$(_hook_mtime "$brk")"
    [ "$mt" = 0 ] || [ $(( $(date +%s) - mt )) -le 60 ] || rm -f "$brk"
    return 1
  fi
  if [ "$(cat "$1/pid" 2>/dev/null)" = "$2" ] && [ "$(_hook_mtime "$1")" = "$3" ]; then
    rm -f "$1/pid"
    rmdir "$1" 2>/dev/null && rc=0
  fi
  rm -f "$brk"
  return "$rc"
}

# hook_capture_lock_run <transcript> <wait_ms> <cmd...> - run cmd while holding
# the transcript's capture lock (the SAME key as hook_capture_key, so every
# capture of one transcript serializes: the read AND the publish sit inside the
# lock, so a slow capture can never publish older bytes after a newer one).
# rc 126 = the lock stayed busy for <wait_ms> (0 = try once); otherwise cmd's
# own rc. No lock dir / key = cmd runs unlocked. flock when present; else a lock
# directory, held by whoever creates its pid file and reclaimed when that owner
# is dead or it is older than 2x the detached budget (KB_CAPTURE_NO_FLOCK=1
# forces that path for tests). In both modes the owner is the SUBSHELL that runs
# cmd: a hook killed from outside leaves it at work, and the lock has to last as
# long as the capture does.
hook_capture_lock_run() {
  local tpath="$1" wait_ms="$2" ldir key base rc t0 stale lockd me pid mt
  shift 2
  case "$wait_ms" in '' | *[!0-9]*) wait_ms=0 ;; esac
  if ! ldir="$(hook_capture_lock_dir 2>/dev/null)" || ! key="$(hook_capture_key "$tpath" 2>/dev/null)" \
    || ! mkdir -p "$ldir" 2>/dev/null; then
    "$@"
    return $?
  fi
  chmod 700 "$ldir" 2>/dev/null || true
  base="$ldir/$key"
  if [ "${KB_CAPTURE_NO_FLOCK:-}" != 1 ] && command -v flock >/dev/null 2>&1; then
    (
      # Bounded: without a usable /dev/fd the test below never succeeds.
      for _ in 1 2 3 4 5; do
        exec 9>"$base.cap.lock" 2>/dev/null || exit 125
        if [ "$wait_ms" -le 0 ]; then
          flock -n 9 || exit 126
        else
          flock -w "$(hook_fmt_secs "$wait_ms")" 9 || exit 126
        fi
        # The cleanup may have removed the file between the open and the lock: a
        # lock on a removed file excludes nobody, so open the new one.
        [ /dev/fd/9 -ef "$base.cap.lock" ] && break
      done
      "$@" 9>&- # the lock lives in THIS subshell; the capture (and any orphan) must not inherit it
    )
    rc=$?
    [ "$rc" = 125 ] && { "$@"; return $?; }
    return "$rc"
  fi
  stale=$(( ${KB_CAPTURE_DETACHED_BUDGET_SECS:-120} * 2 ))
  lockd="$base.cap.lockd"
  t0="$(hook_now_ms)"
  (
    # bash 3.2 has no BASHPID; "$$" is the main shell in here.
    me="${BASHPID:-$(exec sh -c 'echo "$PPID"')}"
    while :; do
      if mkdir "$lockd" 2>/dev/null && _hook_create "$lockd/pid" "$me"; then
        trap '_hook_lock_drop "$lockd" "$me"' EXIT
        trap 'exit 143' TERM HUP INT
        "$@"
        exit $?
      fi
      pid="$(cat "$lockd/pid" 2>/dev/null)"
      mt="$(_hook_mtime "$lockd")"
      # mt 0: released a moment ago, so there is no lock to judge.
      if [ "$mt" != 0 ] && { { [ -n "$pid" ] && ! kill -0 "$pid" 2>/dev/null; } || [ $(( $(date +%s) - mt )) -gt "$stale" ]; }; then
        _hook_lock_break "$lockd" "$pid" "$mt" && continue
      fi
      [ $(( $(hook_now_ms) - t0 )) -lt "$wait_ms" ] || exit 126
      sleep 0.2 2>/dev/null || sleep 1
    done
  )
}

# --- capture intents --------------------------------------------------------
# A Stop that hands its capture to the detached worker first writes an INTENT,
# <capture-locks>/<key>.intent: "this transcript has turns no capture has read
# yet". It holds the session id, the transcript path, the cwd, the sessions
# corpus, the id of the kb terminal (if any) and a try count, never transcript
# or message text (0600, in the 0700 lock directory). The transcript itself is the harness' own file, so nothing
# raw is copied.
#   * Claimed (renamed to <key>.intent-run.<pid>) only under the capture lock and
#     BEFORE the transcript is read. So a worker that gets the lock and finds no
#     intent knows a capture that started later than its own Stop already covers
#     it, and leaves: stops that come close together cost one more capture.
#   * Removed when the capture landed, or when the raw transcript is in the
#     spool. A worker that was killed leaves its claimed file behind.
#   * hook_intent_sweep restarts what was left behind, from the next landed
#     capture of any session on this host and from the next session start.
#   * After HOOK_INTENT_MAX_TRIES killed workers the next one does not capture:
#     it records a failed capture and spools the transcript, like any failure.
HOOK_INTENT_MAX_TRIES=3

hook_intent_base() { # <transcript>
  local ldir key
  ldir="$(hook_capture_lock_dir 2>/dev/null)" && key="$(hook_capture_key "$1" 2>/dev/null)" || return 1
  printf '%s/%s' "$ldir" "$key"
}

_hook_intent_json() { # <transcript> <raw-session-id> <cwd> <tries>
  jq -cn --arg t "$1" --arg s "$2" --arg c "$3" --argjson n "$4" --arg o "${KB_SESSIONS_DIR:-}" \
    --arg m "${KB_CAPTURE_TERM:-}" --arg p "${KB_CAPTURE_PARENT:-}" \
    '{session_id: $s, transcript_path: $t, cwd: $c, sessions_dir: $o, tries: $n}
     + (if $m == "" then {} else {term: $m} end)
     + (if $p == "" then {} else {parent: $p} end)' 2>/dev/null
}

_hook_intent_write() { # <file> <json>
  [ -n "$2" ] || return 1
  (
    umask 077
    printf '%s\n' "$2" >"$1.tmp.$$" && mv -f "$1.tmp.$$" "$1" && exit 0
    rm -f "$1.tmp.$$"
    exit 1
  ) 2>/dev/null
}

# hook_intent_put <transcript> <raw-session-id> <cwd> [json] - rc 0 only when the
# intent is on disk; the caller must otherwise capture synchronously. <json> is
# the finished record (_hook_intent_json with 0 tries) of a caller that has it
# already: the end of a turn waits for this, so it starts as little as it can.
hook_intent_put() {
  local base dir
  base="$(hook_intent_base "$1")" || return 1
  dir="${base%/*}"
  [ -d "$dir" ] || { mkdir -p "$dir" && chmod 700 "$dir"; } 2>/dev/null || return 1
  _hook_intent_write "$base.intent" "${4:-$(_hook_intent_json "$1" "$2" "$3" 0)}"
}

# hook_intent_claim <transcript> <raw-session-id> <cwd> - call it holding the
# capture lock, before reading the transcript. rc 1 = nothing to claim. A file
# another pid claimed belongs to a worker that died or already failed: whoever
# holds the lock now captures for it too. Sets hook_intent_tries: which try of
# the claimed intent this is (0 = nothing claimed).
hook_intent_claim() {
  local base run f n found=1
  hook_intent_tries=0
  base="$(hook_intent_base "$1")" || return 1
  run="$base.intent-run.$$"
  for f in "$base".intent-run.* "$base.intent"; do
    [ -f "$f" ] || continue
    found=0
    [ "$f" = "$run" ] || mv -f "$f" "$run" 2>/dev/null
  done
  [ "$found" = 0 ] || return 1
  n="$(jq -r '.tries // 0' "$run" 2>/dev/null)"
  case "$n" in '' | *[!0-9]*) n=0 ;; esac
  hook_intent_tries=$((n + 1))
  _hook_intent_write "$run" "$(_hook_intent_json "$1" "$2" "$3" "$hook_intent_tries")"
  return 0
}

# hook_intent_done <transcript> - what this process claimed is taken care of.
hook_intent_done() {
  local base
  base="$(hook_intent_base "$1")" || return 0
  rm -f "$base.intent-run.$$" 2>/dev/null
  return 0
}

# hook_intent_release <transcript> - the capture failed and no copy was kept:
# leave what this process claimed for a later try, up to HOOK_INTENT_MAX_TRIES.
# A newer intent is never overwritten.
hook_intent_release() {
  local base run n
  base="$(hook_intent_base "$1")" || return 0
  run="$base.intent-run.$$"
  [ -f "$run" ] || return 0
  n="$(jq -r '.tries // 0' "$run" 2>/dev/null)"
  case "$n" in '' | *[!0-9]*) n="$HOOK_INTENT_MAX_TRIES" ;; esac
  [ "$n" -ge "$HOOK_INTENT_MAX_TRIES" ] || mv -n "$run" "$base.intent" 2>/dev/null
  rm -f "$run" 2>/dev/null
  return 0
}

# hook_intent_forget <transcript> - drop every intent of a transcript that no
# capture can land (refused over the cap) or that the spool now holds.
hook_intent_forget() {
  local base
  base="$(hook_intent_base "$1")" || return 0
  rm -f "$base.intent" "$base".intent-run.* 2>/dev/null
  return 0
}

# hook_intent_sweep <kb-capture.sh> - restart the OLDEST intent left behind, in a
# detached worker that sweeps again when it has landed: one at a time, never a
# burst. "Left behind" = older than the time an intent's own worker may still be
# waiting for the lock; taking one too early is harmless (the lock and the claim
# decide). Files of a gone transcript and unreadable ones are dropped. One whose
# path leads to another file than when it was written (a project directory that
# was moved and linked) is renamed to the key that path has now: a worker looks
# there, and an intent no worker finds would be the oldest for ever. One that
# used up its tries is restarted too: its worker gives it up under the lock, with
# a failed record (kb-capture.sh capture_locked), so a last try that is still
# running keeps its file.
hook_intent_sweep() {
  local script="$1" dir f m n t now min base best="" best_m=0
  dir="$(hook_capture_lock_dir 2>/dev/null)" || return 0
  [ -d "$dir" ] || return 0
  now="${EPOCHSECONDS:-$(date +%s)}"
  min="${KB_CAPTURE_DETACHED_BUDGET_SECS:-120}"
  case "$min" in '' | *[!0-9]*) min=120 ;; esac
  min=$((min * 2 / 5))
  for f in "$dir"/*.intent "$dir"/*.intent-run.*; do
    [ -f "$f" ] || continue
    case "$f" in *.tmp.*) continue ;; esac
    m="$(stat -c %Y "$f" 2>/dev/null || stat -f %m "$f" 2>/dev/null)" || continue
    [ $((now - m)) -ge "$min" ] || continue
    t="$(jq -r '.transcript_path // empty' "$f" 2>/dev/null)"
    if [ -z "$t" ] || [ ! -f "$t" ]; then
      rm -f "$f" 2>/dev/null
      continue
    fi
    if base="$(hook_intent_base "$t")" && [ "${f%.intent*}" != "$base" ]; then
      if [ -f "$base.intent" ]; then # it stands for the same transcript
        rm -f "$f" 2>/dev/null
        continue
      fi
      mv -n "$f" "$base.intent" 2>/dev/null || continue
      f="$base.intent"
    fi
    if [ -z "$best" ] || [ "$m" -lt "$best_m" ]; then best="$f"; best_m="$m"; fi
  done
  [ -n "$best" ] || return 0
  n="$(cat "$best" 2>/dev/null)"
  [ -n "$n" ] || return 0
  # Into the corpus of the session it belongs to, not of the one that sweeps.
  t="$(jq -r '.sessions_dir // empty' "$best" 2>/dev/null)"
  hook_detach_run "$n" env KB_SESSIONS_DIR="${t:-${KB_SESSIONS_DIR:-}}" bash "$script" --worker --nowait --intent
  return 0
}

# hook_capture_state_file <raw-session-id> - the host-local outcome marker
# (read by `kb doctor --hooks` only; the daemon learns the outcome from a
# status beat, never from this file).
hook_capture_state_file() {
  printf '%s/kb/capture-state-%s' "${XDG_CACHE_HOME:-$HOME/.cache}" "$(hook_sid_key "$1")"
}

# hook_capture_marker_get <file> <key> - one value from a marker ('' when absent).
hook_capture_marker_get() {
  local line
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "$2="*)
        printf '%s' "${line#*=}"
        return 0
        ;;
    esac
  done 2>/dev/null <"$1"
  return 0
}

# hook_capture_record <raw-session-id> <transcript> <state> <reason> <bytes> <duration_ms> [cwd]
# state ok|refused|failed; reason over_cap|timeout|error ('' for ok). Writes the
# marker (tmp + rename) and sends ONE typed status beat on a change INTO
# refused/failed or on the first ok after one - never on a routine ok. Content
# free by construction: only the closed state/reason words, a byte count and an
# epoch ever leave this function, and stderr of the capture is never read.
hook_capture_record() {
  local raw_sid="$1" tpath="$2" state="$3" reason="$4" bytes="$5" dur="$6" cwd="${7:-}"
  local f prev_state="" prev_reason="" now beat body
  now="${EPOCHSECONDS:-$(date +%s 2>/dev/null)}"
  [ -n "$now" ] || now=0
  f="$(hook_capture_state_file "$raw_sid")"
  if [ -r "$f" ]; then
    prev_state="$(hook_capture_marker_get "$f" state)"
    prev_reason="$(hook_capture_marker_get "$f" reason)"
  fi
  if [ -d "${f%/*}" ] || mkdir -p "${f%/*}" 2>/dev/null; then
    {
      printf 'state=%s\nreason=%s\nbytes=%s\nat=%s\nduration_ms=%s\ntranscript=%s\n' \
        "$state" "$reason" "$bytes" "$now" "$dur" "$tpath"
    } >"$f.$$.tmp" 2>/dev/null && mv -f "$f.$$.tmp" "$f" 2>/dev/null
    [ ! -e "$f.$$.tmp" ] || rm -f "$f.$$.tmp" 2>/dev/null
  fi
  beat=0
  case "$state" in
    refused | failed) { [ "$prev_state" != "$state" ] || [ "$prev_reason" != "$reason" ]; } && beat=1 ;;
    ok) case "$prev_state" in refused | failed) beat=1 ;; esac ;;
  esac
  [ "$beat" = 1 ] || return 0
  [ "${KB_BEAT:-}" != 0 ] || return 0
  [ -f "$_hook_lib_dir/kb-beat.sh" ] || return 0
  command -v jq >/dev/null 2>&1 || return 0
  body="$(jq -cn --arg sid "$raw_sid" --arg cwd "$cwd" --arg state "$state" --arg reason "$reason" \
    --arg bytes "$bytes" --argjson at "$now" \
    '{session_id: $sid}
     + (if $cwd != "" then {cwd: $cwd} else {} end)
     + {status: {capture: ({state: $state, at: $at}
         + (if $reason != "" then {reason: $reason} else {} end)
         + (if ($bytes | test("^[0-9]+$")) and $state != "ok" then {bytes: ($bytes | tonumber)} else {} end))}}' 2>/dev/null)" || return 0
  [ -n "$body" ] || return 0
  printf '%s' "$body" | KB_STATUS_MIN_INTERVAL_SECS=0 bash "$_hook_lib_dir/kb-beat.sh" claude status >/dev/null 2>&1 || true
  return 0
}

# jq functions of the size guard in kb-wake.sh and kb-recall.sh (WAKEBUDGET).
# No single quote may appear in this text.
#   units               length in UTF-16 units, as JavaScript counts: an emoji is 2
#   lines_within($n)    the leading lines that fit in $n units
#   fit_posts($room; $intro)
#       a text that ends with a slate digest, shortened to $room units. Posts stay
#       or go WHOLE (a line that starts with five spaces continues its post), and
#       a last line counts the ones that went. What asks for an action stays
#       longest: HAND, then answers to the own asks, WARN, TAKE, NOW, and last the
#       lines that only count. The NOW lines a digest repeats at its end always
#       go. All before the first post is one piece; when that does not fit, the
#       result is the last line alone, which starts with $intro.
# shellcheck disable=SC2034 # read by the hooks that source this file
HOOK_FIT_JQ='
  def units: length + ([explode[] | select(. > 65535)] | length);
  def lines_within($n):
    reduce split("\n")[] as $l ({left: ($n + 1), out: [], full: false};
      ($l | units + 1) as $c
      | if .full or $c > .left then .full = true
        else .left -= $c | .out += [$l] end)
    | .out | join("\n") | sub("\n+\\z"; "");
  def cut_line($intro):
    . as $gone
    | [ ("HAND", "ASK", "WARN", "TAKE", "NOW") as $k
        | ([$gone[] | select(.k == $k) | .count] | add // 0)
        | select(. > 0)
        | "\(.) \($k)" + (if $k == "ASK" then " (yours, answered)" else "" end) ]
    | if length == 0 then "\($intro) to fit: run `kb slate open` for the rest."
      else "\($intro) to fit. Not shown: \(join(", ")). Run `kb slate open` for the rest."
      end;
  def fit_posts($room; $intro):
    reduce split("\n")[] as $l ({sec: 0, seen: {}, out: [{p: 0, sec: 0, lines: []}]};
      if $l == "" then
        .sec += 1 | if (.out | length) == 1 then .out[0].lines += [""] else . end
      elif $l | startswith("     ") then .out[-1].lines += [$l]
      else
        ([$l | capture("^(?<k>NOW|WARN|HAND|ASK|TAKE) .*?#(?<n>[0-9]+)")] | first) as $post
        | if $post then
            (if $post.k == "NOW" and .seen[$post.n] then "repeat" else $post.k end) as $k
            | .seen[$post.n] = true
            | .out += [{k: $k, sec, lines: [$l],
                p: ({HAND: 1, ASK: 2, WARN: 3, TAKE: 4, NOW: 5}[$k] // 6)}]
          elif (.out | length) == 1 then .out[0] |= (.lines += [$l]) | .out[0].sec = .sec
          else .out += [{p: 6, sec, lines: [$l]}] end
      end)
    | [ .out | to_entries[] | .value + {i: .key}
        | .text = (.lines | join("\n") | sub("\n+\\z"; ""))
        # Short posts may share one entry: each has its own "#12 [who age]".
        | .count = ([1, ([.text | scan("#[0-9]+ \\[")] | length)] | max)
        | select(.text != "" and .k != "repeat") ] as $all
    | reduce ($all | sort_by(.p, .i))[] as $e
        ({left: ($room - ($all | cut_line($intro) | units)), in: [], full: false};
         ($e.sec | tostring) as $s
         | (($e.text | units) + 1 + (if .open[$s] then 0 else 1 end)) as $c
         | if .full then .
           elif $c <= .left then .left -= $c | .open[$s] = true | .in += [$e]
           elif $e.p == 0 then .full = true
           else . end)
    | (.in | sort_by(.i)) as $in
    | ($all - $in | cut_line($intro)) as $last
    | reduce $in[] as $e ({text: "", sec: null};
        .text += (if .sec == null or .sec == $e.sec then "" else "\n" end) + $e.text + "\n"
        | .sec = $e.sec)
    | .text + $last;
'
