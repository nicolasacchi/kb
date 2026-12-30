#!/usr/bin/env bash
# kb-ask.sh — DISP41: answer a Claude `AskUserQuestion` from outside the
# terminal. Registered under Claude's PreToolUse with the matcher
# `AskUserQuestion` (see hooks.json); it is the ONLY hook that ever prints a
# decision for that tool, and it prints one ONLY when somebody answered.
#
# What it does, in order:
#   1. reads the PreToolUse payload (session_id, tool_name, tool_input.questions[]);
#   2. POSTs the question SHAPE (header, question, option LABELS) to the
#      daemon's `POST /api/dispatch/question` (a loopback caller, or this
#      caller's daemon token when the daemon runs in a container);
#   3. polls `GET /api/dispatch/question/<id>` once a second, up to the wait the
#      daemon returned (`[dispatch] ask_wait_secs`, default 20; the env
#      KB_ASK_WAIT_SECS can only LOWER it);
#   4. on an answer, prints exactly
#        {"hookSpecificOutput":{"hookEventName":"PreToolUse",
#         "permissionDecision":"allow","updatedInput":<tool_input + answers>}}
#      where `answers` maps each question text to the chosen label. Claude
#      Code then skips the dialog and the model receives the answer (observed
#      with a throwaway Claude Code 2.1.336 session);
#   5. on the timeout it calls `.../giveup` (a final poll: an answer that
#      landed in the last second is still used) and prints NOTHING.
#
# INERT BY DEFAULT. It prints NOTHING and exits 0 (so the native dialog decides)
# unless the daemon is reachable AND answers that the feature is on: the routes
# are a bodiless 404 unless `[dispatch] enabled` and `[dispatch] ask_hook` are
# both true. Every other path is silent too: KB_ASK_HOOK=0, no jq or curl,
# unreachable daemon, 403/404/503, a multi-select question, a malformed
# payload or reply, a subagent's call, a label the question did not offer, no
# answer in time, a paused daemon. It never exits 2, never writes stderr, and
# never denies anything.
#
# THE WAIT HAPPENS BEFORE THE NATIVE DIALOG. A PreToolUse hook runs before the
# tool's own dialog, so while this script waits nobody can answer at the
# terminal. That is why the default wait is short and why the daemon answers
# `wait_secs` itself (a paused daemon records nothing and answers 503).
#
# Free text ("Type something") and multi-select are NOT supported: only an
# exact option label can be an answer.
#
# Kill switch: KB_ASK_HOOK=0. Knobs (tests): KB_DAEMON_URL, KB_ASK_WAIT_SECS,
# KB_ASK_POLL_SECS (default 1). A KB_DAEMON_URL that is neither loopback nor
# the one stored in ${XDG_CONFIG_HOME:-~/.config}/kb/daemon-url is never
# contacted (kb-hook-lib.sh hook_daemon_init): its answer would stand in for
# the operator's. With KB_TERM_DAEMON_URL the question goes to that daemon, and
# only there (hook_term_daemon_init).
#
# Usage: kb-ask.sh   (stdin = the PreToolUse payload)
set -u
exec 2>/dev/null

case "${KB_ASK_HOOK:-}" in
  0 | false | FALSE | no | NO) exit 0 ;;
esac
command -v jq >/dev/null 2>&1 || exit 0
command -v curl >/dev/null 2>&1 || exit 0

input="$(cat 2>/dev/null)" || input=""
[ -n "$input" ] || exit 0

# ONE jq call for the gate: main-thread AskUserQuestion, a plain session id,
# 1..4 single-select questions each with text and 1..8 labels. Prints the
# record body, or nothing.
body="$(printf '%s' "$input" | jq -c '
  def lbl: if type == "object" then .label else . end;
  if (.tool_name == "AskUserQuestion")
     and ((.agent_id // "") == "")
     and (.session_id | type == "string" and test("^[A-Za-z0-9._-]{1,128}$"))
     and (.tool_input.questions | type == "array" and length >= 1 and length <= 4)
     and ([.tool_input.questions[]
           | (type == "object")
             and ((.multiSelect // false) == false)
             and (.question | type == "string" and length > 0)
             and (.options | type == "array" and length >= 1 and length <= 8)
             and ([.options[] | lbl | type == "string" and length > 0] | all)] | all)
  then {session_id,
        questions: [.tool_input.questions[]
                    | {header: ((.header // "") | if type == "string" then . else "" end),
                       question,
                       options: [.options[] | lbl]}]}
  else empty end' 2>/dev/null)" || exit 0
[ -n "$body" ] || exit 0
sid="$(printf '%s' "$body" | jq -r '.session_id' 2>/dev/null)" || exit 0
[ -n "$sid" ] || exit 0

# A KB_ASK_WAIT_SECS of 0 means "never wait": nothing is recorded either.
env_wait="${KB_ASK_WAIT_SECS:-}"
case "$env_wait" in '' | *[!0-9]*) env_wait="" ;; esac
[ "$env_wait" != "0" ] || exit 0
poll="${KB_ASK_POLL_SECS:-1}"
case "$poll" in '' | *[!0-9.]*) poll=1 ;; esac

# Without the shared library there is no rule for the daemon URL and no safe
# way to send the token: the native dialog decides.
hook_dir="${BASH_SOURCE[0]%/*}"
[ "$hook_dir" != "${BASH_SOURCE[0]}" ] || hook_dir=.
. "$hook_dir/kb-hook-lib.sh" 2>/dev/null || exit 0
hook_term_daemon_init
[ -n "$hook_daemon_trusted" ] || exit 0
base="$hook_daemon/api/dispatch/question"

export NO_PROXY="127.0.0.1,localhost${NO_PROXY:+,$NO_PROXY}"
export no_proxy="127.0.0.1,localhost${no_proxy:+,$no_proxy}"
unset HTTP_PROXY HTTPS_PROXY http_proxy https_proxy ALL_PROXY all_proxy

# kcurl <curl args...>: prints "<body>\n<http status>"; empty on a transport error.
kcurl() {
  hook_curl -sS --max-time 3 --connect-timeout 1 -w '\n%{http_code}' "$@" 2>/dev/null
}

# kpost <url> <json-body>: a POST whose body travels on stdin (the question
# text must not show in the process list).
kpost() {
  printf '%s' "$2" | kcurl -H "Content-Type: application/json" -X POST --data-binary @- "$1"
}

# split_reply <reply>: sets reply_body and reply_code.
split_reply() {
  reply_code="${1##*$'\n'}"
  reply_body="${1%$'\n'*}"
}

reply="$(kpost "$base" "$body")" || exit 0
split_reply "$reply"
[ "$reply_code" = "200" ] || exit 0
fields="$(printf '%s' "$reply_body" | jq -r 'if (.id | type == "string") and (.wait_secs | type == "number")
  then [.id, (.wait_secs | floor)] | map(tostring) | join(" ") else empty end' 2>/dev/null)" || exit 0
qid="${fields%% *}"
wait_secs="${fields##* }"
[ -n "$qid" ] || exit 0
case "$qid" in d-[0-9]*) ;; *) exit 0 ;; esac
case "$wait_secs" in '' | *[!0-9]*) exit 0 ;; esac
if [ -n "$env_wait" ] && [ "$env_wait" -lt "$wait_secs" ]; then wait_secs="$env_wait"; fi

# emit <answers-json>: print the decision when the answers fit THIS payload's
# own questions (same count, each label one of that question's own labels).
emit() {
  printf '%s' "$input" | jq -c --argjson ans "$1" '
    def lbl: if type == "object" then .label else . end;
    .tool_input as $ti
    | ($ti.questions) as $qs
    | if ($ans | type == "array") and ($ans | length) == ($qs | length)
         and ([range(0; $qs | length) as $i
               | ($ans[$i].label | type == "string")
                 and ([$qs[$i].options[] | lbl] | index($ans[$i].label) != null)] | all)
      then {hookSpecificOutput: {
              hookEventName: "PreToolUse",
              permissionDecision: "allow",
              updatedInput: ($ti + {answers: ([range(0; $qs | length) as $i
                                               | {key: $qs[$i].question, value: $ans[$i].label}]
                                              | from_entries)})}}
      else empty end' 2>/dev/null
}

# answered <reply-body>: print the decision when the reply says `answered`.
answered() {
  local st ans out
  st="$(printf '%s' "$1" | jq -r '.state // ""' 2>/dev/null)" || return 1
  [ "$st" = "answered" ] || return 1
  ans="$(printf '%s' "$1" | jq -c '.answers' 2>/dev/null)" || return 1
  out="$(emit "$ans")" || return 1
  [ -n "$out" ] || return 1
  printf '%s\n' "$out"
  return 0
}

now() { date -u +%s; }
deadline=$(($(now) + wait_secs))
while [ "$(now)" -lt "$deadline" ]; do
  sleep "$poll"
  reply="$(kcurl "$base/$qid?session_id=$sid")" || reply=""
  [ -n "$reply" ] || continue
  split_reply "$reply"
  [ "$reply_code" = "200" ] || exit 0
  if answered "$reply_body"; then exit 0; fi
  st="$(printf '%s' "$reply_body" | jq -r '.state // ""' 2>/dev/null)"
  case "$st" in pending) ;; *) exit 0 ;; esac
done

# The wait is over: a final poll that also closes the question.
reply="$(kpost "$base/$qid/giveup" "$(jq -cn --arg s "$sid" '{session_id: $s}')")" || exit 0
split_reply "$reply"
[ "$reply_code" = "200" ] || exit 0
answered "$reply_body" || true
exit 0
