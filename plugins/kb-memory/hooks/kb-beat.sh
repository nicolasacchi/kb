#!/usr/bin/env bash
# kb-beat.sh — LSC-3 push collection layer: reports one session lifecycle
# EVENT to the kb daemon's live-sessions beat route. Design:
# docs/research/kb-live-sessions-cockpit-2026-08.html §4 (collection,
# harness by harness) + §5 (the wire contract) + §11 (hook-latency /
# beat-volume risk list).
#
# One script, all five harnesses. The harness + the ALREADY-MAPPED
# canonical event name arrive as argv — the mapping from each harness's
# own hook/event vocabulary lives in the CALLER (hooks.json, codex's
# ~/.codex/hooks.json, opencode's plugin `event`
# handler), not here:
#
#   kb-beat.sh <harness> <event> [phase]
#   kb-beat.sh claude turn_end
#   kb-beat.sh claude tool start      (kb-beat-pretool.sh only)
#
# The optional third argument is honoured ONLY as `start` on a `tool` event: a
# tool-START beat (Claude PreToolUse) that carries `detail.tool` (the tool
# NAME, capped at 64 bytes; `tool_input` is never read) and `detail.phase`
# ("start"). Any other third argument is ignored and the body is exactly the
# two-argument one.
#
# THE DISCIPLINE (design §5): a beat reports an EVENT, never a STATE.
# event is one of start|prompt|tool|turn_end|blocked|unblocked|end — this
# script must NEVER emit "waiting"/"working"/any derived state. The
# daemon (next phase) derives state from the event stream; blurring that
# split defeats the whole design.
#
# NON-NEGOTIABLE (design §11 risk list):
#   1. Fire-and-forget — the curl runs in a background subshell, fully
#      detached from this process's stdio, so a caller that waits on pipe
#      closure (Claude Code's hook runner, opencode's node child_process)
#      is never blocked on it. This script itself returns almost
#      immediately either way.
#   2. Hard timeout — curl gets --max-time 2 --connect-timeout 1.
#   3. Unconditional exit 0 — no curl, no jq, no token, daemon down,
#      route 404 (it does not exist until the next phase — that is WHY
#      this is safe to ship now), or malformed payload may ever fail a
#      turn.
#   4. Opt-out + no-op-by-default where kb is not set up — KB_BEAT=0 is
#      the kill switch; absent KB_SESSIONS_DIR (kb not configured for
#      this project — the SAME gate every capture hook in this dir
#      already uses) is a silent no-op.
#   5. No stdout/stderr noise — hooks share the operator's terminal.
#   6. Nothing private on a command line — any local user can read the
#      process list, so the token, the beat body and every free-text field
#      (last answer, first prompt, title, reason, request) reach curl and jq
#      through a pipe, never as an argument.
#
# Env:
#   KB_BEAT=0                    kill switch — exit 0, send nothing.
#   KB_SESSIONS_DIR              required; same "kb is set up here" gate
#                                 kb-capture.sh / kb-capture-throttle.sh
#                                 already use (a beat needs no sessions
#                                 dir of its own — this only signals kb IS
#                                 configured for the project).
#   KB_DAEMON_URL                daemon base URL, same default+override
#                                 convention as kb-wake.sh/kb-recall.sh
#                                 (default http://127.0.0.1:4000). The token
#                                 is sent only to a loopback URL or to the one
#                                 stored in ${XDG_CONFIG_HOME:-~/.config}/kb/
#                                 daemon-url (kb-hook-lib.sh hook_daemon_init);
#                                 any other URL gets the beat without it.
#   KB_TERM_DAEMON_URL           the daemon of the terminals, when they have one
#                                 of their own (kb-hook-lib.sh hook_term_split):
#                                 the same beat goes there TOO, with the token of
#                                 KB_TERM_TOKEN_FILE. Loopback only.
#   KB_BEAT_PATH                 beat route path (default
#                                 /api/sessions/beat). NOTE: the design
#                                 doc's canonical route is kb-scoped —
#                                 POST /api/kb/{kb}/sessions/beat — but a
#                                 hook has no kb-name env to hand it (only
#                                 KB_SESSIONS_DIR, a filesystem path), and
#                                 the phase brief that commissioned this
#                                 script names the unscoped path. Left
#                                 overridable so the next phase (which
#                                 lands the actual route) can repoint this
#                                 without touching the script. A value that
#                                 does not start with "/" is ignored: appended
#                                 to the base URL it could change the host.
#   KB_BEAT_CONTENT=0            omit `last_line` (Claude Stop's /
#                                 omp session_stop's last_assistant_message) even when
#                                 available. Also sends NO free text at all: a
#                                 blocked beat's `detail.request` shrinks to kind +
#                                 tool (no summary / question / options), and
#                                 `first_prompt` and `title` are never sent.
#   KB_BEAT_LEASE_SECS           lease_secs sent with every beat (default
#                                 900 — design §5's own example value).
#   KB_BEAT_PATHS=0              omit `detail.tool` / `detail.paths` /
#                                 `detail.root` / `detail.project` (the
#                                 write-tool file-presence fields, Claude
#                                 PostToolUse Edit|Write|MultiEdit|
#                                 NotebookEdit only) even when available.
#   KB_BEAT_BACKGROUND=0         omit `detail.background` (Claude Stop's
#                                 `background_tasks`, or omp's counts of
#                                 in-flight subagents and background shells,
#                                 by closed bucket) even when available.
#   (blocked, claude) a Notification of type permission_prompt |
#                                 elicitation_dialog | elicitation_url_dialog
#                                 beats `blocked`; elicitation_complete |
#                                 elicitation_response beat `unblocked` while an MCP
#                                 form is open; any other type sends nothing.
#   (blocked, claude + omp) a hook-built `kb_request` object on stdin
#                                 ({kind permission|question|plan, tool?, summary?,
#                                 question?, options?}) is re-validated and re-capped
#                                 here and sent as `detail.request`; a malformed one is
#                                 dropped and the beat still sends. A claude input whose
#                                 hook_event_name is PermissionRequest, or that carries a
#                                 valid kb_request, passes the Notification filter below.
#                                 kb_request is read on a blocked beat only.
#   (blocked + unblocked, claude + omp) which question it is about: `detail.agent`
#                                 (claude: the subagent that asks; absent = the main
#                                 thread) and `detail.call` (from `kb_call` on stdin:
#                                 claude <tool>:<hash of the input>, omp
#                                 <kind>:<id>; an MCP form is elicitation:-).
#                                 `unblocked` says how much is over in `detail.scope`:
#                                 "call" or "agent" (`kb_scope`); without it, all.
#                                 Claude's permission_prompt Notification comes about 6 s
#                                 after the PermissionRequest hook told the same
#                                 question, so it carries `detail.confirm: true`.
#   (turn_end, claude + omp) `detail.stopped: true` = a person ended the turn: claude's
#                                 Interrupt event with source user, or `kb_stopped` from
#                                 the omp extension. Interrupt runs instead of Stop; it
#                                 has no last answer and starts no other work here.
#   (turn_end, claude + omp) a turn that ended in an error sends `detail.failed`:
#                                 {why limit|server|other, until? (unix seconds, in
#                                 the future, at most 8 days away)}. omp's extension
#                                 builds it as `kb_failed` on stdin, re-validated
#                                 here (a malformed one is dropped and the beat still
#                                 sends); for claude it is read from the StopFailure
#                                 input, which runs instead of Stop. The error text is
#                                 never sent, and StopFailure sends no last_line.
#   (prompt, claude) a prompt that is a LOCAL built-in command (compact clear cost
#                                 status config model help mcp permissions memory doctor
#                                 hooks ide terminal-setup theme bashes tasks) posts
#                                 nothing; any other prompt, skills and custom commands
#                                 included, posts as usual (DISPSLASH2).
#   (precompact, claude) argv-only, never on the wire: a MANUAL trigger leaves a
#                                 10-minute marker; the next SessionStart source=compact
#                                 then posts `turn_end` instead of `start` (DISPSLASH2).
#   (prompt, claude) the FIRST prompt of a session also sends a top-level
#                                 `first_prompt` (one line, <=70 chars; a marker under
#                                 the hook cache, cleared at start/end).
#   (status) a top-level `title` (statusLine session_name / omp's title slot) rides
#                                 the status beat as a top-level `title` (<=70 chars).
#   (tool start) KB_BEAT_TOOLS / KB_BEAT_TOOLS_MIN_INTERVAL_SECS are read by
#                                 kb-beat-pretool.sh, not here.
#   (status) `kb-beat.sh <harness> status` is the ONE producer entry for the typed
#                                 `status` beat (model, provider, context_pct,
#                                 cost_usd, permission_mode, branch, and the plan
#                                 windows rate_limits). stdin is
#                                 {session_id, cwd?, status:{...}}; the
#                                 statusLine tee (kb-status-tee.sh) and the omp
#                                 extension both call it. Sends are floored and
#                                 deduped through a per-session marker: a status
#                                 whose fields already match what was last sent
#                                 is skipped (resent after
#                                 KB_STATUS_REFRESH_SECS, default 120), and a
#                                 change inside KB_STATUS_MIN_INTERVAL_SECS
#                                 (default 5) is held for the next call.
#                                 KB_STATUS_NOW overrides the epoch (tests).
#                                 Claude prompt / turn_end beats whose hook
#                                 input carries `permission_mode` also send ONE
#                                 companion status {permission_mode, branch}
#                                 through the same marker (KB_BEAT_COMPANION_LOG
#                                 receives its dry-run body, never stdout).
#   (resend, omp) the extension says again how a session stands, to a daemon
#                                 that has restarted since: argv event `resend`, stdin
#                                 as for the event it names in `resent_event`
#                                 (prompt | turn_end | blocked), plus `resent_at`, the
#                                 unix second that event happened. The wire event is
#                                 `resend` with `resent_event` and the ORIGINAL `at`: a
#                                 daemon that does not know it refuses it, and none
#                                 takes it for something new.
#   (start, omp) `came_from` {session_id, kind}: the session omp made this one out
#                                 of (kb-omp.ts reads it in the header of the file);
#                                 rides the start beat as a top-level `came_from`.
#   KB_BEAT_AT                   internal: the UTC second a tool call happened, set
#                                 by the two tool-call gates, which send detached
#                                 (kb-hook-lib.sh hook_beat_detached). Becomes `at` of
#                                 a `tool` beat; ignored on every other event.
#   KB_BEAT_AT_MS                internal: the unix millisecond the event happened, set
#                                 by the script (or omp) that saw it first; `at_ms`
#                                 of every beat but status. A question and its answer
#                                 travel in processes of their own, and this says which
#                                 came first. Without it: when this script started.
#   KB_SAVE_CHECK=0              do not watch whether the transcript still grows
#                                 (claude prompt / turn_end, beat_save_watch).
#   KB_BEAT_STATUS=0             disable every status send (tee, companion, omp).
#   KB_BEAT_DRYRUN=1             print the JSON body to stdout INSTEAD of
#                                 posting; no backgrounding, no curl. The
#                                 test harness's only hook into this
#                                 script (tests/test-beat.sh) and a handy
#                                 manual sanity check.
set -u

# --- kill switch + kb-not-configured no-op — before ANY I/O. ---------------
case "${KB_BEAT:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
[ -n "${KB_SESSIONS_DIR:-}" ] || exit 0
command -v curl >/dev/null 2>&1 || exit 0
command -v jq >/dev/null 2>&1 || exit 0

_us="${EPOCHREALTIME:-}" _us="${_us/[.,]/}"
started_ms="${_us:0:13}"

harness="${1:-}"
event="${2:-}"
phase_arg="${3:-}"
[ -n "$harness" ] && [ -n "$event" ] || exit 0

# `$(<...)` needs no process, but opening /dev/stdin fails on a socket, which is
# what a Node harness hands its hooks. A failed open consumes nothing, so cat
# then reads it all.
input=""
{ input="$(</dev/stdin)"; } 2>/dev/null || true
[ -n "$input" ] || input="$(cat 2>/dev/null)" || input=""
[ -n "$input" ] || exit 0

# jq_field <filter> <json> — best-effort extraction; never fails the
# caller (a bad filter or malformed JSON just yields empty stdout).
jq_field() {
  printf '%s' "$2" | jq -r "$1" 2>/dev/null
}

# beat_repo_identity — sets detail_root / detail_project for $cwd. Computed
# ONCE per (session, cwd): the answer is cached in a three-line file under the
# cache dir (line 1 = worktree root, line 2 = project = basename of the MAIN
# checkout, so every worktree of one repo shares a project label, line 3 =
# worktree = basename of the root when it is a LINKED worktree, else empty). Outside git
# it falls back to the cwd and its basename. Every git call is bounded (1s) and
# any failure degrades to the fallback — it can never fail the hook.
beat_repo_identity() {
  local cdir key f top common main_top
  cdir="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
  key="$(printf '%s' "$session_id" | tr -c 'A-Za-z0-9_-' '_')"
  key="${key:0:40}-$(printf '%s\n%s' "$session_id" "$cwd" | cksum | cut -d' ' -f1)"
  f="$cdir/beat-repo2-$key"
  if [ -r "$f" ]; then
    { IFS= read -r detail_root; IFS= read -r detail_project; IFS= read -r detail_worktree; } <"$f" 2>/dev/null || true
  fi
  if [ -z "$detail_root" ] || [ -z "$detail_project" ]; then
    detail_root=""
    detail_project=""
    detail_worktree=""
    if command -v git >/dev/null 2>&1; then
      top="$(_beat_t1 git -C "$cwd" rev-parse --show-toplevel 2>/dev/null)" || top=""
      common="$(_beat_t1 git -C "$cwd" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || common=""
      if [ -n "$top" ]; then
        detail_root="$top"
        if [ -n "$common" ]; then
          common="${common%/}"
          main_top="$(dirname "$common")"
          detail_project="$(basename "$main_top")"
          # A LINKED worktree (its top-level is not the main checkout):
          # name it by basename, never a path.
          [ "$top" = "$main_top" ] || detail_worktree="$(basename "$top")"
        else
          detail_project="$(basename "$top")"
        fi
      fi
    fi
    if [ -z "$detail_root" ] || [ -z "$detail_project" ]; then
      detail_root="${cwd%/}"
      [ -n "$detail_root" ] || detail_root="/"
      detail_project="$(basename "$cwd")"
      detail_worktree=""
    fi
    if mkdir -p "$cdir" 2>/dev/null; then
      printf '%s\n%s\n%s\n' "$detail_root" "$detail_project" "$detail_worktree" >"$f.$$" 2>/dev/null \
        && mv -f "$f.$$" "$f" 2>/dev/null
      rm -f "$f.$$" 2>/dev/null
    fi
  fi
  return 0
}

_beat_t1() {
  if command -v timeout >/dev/null 2>&1; then timeout 1 "$@"; else "$@"; fi
}

# --- every short field of the payload, in ONE jq. -----------------------------
# Joined by the ASCII unit separator; an absent field is ''. A trailing newline
# is dropped, as a command substitution per field would. The long fields (the
# answer, the prompt) and the structured ones are read where they are used.
in_sid="" in_cwd="" in_model="" in_tool="" in_tpath="" in_agent=""
in_trigger="" in_source="" in_pmode="" in_ntype="" in_gtype="" in_hook_event="" in_message="" in_reason=""
in_failed="" in_resent="" in_resent_at="" in_call="" in_scope="" in_stopped="" in_from="" in_from_kind=""
_fields="$(printf '%s' "$input" | jq -r '
  def tidy: gsub("\u001f"; "") | sub("\n+\\z"; "");
  def raw: if . == null or . == false then "" elif type == "string" then tidy else (tostring | tidy) end;
  def str: if type == "string" then tidy else "" end;
  [ (.session_id // .sessionId | raw), (.cwd | raw), (.model | raw), (.tool_name // .toolName | str),
    (.transcript_path | raw), (.agent_id | raw), (.trigger | str), (.source | str),
    (.permission_mode | str), (.notification_type | raw),
    (.notificationType // .notification_type | raw), (.hook_event_name | raw),
    (.message | raw), (.message // .matcher // .action | raw),
    (if (.kb_failed | type) == "object" then "1" else "" end),
    (.resent_event | str),
    (.resent_at | if type == "number" and . == floor and . >= 1000000000 and . <= 9999999999
      then todate else "" end),
    (.kb_call | str), (.kb_scope | str), (if .kb_stopped == true then "1" else "" end),
    (.came_from | if type == "object" then (.session_id | str), (.kind | str) else "", "" end), "" ]
  | join("\u001f")' 2>/dev/null)" || true
# Not a JSON object: nothing to send. A read of the empty text would put its
# newline into the first field.
[ -n "$_fields" ] || exit 0
IFS=$'\x1f' read -r -d '' in_sid in_cwd in_model in_tool in_tpath in_agent in_trigger in_source \
  in_pmode in_ntype in_gtype in_hook_event in_message in_reason in_failed in_resent in_resent_at \
  in_call in_scope in_stopped in_from in_from_kind _ <<<"$_fields" || true

# A resend is built as the event it says again; only its wire name and `at` differ.
resent_event=""
if [ "$event" = "resend" ]; then
  [ "$harness" = "omp" ] && [ -n "$in_resent_at" ] || exit 0
  case "$in_resent" in prompt | turn_end | blocked) ;; *) exit 0 ;; esac
  resent_event="$in_resent"
  event="$in_resent"
fi

# --- session_id — per-harness, reusing each existing capture adapter's ----
# own extraction rather than re-deriving it.
session_id=""
case "$harness" in
  codex)
    # kb-capture-codex.sh's own preference: the rollout's OWN
    # session_meta.payload.id is the canonical id (ground truth, the same
    # #11 preference ladder every harness's capture pipeline follows) —
    # not whatever the hook payload itself might claim. The rollout is
    # named by .transcript_path, exactly as kb-capture-codex.sh reads it.
    if [ -n "$in_tpath" ] && [ -f "$in_tpath" ]; then
      _meta_line=""
      IFS= read -r _meta_line 2>/dev/null <"$in_tpath" || true
      session_id="$(jq_field 'select(.type == "session_meta") | .payload.id // empty' "$_meta_line")"
    fi
    # Early-lifecycle codex events (start/prompt) may fire before the
    # rollout carries a session_meta line yet, or the hook payload may
    # simply not include .transcript_path for them — fall back to a bare
    # .session_id if the payload happens to carry one.
    [ -n "$session_id" ] || session_id="$in_sid"
    ;;
  *)
    # claude, opencode (the plugin normalizes its
    # own event shape to this same {session_id, cwd, ...} contract before
    # piping stdin here — see the hooks README's opencode registration
    # note), and grok (best-effort — no live-verified push-hook payload
    # shape is live-verified; the README documents the grok hook file)
    # all carry .session_id directly.
    # grok's hook payload is camelCase (`sessionId`, `toolName`, `toolInput`),
    # carrying Claude's `hook_event_name` beside its own; accept both spellings.
    session_id="$in_sid"
    ;;
esac
[ -n "$session_id" ] || exit 0

# Claude's StopFailure runs instead of Stop when an API error ended the turn. One
# that names an agent is about a subagent: the session's own turn goes on.
_beat_stop_failure=0
if [ "$harness" = "claude" ] && [ "$event" = "turn_end" ] && [ "$in_hook_event" = "StopFailure" ]; then
  [ -z "$in_agent" ] || exit 0
  _beat_stop_failure=1
fi

# Claude's Interrupt runs instead of Stop when somebody or something cut the main
# thread's turn off.
_beat_interrupt=0
if [ "$harness" = "claude" ] && [ "$event" = "turn_end" ] && [ "$in_hook_event" = "Interrupt" ]; then
  [ -z "$in_agent" ] || exit 0
  _beat_interrupt=1
  in_stopped=""
  case "$in_source" in '' | user) in_stopped=1 ;; esac
fi

cwd="$in_cwd"
model="$in_model"

# The shared lib is sourced fail-open (and BEFORE the last_line block, which
# needs hook_last_line_harness): without it the helpers below are undefined and
# each caller falls back to its literal harness test.
_beat_dir="${BASH_SOURCE[0]%/*}"
[ "$_beat_dir" != "${BASH_SOURCE[0]}" ] || _beat_dir=.
if [ -r "$_beat_dir/kb-hook-lib.sh" ]; then
  . "$_beat_dir/kb-hook-lib.sh" 2>/dev/null || true
fi

# An MCP form was answered, or its page is done: over, if kb was told of one.
if [ "$harness" = "claude" ] && [ "$event" = "blocked" ]; then
  case "$in_ntype" in
    elicitation_complete | elicitation_response)
      command -v hook_asks >/dev/null 2>&1 \
        && hook_asks "${XDG_CACHE_HOME:-$HOME/.cache}/kb/beat-blocked-$(hook_sid_key "$session_id")" form || exit 0
      event=unblocked in_agent="$ASK_AGENT" in_call="$ASK_CALL" in_scope="$ASK_SCOPE"
      ;;
  esac
fi

# DISPSLASH2: PreCompact is an argv-only word of this script, NEVER sent on the
# wire. A MANUAL compaction leaves a short-lived per-session marker; the
# SessionStart(source=compact) that follows it posts `turn_end` instead of
# `start` (a compaction run by the user is not a turn the agent is still
# holding, and no Stop follows it). An auto-compact (mid-turn) leaves no marker.
_cache_kb="${XDG_CACHE_HOME:-$HOME/.cache}/kb"
if [ "$event" = "precompact" ]; then
  if [ "$harness" = "claude" ] && command -v hook_sid_key >/dev/null 2>&1 \
     && [ "$in_trigger" = "manual" ] \
     && mkdir -p "$_cache_kb" 2>/dev/null; then
    date +%s >"$_cache_kb/compact-manual-$(hook_sid_key "$session_id")" 2>/dev/null || true
  fi
  exit 0
fi

# DISPSLASH2: a prompt that is one of the harness's LOCAL built-in commands runs
# no model turn and no Stop follows, so it must not read as "the agent holds the
# ball". Closed list, each name checked against the Claude Code commands
# reference; skills, custom commands and any other `/name` still post `prompt`.
if [ "$harness" = "claude" ] && [ "$event" = "prompt" ]; then
  _slash_cmd="$(printf '%s' "$input" | jq -r '
    (.prompt | if type == "string" then . else "" end)
    | capture("^/(?<c>[A-Za-z0-9_-]+)(\\s|$)")? | .c | ascii_downcase' 2>/dev/null)" || _slash_cmd=""
  case "$_slash_cmd" in
    compact | clear | cost | status | config | model | help | mcp | permissions | memory \
      | doctor | hooks | ide | terminal-setup | theme | bashes | tasks) exit 0 ;;
  esac
fi

# last_line — Claude Stop and omp session_stop (hook_last_line_harness):
# .last_assistant_message, capped at 240 chars, opt-out via KB_BEAT_CONTENT=0.
# omp's extension sends a STRING built from the text blocks only. On StopFailure
# the same key holds the error text, so it is not read.
_beat_last_line_ok=0
if command -v hook_last_line_harness >/dev/null 2>&1; then
  hook_last_line_harness "$harness" && _beat_last_line_ok=1
elif [ "$harness" = "claude" ]; then
  _beat_last_line_ok=1
fi
last_line=""
if [ "$_beat_last_line_ok" -eq 1 ] && [ "$event" = "turn_end" ] \
   && [ "$_beat_stop_failure$_beat_interrupt" = 00 ] && [ "${KB_BEAT_CONTENT:-}" != "0" ]; then
  last_line="$(jq_field '.last_assistant_message // empty' "$input")"
  last_line="${last_line:0:240}"
fi

# detail.background — Claude Stop (AH7) and omp session_stop (BPH-S4: the
# extension's own counts, `.background_agents` and `.background_shells`). A Claude session whose turn
# ended while background agents were still running read as "waiting on you"
# in the cockpit and the header chip. This is an ATTRIBUTE of the turn_end
# event, counts by closed bucket only. `description`/`command` are free shell
# text and `id`/`agent_type`/`server`/`tool`/`name` are never read — the same
# posture as this file's `tool_input` rule. Claude drops finished tasks from
# the array, so no status filter is needed. Default is the literal `null`: an
# empty --argjson would make the body builder fail and drop the whole beat.
detail_background=null
detail_background_known=false
if [ "$event" = "turn_end" ] && [ "${KB_BEAT_BACKGROUND:-}" != "0" ]; then
  case "$harness" in
    claude)
      # The array says "nothing runs" too, when it is there and every entry has a
      # type: `background_known: true`. No array (an interrupt, a failed turn, an
      # older Claude) says nothing. A flag of that name in the input is not read.
      _bg_said="$(printf '%s' "$input" | jq -r '
        def cap: if . > 99 then 99 else . end;
        (.background_tasks) as $t
        | (($t | type) == "array"
           and all($t[]; type == "object" and (.type | type) == "string")) as $known
        | (if ($t | type) != "array" then null else
            [ $t[] | select(type == "object") | .type | select(type == "string")
              | if . == "subagent" or . == "workflow" or . == "teammate" then "agent"
                elif . == "shell" then "shell" else "other" end ] as $b
            | { agent: ([$b[] | select(. == "agent")] | length | cap),
                shell: ([$b[] | select(. == "shell")] | length | cap),
                other: ([$b[] | select(. == "other")] | length | cap) }
            | if (.agent + .shell + .other) > 0 then . else null end
          end) as $counts
        | "\($known) \($counts | tojson)"' 2>/dev/null)" || _bg_said=""
      case "$_bg_said" in
        "true "?* | "false "?*)
          detail_background_known="${_bg_said%% *}"
          detail_background="${_bg_said#* }"
          ;;
      esac
      ;;
    omp)
      # BPH-S4: omp has no `background_tasks` array. The extension counts its
      # own in-flight subagents and hands the number as `.background_agents`,
      # and its running background shells as `.background_shells`.
      # Only a positive INTEGER counts (-> {agent:N, shell:N}, each capped at
      # 99); a zero, a string, a float or a negative is dropped, and so is an
      # absent key, so an uncounted turn carries no attribute at all.
      detail_background="$(printf '%s' "$input" | jq -c '
        def count($name): if type == "number" and . == floor and . > 0
          then {($name): (if . > 99 then 99 else . end)} else {} end;
        ((.background_agents | count("agent")) + (.background_shells | count("shell")))
        | if length > 0 then . else null end' 2>/dev/null)" || detail_background=null
      [ -n "$detail_background" ] || detail_background=null
      # `.background_known == true` (strict boolean) says the count is
      # trustworthy even when it is 0; absent or any other type = unknown.
      # Independent of the count; KB_BEAT_BACKGROUND=0 suppresses both.
      if [ "$(printf '%s' "$input" | jq -r '(.background_known == true)' 2>/dev/null)" = "true" ]; then
        detail_background_known=true
      fi
      ;;
  esac
fi

# detail.failed - the turn ended in an error: which kind, and until when if the
# error says so. A closed word and a number, never text, so KB_BEAT_CONTENT=0
# does not drop it. The extra jq runs on a failed turn only. A time is read only
# in a form that needs no guess: a retry-after header, or an epoch after a "|".
# "other" carries no time: waiting does not help there.
failed_json=null
case "$harness" in
  claude | omp)
    if [ "$event" = "turn_end" ] && [ "$_beat_stop_failure$in_failed" != "0" ]; then
      failed_json="$(printf '%s' "$input" | jq -c --argjson stop_failure "$_beat_stop_failure" '
        (now | floor) as $now
        | (if $stop_failure == 1 then
            ([.error_details, .last_assistant_message | strings] | join("\n")) as $t
            | { why: (if .error == "rate_limit" then "limit"
                      elif .error == "server_error" then "server"
                      else "other" end),
                until: ([ ($t | match("\\bretry-after-ms\"?\\s*[:=]\\s*\"?([0-9]{1,15})"; "i")
                           | .captures[0].string | tonumber | $now + ((. + 999) / 1000 | floor)),
                          ($t | match("\\bretry-after\"?\\s*[:=]\\s*\"?([0-9]{1,15})s?(?![.:-]?\\w)"; "i")
                           | .captures[0].string | tonumber | $now + .),
                          ($t | match("\\|\\s*([0-9]{10})(?![0-9])")
                           | .captures[0].string | tonumber) ] | .[0]) }
          else .kb_failed end) as $f
        | if $f.why == "limit" or $f.why == "server" or $f.why == "other" then
            { why: $f.why }
            + (if $f.why != "other" and ($f.until | type) == "number"
                  and $f.until > $now and $f.until <= ($now + 691200)
                  and $f.until == ($f.until | floor)
               then {until: ($f.until | floor)} else {} end)
          else null end' 2>/dev/null)" || failed_json=null
      [ -n "$failed_json" ] || failed_json=null
    fi
    ;;
esac

# Blocked-marker helper (claude, codex and grok: the harnesses where
# hook_inferred_unblock holds). hook_sid_key comes from the shared lib;
# sourced fail-open: without it the marker logic is skipped silently and the
# daemon flag still sets (it just clears at the next prompt / turn end).
beat_marker=""
# A session start or end forgets the status floor/dedupe marker (any harness)
# and the tee's own, so a restarted or resumed session with the same id resends
# its first status instead of being held by the previous run's marker. Best
# effort, fail open.
case "$event" in
  start | end)
    if command -v hook_sid_key >/dev/null 2>&1 && [ -n "${session_id:-}" ]; then
      _key="$(hook_sid_key "$session_id")"
      _forget=("$_cache_kb/status-$_key" "$_cache_kb/status-checked-$_key"
        "$_cache_kb/save-base-$_key" "$_cache_kb/save-still-$_key")
      # BGDONE: only a compaction leaves the background work running; after any
      # other start or an end the kept counts are stale.
      [ "$event" = "start" ] && [ "$in_source" = "compact" ] || _forget+=("$_cache_kb/background-$_key")
      # GLANCE5: a resume/compact start keeps the SAME session id, so its first prompt stays the first.
      # A `fork` has a new id: everything begins anew, its first prompt too.
      _start_src=""
      [ "$event" != "start" ] || _start_src="$in_source"
      case "$_start_src" in
        resume | compact) ;;
        *) _forget+=("$_cache_kb/first-prompt-$_key") ;;
      esac
      rm -f "${_forget[@]}" 2>/dev/null || true
      # DISPSLASH2: the start after a MANUAL compaction returns the ball.
      if [ "$harness" = "claude" ] && [ "$_start_src" = "compact" ]; then
        _cm="$_cache_kb/compact-manual-$_key"
        if [ -f "$_cm" ]; then
          _cm_at=""
          IFS= read -r _cm_at 2>/dev/null <"$_cm" || true
          rm -f "$_cm" 2>/dev/null || true
          _cm_now="$(date +%s 2>/dev/null)" || _cm_now=""
          case "$_cm_at$_cm_now" in
            '' | *[!0-9]*) ;;
            *) [ -n "$_cm_at" ] && [ -n "$_cm_now" ] && [ $((_cm_now - _cm_at)) -le 600 ] && { event="turn_end"; _beat_synth_turn_end=1; } ;;
          esac
        fi
      fi
    fi
    ;;
esac
# BGDONE: the turn_end made up after a manual compaction names no background
# work, and kb would read that as "the agents are back". It repeats the counts of
# the last real Stop instead.
if [ "$harness" = "claude" ] && [ "$event" = "turn_end" ] && [ "${KB_BEAT_BACKGROUND:-}" != "0" ] \
   && [ "$_beat_interrupt" -eq 0 ] && command -v hook_sid_key >/dev/null 2>&1; then
  _bg_file="$_cache_kb/background-$(hook_sid_key "$session_id")"
  if [ "${_beat_synth_turn_end:-0}" -eq 1 ]; then
    # Anything but one object is dropped: a bad --argjson would lose the beat.
    detail_background="$(jq -c 'objects' "$_bg_file" 2>/dev/null)" || detail_background=null
    [ -n "$detail_background" ] || detail_background=null
  elif [ "$detail_background" != "null" ]; then
    { mkdir -p "$_cache_kb" && printf '%s\n' "$detail_background" >"$_bg_file"; } 2>/dev/null || true
  elif [ -e "$_bg_file" ]; then
    rm -f "$_bg_file" 2>/dev/null || true
  fi
fi

# hook_inferred_unblock (claude, codex, grok): a harness with a permission-
# request hook but no resolution hook; the throttle resolves the block. The end of
# a turn or a new prompt ends what the main thread of a Claude session asked; a
# subagent asks on.
_beat_inferred=0
if command -v hook_inferred_unblock >/dev/null 2>&1 && hook_inferred_unblock "$harness"; then
  _beat_inferred=1
fi
if [ "$_beat_inferred" -eq 1 ]; then
  if command -v hook_sid_key >/dev/null 2>&1; then
    beat_marker="${XDG_CACHE_HOME:-$HOME/.cache}/kb/beat-blocked-$(hook_sid_key "$session_id")"
  fi
  case "$event" in
    start | prompt | turn_end | end)
      if [ -n "$beat_marker" ] && [ -e "$beat_marker" ]; then
        case "$harness:$event" in
          claude:prompt | claude:turn_end) hook_asks "$beat_marker" agent "" || true ;;
          *) rm -f "$beat_marker" 2>/dev/null ;;
        esac
      fi
      ;;
  esac
fi

# KB_BEAT_CONTENT=0: no free text of any kind leaves this script.
content_ok=1
[ "${KB_BEAT_CONTENT:-}" != "0" ] || content_ok=0

# detail.request — a blocked beat (claude, omp) whose stdin carries a hook-built
# `kb_request`. Re-validated and re-capped here whoever built it: closed `kind`
# enum, `tool` a plain token, every string stripped of control characters and
# capped, at most 4 options of at most 80 chars. Anything else is dropped
# (never a failed beat). Never read on any other event or harness.
request_json=""
if [ "$event" = "blocked" ] && { [ "$harness" = "claude" ] || [ "$harness" = "omp" ]; }; then
  request_json="$(printf '%s' "$input" | jq -c --argjson content "$content_ok" '
    def clean: if type != "string" then ""
      else gsub("[\t\r\n]"; " ") | gsub("[\u0001-\u001f\u007f]"; "") | gsub("\\s+"; " ")
           | sub("^ +"; "") | sub(" +$"; "") end;
    (.kb_request) as $r
    | if ($r | type) != "object" then null
      elif ($r.kind != "permission" and $r.kind != "question" and $r.kind != "plan") then null
      else
        { kind: $r.kind }
        + (if ($r.tool | type) == "string" and ($r.tool | test("^[A-Za-z0-9_.:-]{1,128}$"))
           then {tool: $r.tool} else {} end)
        + (if $content == 1 then
            ( (if ($r.summary | clean | length) > 0 then {summary: ($r.summary | clean | .[0:120])} else {} end)
            + (if ($r.asked_by | clean | length) > 0 then {asked_by: ($r.asked_by | clean | .[0:64])} else {} end)
            + (if ($r.question | clean | length) > 0 then {question: ($r.question | clean | .[0:240])} else {} end)
            + (if ($r.options | type) == "array" then
                ([ $r.options[] | clean | select(length > 0) | .[0:80] ] | .[0:4]) as $o
                | (if ($o | length) > 0 then {options: $o} else {} end)
               else {} end) )
           else {} end)
      end' 2>/dev/null)" || request_json=""
  [ "$request_json" != "null" ] || request_json=""
fi

# detail.reason — blocked only, whatever the Notification payload gives,
# capped at 120 chars (Claude's own UI text, not transcript bytes).
# detail.tool for a blocked beat (claude, codex, omp): claude parses the
# "Claude needs your permission to use <Tool>" text; codex and omp send
# `tool_name`. Only a plain tool-name token is kept.
#
# Claude's branch below: which Notifications are blocks is decided HERE (the harness
# vocabulary lives in the caller). notification_type permission_prompt |
# elicitation_dialog | elicitation_url_dialog block; every other type,
# including unknown future ones (idle_prompt, auth_success, ...), sends no
# beat at all. A payload with no notification_type (older Claude Code) blocks
# only on the "Claude needs your permission" text. Other harnesses keep the
# unfiltered path.
detail_reason=""
blocked_tool=""
detail_confirm=false
if [ "$event" = "blocked" ]; then
  # codex payloads carry free text that can describe the pending
  # operation (codex's tool_input): never forwarded; the
  # reason is built from the validated tool-name token below.
  if [ "$harness" = "codex" ]; then
    detail_reason=""
  else
    # every harness's reason is capped at 120 chars (claude, grok, omp, opencode)
    detail_reason="${in_reason:0:120}"
  fi
  # OL PRES4: codex PermissionRequest names the tool
  # (`tool_name`; grok's Notification carries none) and no message; the tool is
  # the reason's subject. Only a plain tool-name token is forwarded.
  _beat_tool_field=0
  if command -v hook_blocked_tool_field >/dev/null 2>&1; then
    hook_blocked_tool_field "$harness" && _beat_tool_field=1
  elif [ "$harness" = "codex" ]; then
    _beat_tool_field=1
  fi
  if [ "$_beat_tool_field" -eq 1 ]; then
    if [[ "$in_tool" =~ ^[A-Za-z0-9_.:-]{1,128}$ ]]; then
      blocked_tool="$in_tool"
      # codex only: its reason is rebuilt from the token; omp keeps its own
      # `tool: reason` text.
      [ "$harness" != "codex" ] || detail_reason="permission request: $in_tool"
    fi
  fi
  if [ "$harness" = "grok" ]; then
    # grok's Notification covers idle_prompt, task_complete, ...; only the
    # permission_prompt type is a block (documented key: notificationType).
    [ "$in_gtype" = "permission_prompt" ] || exit 0
  fi
  if [ "$harness" = "claude" ]; then
    if [ "$in_hook_event" = "PermissionRequest" ] || [ -n "$request_json" ]; then
      # A PermissionRequest hook, or a PreToolUse branch that built a request
      # (AskUserQuestion / ExitPlanMode), IS the block: no Notification filter.
      if [[ "$in_tool" =~ ^[A-Za-z0-9_.:-]{1,128}$ ]]; then
        blocked_tool="$in_tool"
      fi
    else
      case "$in_ntype" in
        permission_prompt | elicitation_dialog | elicitation_url_dialog) ;;
        "")
          case "$in_message" in
            "Claude needs your permission"*) ;;
            *) exit 0 ;;
          esac
          ;;
        *) exit 0 ;;
      esac
      case "$in_ntype" in
        elicitation_*) in_call="${HOOK_FORM_CALL:-}" ;;
        *) detail_confirm=true in_call="" ;;
      esac
      if [[ "$in_message" =~ ^Claude\ needs\ your\ permission\ to\ use\ ([A-Za-z0-9_.:-]{1,128})$ ]]; then
        blocked_tool="${BASH_REMATCH[1]}"
      fi
    fi
  fi
fi

# detail.agent / detail.call / detail.scope — which question. Plain tokens only.
detail_agent=""
detail_call=""
detail_scope=""
case "$harness:$event" in
  claude:blocked | claude:unblocked | omp:blocked | omp:unblocked)
    [ "$harness" = "omp" ] || [[ ! "$in_agent" =~ ^[A-Za-z0-9_.:-]{1,128}$ ]] || detail_agent="$in_agent"
    [[ ! "$in_call" =~ ^[A-Za-z0-9_.:-]{1,200}$ ]] || detail_call="$in_call"
    if [ "$event" = unblocked ]; then
      case "$in_scope" in call | agent) detail_scope="$in_scope" ;; esac
    fi
    ;;
esac
detail_stopped=false
case "$harness:$event:$in_stopped" in claude:turn_end:1 | omp:turn_end:1) detail_stopped=true ;; esac

# detail.tool / detail.paths / detail.root / detail.project / detail.worktree — a
# write-tool beat ONLY (event=tool, tool_name in the harness's write-tool set,
# kb-hook-lib.sh `hook_write_tool`: claude, codex, omp, opencode),
# opt-out via KB_BEAT_PATHS=0. Paths are normalised lexically (NO git
# realpath, no filesystem access): a relative path is joined onto cwd, "."
# and ".." segments are resolved, and anything non-absolute, over 1024
# bytes, carrying a control character, or whose ".." climbs out of its
# base is dropped; at most 8 survive. root/project (the session's repo
# identity) are computed ONCE per (session, cwd) and cached under the
# cache dir, never on every beat.
detail_tool="$blocked_tool"
detail_paths='[]'
detail_root=""
detail_project=""
detail_worktree=""
if [ "$event" = "tool" ] && [ "$phase_arg" != "start" ] \
   && [ "${KB_BEAT_PATHS:-}" != "0" ] && command -v hook_write_tool >/dev/null 2>&1; then
  if hook_write_tool "$harness" "$in_tool"; then
      detail_tool="$in_tool"
      detail_paths="$(printf '%s' "$input" | jq -c --arg cwd "$cwd" '
        def norm: reduce (split("/")[]) as $p ([];
          if . == null then null
          elif $p == "" or $p == "." then .
          elif $p == ".." then (if length == 0 then null else .[:-1] end)
          else . + [$p] end);
        def okstr: type == "string" and . != "" and utf8bytelength <= 1024
          and (test("[\u0001-\u001f\u007f]") | not) and (contains("\u0000") | not);
        def absolute:
          if okstr | not then empty
          elif startswith("/") then
            (norm) as $n | if $n == null then empty else "/" + ($n | join("/")) end
          else
            ($cwd | if okstr and startswith("/") then norm else null end) as $c
            | (norm) as $n
            | if $c == null or $n == null then empty
              else "/" + (($c + $n) | join("/")) end
          end;
        # codex apply_patch carries ONE patch string in tool_input.command; its
        # file headers are the paths. omp and opencode may carry a URI-like
        # target (`scheme://...`), which is not a file and is dropped.
        def patch_paths: if type == "string" then
            split("\n")[]
            | capture("^\\*\\*\\* (?:Add File|Update File|Delete File|Move to): (?<p>.+)$")?
            | .p | rtrimstr("\r")
          else empty end;
        [ ((.tool_input // .toolInput // {}) | if type == "object" then . else {} end) as $ti
          | ($ti.file_path, $ti.notebook_path, $ti.filePath, $ti.path,
             ($ti.edits // [] | if type == "array" then .[] | .file_path? else empty end),
             ($ti.command | patch_paths))
          | select(type == "string" and (test("^[A-Za-z][A-Za-z0-9+.-]*://") | not))
          | absolute | select(utf8bytelength <= 1024) ]
        | reduce .[] as $x ([]; if index([$x]) then . else . + [$x] end)
        | .[:8]' 2>/dev/null)" || detail_paths='[]'
      [ -n "$detail_paths" ] || detail_paths='[]'
      if [ "$detail_paths" != "[]" ] && [ -n "$cwd" ]; then
        beat_repo_identity
      fi
  fi
fi

# detail.tool / detail.phase — a tool-START beat only (event=tool, third
# argument `start`; kb-beat-pretool.sh is the one caller). The NAME only: the
# daemon reduces it again through its own label grammar. No path extraction
# runs for it (above), and tool_input is never read.
detail_phase=""
if [ "$event" = "tool" ] && [ "$phase_arg" = "start" ]; then
  start_tool="$(LC_ALL=C; printf '%s' "${in_tool:0:64}")"
  if [ -n "$start_tool" ]; then
    detail_tool="$start_tool"
    detail_phase="start"
  fi
fi

# --- typed status beat (event=status) and the claude companion -----------------
# beat_status_normalise <json-with-.status> - prints the compact, validated
# status object (fields the daemon's grammar accepts; permission_mode mapped by
# THE one mapping below), or nothing when no field survives.
beat_status_normalise() {
  printf '%s' "$1" | jq -c --argjson content "$content_ok" '
    def pm: if type != "string" or . == "" then null
      elif . == "default" then "default"
      elif . == "plan" then "plan"
      elif . == "acceptEdits" or . == "accept" then "accept"
      elif . == "bypassPermissions" or . == "bypass" then "bypass"
      else "other" end;
    def txt: if type != "string" then null
      else (gsub("^\\s+|\\s+$"; "") | .[0:64]
            | if length > 0 and (test("[\u0001-\u001f\u007f]") | not) then . else null end) end;
    def cap: if type != "object" then null
      elif (.state == "ok" or .state == "refused" or .state == "failed") then
        {state: .state}
        + (if .state != "ok" and (.reason == "over_cap" or .reason == "timeout" or .reason == "error")
           then {reason: .reason} else {} end)
        + (if (.bytes | type) == "number" and .bytes >= 0 and .bytes <= 4398046511104
           then {bytes: (.bytes | floor)} else {} end)
        + (if (.at | type) == "number" and .at >= 1000000000 and .at <= 10000000000
           then {at: (.at | floor)} else {} end)
      else null end;
    def sav: if type != "object" then null
      elif .state == "saved" then {state}
      elif .state == "behind" then
        {state, copy: (.copy == true)}
        + (if (.since | type) == "number" and .since >= 1000000000 and .since <= 10000000000
           then {since: (.since | floor)} else {} end)
      else null end;
    def win: if type == "object" and (.used_pct | type) == "number" and .used_pct >= 0 and .used_pct <= 100
        and (.resets_at | type) == "number" and .resets_at >= 1000000000 and .resets_at <= 10000000000
      then {used_pct: (if .used_pct == 100 then 100 else ([.used_pct | round, 99] | min) end),
            resets_at: (.resets_at | floor)}
      else null end;
    def lim: if type != "object" then null
      else {five_hour: (.five_hour | win), seven_day: (.seven_day | win)}
        | with_entries(select(.value != null))
        | if length > 0 then . else null end end;
    def ttl: if type != "string" then null
      else (gsub("[\t\r\n]"; " ") | gsub("[\u0001-\u001f\u007f]"; "") | gsub("\\s+"; " ")
            | sub("^ +"; "") | sub(" +$"; "") | .[0:70]
            | if length > 0 then . else null end) end;
    (.status // {}) as $s
    | { model: ($s.model | txt),
        provider: ($s.provider | if type == "string" and test("^[A-Za-z0-9._-]{1,40}$") then . else null end),
        title: (if $content == 1 then (.title | ttl) else null end),
        context_pct: ($s.context_pct
          | if type == "number" and . >= 0 and . <= 100 then round else null end),
        cost_usd: ($s.cost_usd
          | if type == "number" and . >= 0 and . <= 100000 then ((. * 100 | round) / 100) else null end),
        permission_mode: ($s.permission_mode | pm),
        branch: ($s.branch | txt),
        capture: ($s.capture | cap),
        save: ($s.save | sav),
        rate_limits: ($s.rate_limits | lim) }
    | with_entries(select(.value != null))
    | select(length > 0)' 2>/dev/null
}

# beat_status_gate <status-json> - exit 0 = send. Floor + dedupe against the
# per-session marker (line 1 = epoch of the last send, line 2 = the merged
# object of every field sent so far). A change inside the floor is NOT
# recorded, so the next call after the floor sends it; an unchanged object is
# resent only after the refresh interval. The marker write fails open.
beat_status_gate() {
  local st="$1" now min refresh f last_ts last_obj out changed merged age
  command -v hook_sid_key >/dev/null 2>&1 || return 0
  now="${KB_STATUS_NOW:-${EPOCHSECONDS:-$(date +%s 2>/dev/null)}}"
  case "$now" in '' | *[!0-9]*) return 0 ;; esac
  min="${KB_STATUS_MIN_INTERVAL_SECS:-5}"
  case "$min" in '' | *[!0-9]*) min=5 ;; esac
  refresh="${KB_STATUS_REFRESH_SECS:-120}"
  case "$refresh" in '' | *[!0-9]*) refresh=120 ;; esac
  f="${XDG_CACHE_HOME:-$HOME/.cache}/kb/status-$(hook_sid_key "$session_id")"
  last_ts=""
  last_obj=""
  if [ -r "$f" ]; then
    { IFS= read -r last_ts; IFS= read -r last_obj; } <"$f" 2>/dev/null || true
  fi
  case "$last_ts" in '' | *[!0-9]*) last_ts="" ;; esac
  [ -n "$last_obj" ] || last_obj='{}'
  # Both objects can hold the session title: stdin, not arguments. Line 1 = how
  # many fields changed, line 2 = the merged object.
  out="$(printf '%s\n%s\n' "$last_obj" "$st" | jq -csS \
    '.[0] as $last | .[1] as $next
     | ([$next | to_entries[] | select($last[.key] != .value)] | length), ($last + $next)' 2>/dev/null)" || out=""
  changed="${out%%$'\n'*}"
  merged="${out#*$'\n'}"
  case "$changed" in
    '' | *[!0-9]*)
      changed=1
      merged="$st"
      ;;
  esac
  if [ -n "$last_ts" ]; then
    age=$((now - last_ts))
    [ "$age" -ge 0 ] || age=999999999 # clock stepped back: treat the marker as expired
    if [ "$changed" -gt 0 ]; then
      [ "$age" -ge "$min" ] || return 1
    else
      [ "$age" -ge "$refresh" ] || return 1
    fi
  fi
  if [ -d "${f%/*}" ] || mkdir -p "${f%/*}" 2>/dev/null; then
    printf '%s\n%s\n' "$now" "$merged" 2>/dev/null >"$f.$$" && mv -f "$f.$$" "$f" 2>/dev/null
    [ ! -e "$f.$$" ] || rm -f "$f.$$" 2>/dev/null
  fi
  return 0
}

status_json=null
status_title=""
if [ "$event" = "status" ]; then
  [ "${KB_BEAT_STATUS:-}" != "0" ] || exit 0
  st="$(beat_status_normalise "$input")"
  [ -n "$st" ] || exit 0
  beat_status_gate "$st" || exit 0
  # `title` rides inside the gated object (so a title change alone passes the
  # floor/dedupe marker) but goes out as a TOP-LEVEL beat field. It is one line
  # (normalised above).
  _st_lines="$(printf '%s' "$st" | jq -r \
    '(.title // ""), (del(.title) | if length > 0 then tojson else "null" end)' 2>/dev/null)" || _st_lines=""
  { IFS= read -r status_title; IFS= read -r status_json; } <<<"$_st_lines" || true
  [ -n "$status_json" ] || status_json=null
fi

# beat_companion - claude prompt / turn_end whose hook input names the
# permission mode: ONE detached `status` beat {permission_mode, branch}, after
# the main beat, deduped through the same marker. Never on any other event. The
# branch is looked up in the detached job too: nothing waits for git.
beat_companion() {
  [ "$harness" = "claude" ] || return 0
  case "$event" in prompt | turn_end) ;; *) return 0 ;; esac
  # DISPSLASH2: a SessionStart rewritten to turn_end is not a real turn end.
  [ "${_beat_synth_turn_end:-0}" != "1" ] || return 0
  [ "${KB_BEAT_STATUS:-}" != "0" ] || return 0
  [ -n "$in_pmode" ] || return 0
  (
    cbranch=""
    if [ -n "$cwd" ] && command -v git >/dev/null 2>&1; then
      cbranch="$(_beat_t1 git -C "$cwd" branch --show-current 2>/dev/null)" || cbranch=""
    fi
    cin="$(jq -cn --arg sid "$session_id" --arg cwd "$cwd" --arg pm "$in_pmode" --arg br "$cbranch" \
      '{session_id: $sid, status: ({permission_mode: $pm} + (if $br != "" then {branch: $br} else {} end))}
       + (if $cwd != "" then {cwd: $cwd} else {} end)' 2>/dev/null)" || exit 0
    printf '%s' "$cin" | "$_beat_dir/kb-beat.sh" claude status >>"${KB_BEAT_COMPANION_LOG:-/dev/null}" 2>/dev/null
  ) </dev/null >/dev/null 2>&1 &
  disown 2>/dev/null || true
}

# beat_save_watch - notices that Claude Code no longer writes the transcript.
# The file's identity and size at a prompt are kept and compared at the end of
# that turn: a turn always adds lines. One quiet turn proves nothing (a write
# may still be on its way), so it is said only when a second whole turn ended
# with the file exactly as the first one left it. No clock is compared. A file
# that does not exist is never judged: the session may run without one.
# KB_SAVE_CHECK=0 turns it off.
beat_save_watch() {
  local key base still dir note st id was="" prev=""
  key="$(hook_sid_key "$session_id")"
  base="$_cache_kb/save-base-$key"
  still="$_cache_kb/save-still-$key"
  # GNU, then BSD.
  st="$(stat -L -c '%d:%i:%s %Y' -- "$in_tpath" 2>/dev/null || stat -L -f '%d:%i:%z %m' "$in_tpath" 2>/dev/null)" || st=""
  id="${st%% *}"
  if [ "$event" = prompt ]; then
    if [ -z "$id" ]; then rm -f "$base"; return 0; fi
    mkdir -p "$_cache_kb" && printf '%s\n' "$id" >"$base"
    return 0
  fi
  # Taken away in one step: a hook installed twice judges a turn once.
  mv -f "$base" "$base.$$" 2>/dev/null || return 0
  IFS= read -r was <"$base.$$" || true
  rm -f "$base.$$"
  [ -n "$id" ] && [ -n "$was" ] || return 0
  dir="$(hook_unsaved_dir)" || return 0
  note="$dir/$key.note"
  if [ "$id" != "$was" ]; then
    rm -f "$still"
    [ -f "$note" ] || return 0
    rm -f "$note"
    beat_save_say saved ""
    return 0
  fi
  [ ! -r "$still" ] || IFS= read -r prev <"$still" || true
  if [ "$prev" != "$id" ]; then
    printf '%s\n' "$id" >"$still"
    return 0
  fi
  (
    umask 077
    mkdir -p "$dir" && chmod 700 "$dir" || exit 0
    printf 'harness=claude\nsession_id=%s\nfile=%s\nsince=%s\nbytes=%s\ncopy=0\n' \
      "$session_id" "$in_tpath" "${st#* }" "${id##*:}" >"$note.$$.tmp" && mv -f "$note.$$.tmp" "$note"
    rm -f "$note.$$.tmp"
  )
  beat_save_say behind "${st#* }"
}

# beat_save_say <saved|behind> <since> - one status beat. kb has no copy of a
# Claude session: a hook sees the transcript only.
beat_save_say() {
  jq -cn --arg sid "$session_id" --arg cwd "$cwd" --arg state "$1" --arg since "$2" \
    '{session_id: $sid, status: {save: ({state: $state, copy: false}
        + (if ($since | test("^[0-9]+$")) then {since: ($since | tonumber)} else {} end))}}
     + (if $cwd != "" then {cwd: $cwd} else {} end)' 2>/dev/null \
    | KB_STATUS_MIN_INTERVAL_SECS=0 "$_beat_dir/kb-beat.sh" claude status >>"${KB_BEAT_COMPANION_LOG:-/dev/null}" 2>/dev/null
}

# Detached like the beat itself: the turn never waits for the file system.
beat_save_watch_start() {
  [ "$harness" = "claude" ] && [ "${KB_SAVE_CHECK:-}" != "0" ] || return 0
  case "$event" in prompt | turn_end) ;; *) return 0 ;; esac
  [ "${_beat_synth_turn_end:-0}" != "1" ] || return 0
  # A turn that was cut off may have added nothing.
  [ "$_beat_interrupt" -eq 0 ] || return 0
  [ -n "$in_tpath" ] && [ -z "$in_agent" ] || return 0
  command -v hook_unsaved_dir >/dev/null 2>&1 || return 0
  if [ "${KB_BEAT_DRYRUN:-}" = "1" ]; then
    beat_save_watch </dev/null >/dev/null 2>&1
    return 0
  fi
  (beat_save_watch) </dev/null >/dev/null 2>&1 &
  disown 2>/dev/null || true
}

# first_prompt — the FIRST prompt of a claude session, once (marker under the
# hook cache keyed by hook_sid_key, cleared at start/end). One line, <=70 chars.
# KB_BEAT_CONTENT=0 sends no prompt text and never consumes the marker. A message
# of another session fires this hook too: it is not what the person wrote, so it is
# neither sent nor taken for the first one (PEERMSG).
first_prompt=""
_fp_pending=0
if [ "$harness" = "claude" ] && [ "$event" = "prompt" ] && [ "$content_ok" -eq 1 ] \
   && command -v hook_sid_key >/dev/null 2>&1; then
  _fp_marker="${XDG_CACHE_HOME:-$HOME/.cache}/kb/first-prompt-$(hook_sid_key "$session_id")"
  if [ ! -e "$_fp_marker" ]; then
    first_prompt="$(printf '%s' "$input" | jq -r '
      (.prompt | if type == "string" then . else "" end)
      | gsub("[\t\r\n]"; " ") | gsub("[\u0001-\u001f\u007f]"; "") | gsub("\\s+"; " ")
      | sub("^ +"; "") | sub(" +$"; "")
      | if test("^(Another Claude session sent a message: ?)?<cross-session-message[ >]") then "" else . end
      | .[0:70]' 2>/dev/null)" || first_prompt=""
    # GLANCE5: the marker is written only after a successful send (below), so a failed
    # send does not lose the first prompt. Race: the write happens in the detached send, so two
    # prompt beats fired before the first POST returns (<=2 s) both carry first_prompt; the daemon
    # keeps the first one it stored (first-write-wins), so the second is harmless.
    if [ -n "$first_prompt" ] && { [ -d "$_cache_kb" ] || mkdir -p "$_cache_kb" 2>/dev/null; }; then
      _fp_pending=1
    fi
  fi
fi

# What `hostname -s` prints, without the process on Linux.
host=""
[ ! -r /proc/sys/kernel/hostname ] || IFS= read -r host 2>/dev/null </proc/sys/kernel/hostname || true
host="${host%%.*}"
[ -n "$host" ] || host="$(hostname -s 2>/dev/null || hostname 2>/dev/null || echo unknown)"
# The harness's pid: our parent, or the parent of the wrapper that started us
# (KB_BEAT_PID). The daemon binds a terminal to a session only while this is the
# pane's own pid, so a wrapper's pid here loses the binding at every tool call.
pid="${KB_BEAT_PID:-${PPID:-0}}"
case "$pid" in '' | *[!0-9]*) pid=0 ;; esac

# T13 — the kb-term launcher exports KB_TERM_ID into the pane. A beat echoes it as
# an optional top-level `term` so the daemon can bind terminal <-> session (it
# verifies pid against the runner's pane_pid; the hook asserts nothing). A Claude
# session that `/fork` put in the background inherits the id but runs under a
# process of its own, so its pid keeps it from taking the terminal.
term="${KB_TERM_ID:-}"
case "$term" in '' | *[!a-z0-9]*) term="" ;; esac
[ "${#term}" -le 32 ] || term=""
at=""
if [ -n "$resent_event" ]; then
  at="$in_resent_at"
elif [ "$event" = "tool" ] \
   && [[ "${KB_BEAT_AT:-}" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$ ]]; then
  at="$KB_BEAT_AT"
elif command -v hook_iso_now >/dev/null 2>&1; then
  hook_iso_now at
else
  at="$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null)" || at=""
fi
[ -n "$at" ] || exit 0
# A beat that is said again keeps the time its caller names, or has none.
at_ms=0
if [ "$event" != "status" ]; then
  at_ms="${KB_BEAT_AT_MS:-}"
  [ -n "$at_ms" ] || [ -n "$resent_event" ] || at_ms="$started_ms"
  [[ "$at_ms" =~ ^[1-9][0-9]{12}$ ]] || at_ms=0
fi
lease_secs="${KB_BEAT_LEASE_SECS:-900}"
case "$lease_secs" in '' | *[!0-9]*) lease_secs=900 ;; esac

wire_event="$event"
[ -z "$resent_event" ] || wire_event=resend

# Only a session that begins comes from another one.
[ "$wire_event" = "start" ] && [ "$harness" = "omp" ] && [ -n "$in_from_kind" ] || in_from=""

# The free-text fields go in on stdin, joined by the ASCII unit separator
# (dropped from the two fields that may still hold one), in the order the
# filter unpacks them.
_us=$'\x1f'
body="$(printf '%s\037%s\037%s\037%s\037%s' "${detail_reason//$_us/}" "${request_json:-null}" \
  "$first_prompt" "$status_title" "${last_line//$_us/}" | jq -Rs \
  --arg session_id "$session_id" \
  --arg harness "$harness" \
  --arg event "$wire_event" \
  --arg resent_event "$resent_event" \
  --arg came_from "$in_from" \
  --arg came_kind "$in_from_kind" \
  --arg at "$at" \
  --arg host "$host" \
  --argjson at_ms "$at_ms" \
  --argjson pid "$pid" \
  --arg term "$term" \
  --arg cwd "$cwd" \
  --arg model "$model" \
  --argjson lease_secs "$lease_secs" \
  --arg detail_tool "$detail_tool" \
  --argjson detail_paths "$detail_paths" \
  --argjson detail_background "$detail_background" \
  --argjson detail_background_known "$detail_background_known" \
  --argjson failed_json "$failed_json" \
  --arg detail_phase "$detail_phase" \
  --arg detail_agent "$detail_agent" \
  --arg detail_call "$detail_call" \
  --arg detail_scope "$detail_scope" \
  --argjson detail_confirm "$detail_confirm" \
  --argjson detail_stopped "$detail_stopped" \
  --arg detail_root "$detail_root" \
  --arg detail_project "$detail_project" \
  --arg detail_worktree "$detail_worktree" \
  --argjson status_json "$status_json" \
  'split("\u001f") as $text
   | $text[0] as $detail_reason
   | ($text[1] | fromjson) as $request_json
   | $text[2] as $first_prompt
   | $text[3] as $title
   | $text[4] as $last_line
   | {v: 1, session_id: $session_id, harness: $harness, event: $event, at: $at}
   + (if $at_ms > 0 then {at_ms: $at_ms} else {} end)
   + (if $resent_event != "" then {resent_event: $resent_event} else {} end)
   + (if $came_from != "" then {came_from: {session_id: $came_from, kind: $came_kind}} else {} end)
   + (if $host != "" then {host: $host} else {} end)
   + (if $pid > 0 then {pid: $pid} else {} end)
   + (if $term != "" then {term: $term} else {} end)
   + (if $cwd != "" then {cwd: $cwd} else {} end)
   + (if $model != "" then {model: $model} else {} end)
   + {lease_secs: $lease_secs}
   + (if $last_line != "" then {last_line: $last_line} else {} end)
   + ( ( (if $detail_reason != "" then {reason: $detail_reason} else {} end)
       + (if $detail_tool != "" then {tool: $detail_tool} else {} end)
       + (if $detail_phase != "" then {phase: $detail_phase} else {} end)
       + (if $detail_agent != "" then {agent: $detail_agent} else {} end)
       + (if $detail_call != "" then {call: $detail_call} else {} end)
       + (if $detail_scope != "" then {scope: $detail_scope} else {} end)
       + (if $detail_confirm then {confirm: true} else {} end)
       + (if $detail_stopped then {stopped: true} else {} end)
       + (if $detail_background != null then {background: $detail_background} else {} end)
       + (if $detail_background_known then {background_known: true} else {} end)
       + (if $failed_json != null then {failed: $failed_json} else {} end)
       + (if $request_json != null then {request: $request_json} else {} end)
       + (if ($detail_paths | length) > 0
          then {paths: $detail_paths, root: $detail_root, project: $detail_project}
               + (if $detail_worktree != "" then {worktree: $detail_worktree} else {} end)
          else {} end) ) as $d
     | if ($d | length) > 0 then {detail: $d} else {} end )
   + (if $status_json != null then {status: $status_json} else {} end)
   + (if $first_prompt != "" then {first_prompt: $first_prompt} else {} end)
   + (if $title != "" then {title: $title} else {} end)
  ' 2>/dev/null)"
[ -n "$body" ] || exit 0

# Blocked marker: which questions are open, so that kb-beat-throttle.sh knows the
# end of which call answers one (claude: hook_asks), or which agent asked last
# (codex, grok: the agent alone, empty = main thread; its next PostToolUse
# answers). Written even in DRYRUN so the harness can test it.
if [ "$_beat_inferred" -eq 1 ] && [ "$event" = "blocked" ] && [ -n "$beat_marker" ]; then
  if [ -d "$_cache_kb" ] || mkdir -p "$_cache_kb" 2>/dev/null; then
    if [ "$harness" = "claude" ]; then
      hook_asks "$beat_marker" add "$detail_agent" "$detail_call" || true
    else
      printf '%s' "$in_agent" 2>/dev/null >"$beat_marker" || true
    fi
  fi
fi

# CONVLIVE: a Claude blocked beat that passed the Notification filter above
# also asks for ONE interval-bypassing, debounced capture (kb-capture-throttle.sh
# --blocked) so the pending question reaches kb. Opt-in via KB_CAPTURE_LIVE
# (no fork otherwise); fully detached like the curl; also in DRYRUN so tests
# observe it. codex/grok/other harnesses never capture here.
if [ "$harness" = "claude" ] && [ "$event" = "blocked" ]; then
  case "${KB_CAPTURE_LIVE:-}" in
    1 | true | TRUE | yes | YES)
      _cap_sh="${KB_CAPTURE_THROTTLE_SH:-$_beat_dir/kb-capture-throttle.sh}"
      _cap_delay="${KB_CAPTURE_BLOCKED_DELAY_SECS:-1}"
      case "$_cap_delay" in '' | *[!0-9]*) _cap_delay=1 ;; esac
      if [ -n "$_beat_dir" ] && [ -f "$_cap_sh" ]; then
        (
          [ "$_cap_delay" -eq 0 ] || sleep "$_cap_delay"
          printf '%s' "$input" | bash "$_cap_sh" --blocked
        ) </dev/null >/dev/null 2>&1 &
        disown 2>/dev/null || true
      fi
      ;;
  esac
fi

if [ "${KB_BEAT_DRYRUN:-}" = "1" ]; then
  # A dry run models a successful send.
  [ "$_fp_pending" -eq 1 ] && { : >"$_fp_marker" 2>/dev/null || true; }
  printf '%s\n' "$body"
  beat_companion
  beat_save_watch_start
  exit 0
fi

# Without the shared library the beat still goes out, but never the token.
if command -v hook_daemon_init >/dev/null 2>&1; then
  hook_daemon_init 2>/dev/null
else
  hook_daemon="${KB_DAEMON_URL:-http://127.0.0.1:4000}"
  hook_daemon="${hook_daemon%/}"
  hook_curl() { curl "$@"; }
fi
route="${KB_BEAT_PATH:-/api/sessions/beat}"
case "$route" in /*) ;; *) route=/api/sessions/beat ;; esac

# Fire-and-forget: fully detached background subshell (stdio redirected
# away from THIS process's pipes, or a caller that waits on pipe closure
# — Claude Code's hook runner, node's child_process — would block on the
# grandchild curl). Hard timeout matches design §11 ("hook latency").
beat_send() {
  local url="$hook_daemon$route"
  (
    export NO_PROXY="127.0.0.1,localhost${NO_PROXY:+,$NO_PROXY}"
    export no_proxy="127.0.0.1,localhost${no_proxy:+,$no_proxy}"
    unset HTTP_PROXY HTTPS_PROXY http_proxy https_proxy ALL_PROXY all_proxy
    printf '%s' "$body" | hook_curl -fsS --max-time 2 --connect-timeout 1 \
      -H "Content-Type: application/json" \
      -X POST --data-binary @- "$url" \
      && [ "$_fp_pending" -eq 1 ] && { : >"$_fp_marker" 2>/dev/null || true; }
  ) </dev/null >/dev/null 2>&1 &
  disown 2>/dev/null || true
}
beat_send

# Both daemons keep a live list: the one with the memories for every page and
# agent that asks who is at work, the one with the terminals to know which
# session runs in which. Two sends of their own: neither waits for the other.
if command -v hook_term_split >/dev/null 2>&1 && hook_term_split; then
  hook_term_daemon_init 2>/dev/null
  [ -z "$hook_daemon_trusted" ] || beat_send
fi

beat_companion
beat_save_watch_start

exit 0
