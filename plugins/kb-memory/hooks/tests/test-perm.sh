#!/usr/bin/env bash
# test-perm.sh - DISP42: kb-perm.sh, Claude's PermissionRequest hook.
#
# Hermetic: a FAKE `curl` first on PATH records every argv and stdin and
# answers from a script; no daemon, no network, no real kb. `jq` is real.
# Fixtures are synthetic.
#
# The properties: the hook prints NOTHING (and exits 0) on every path that is
# not a real allow or deny answer; the allow and deny outputs are byte-equal to
# the JSON the spike observed; a hostile argument lands only inside the JSON
# body; the wait has its own hard deadline; an orphan exits; the token never
# reaches a command line, and a daemon URL that is neither loopback nor the one
# stored beside the token is never contacted.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-perm.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
PERM="$HOOKS_DIR/kb-perm.sh"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-perm-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

command -v jq >/dev/null 2>&1 || { echo "jq missing - skipping"; echo "passed=0 failed=0 skipped=1"; exit 0; }

# Containment: nothing below may touch a real HOME or a real token.
export HOME="$TMPROOT/home"
export XDG_CONFIG_HOME="$TMPROOT/xdg-config"
mkdir -p "$HOME" "$XDG_CONFIG_HOME"
unset KB_DAEMON_URL KB_TERM_DAEMON_URL KB_TERM_TOKEN_FILE KB_PERM KB_PERM_WAIT_SECS KB_PERM_POLL_SECS

FAKE="$TMPROOT/fake"
mkdir -p "$FAKE/bin"
cat >"$FAKE/bin/curl" <<'EOF2'
#!/usr/bin/env bash
d="${FAKE_DIR:?}"
n=$(( $(cat "$d/n" 2>/dev/null || echo 0) + 1 ))
echo "$n" >"$d/n"
printf '%s\n' "$@" >"$d/argv.$n"
[ "${FAKE_CONNECT_FAIL:-0}" = 1 ] && exit 7
method=GET
hasbody=0
args=("$@")
i=0
while [ "$i" -lt "${#args[@]}" ]; do
  # Like curl: `-H @file` reads header lines from the file (here a pipe).
  if [ "${args[$i]}" = -H ]; then
    case "${args[$((i + 1))]}" in
      @*) cat "${args[$((i + 1))]#@}" ;;
      *) printf '%s\n' "${args[$((i + 1))]}" ;;
    esac >>"$d/headers.$n"
  fi
  case "${args[$i]}" in
    -X) method="${args[$((i + 1))]}"; i=$((i + 1)) ;;
    --data-binary) hasbody=1; i=$((i + 1)) ;;
    -w | --max-time | --connect-timeout | -H) i=$((i + 1)) ;;
  esac
  i=$((i + 1))
done
[ "$hasbody" = 1 ] && cat >"$d/body.$n"
url="${args[$((${#args[@]} - 1))]}"
if [ "$method" = POST ] && [ "${url%/giveup}" != "$url" ]; then
  code="${FAKE_GIVEUP_CODE:-200}"
  out="${FAKE_GIVEUP_BODY:-{\"state\":\"gone\"\}}"
elif [ "$method" = POST ]; then
  code="${FAKE_POST_CODE:-202}"
  if [ -n "${FAKE_POST_BODY+x}" ]; then
    out="$FAKE_POST_BODY"
  else
    out='{"id":"d-7","state":"pending-operator"}'
  fi
else
  p=$(( $(cat "$d/p" 2>/dev/null || echo 0) ))
  echo $((p + 1)) >"$d/p"
  read -r -a seq <<<"${FAKE_POLL_SEQ:-pending}"
  idx=$p
  [ "$idx" -lt "${#seq[@]}" ] || idx=$((${#seq[@]} - 1))
  item="${seq[$idx]}"
  code=200
  case "$item" in
    deny:*) out="{\"state\":\"deny\",\"message\":\"${item#deny:}\"}" ;;
    http500) code=500; out="" ;;
    junk) out="not json" ;;
    *) out="{\"state\":\"$item\"}" ;;
  esac
fi
printf '%s\n%s' "$out" "$code"
EOF2
chmod +x "$FAKE/bin/curl"

# A PATH with real jq and the fake curl, and the coreutils the hook needs.
mkdir -p "$FAKE/path"
for t in jq bash cat head date sleep sha256sum; do
  src="$(command -v "$t")" && ln -sf "$src" "$FAKE/path/$t"
done
ln -sf "$FAKE/bin/curl" "$FAKE/path/curl"

export KB_SESSIONS_DIR="$TMPROOT/sessions"
mkdir -p "$KB_SESSIONS_DIR"

GOOD='{"session_id":"sess-perm-1","cwd":"/work/demo","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"touch /tmp/kbperm-a"},"permission_mode":"default"}'
ALLOW='{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}'
DENY_MSG='{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":"PINEAPPLE"}}}'
DENY_BARE='{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny"}}}'

RUN=0
# run <stdin> [env assignments...]: sets OUT, RC, ELAPSED, D (the fake dir).
run() {
  local stdin="$1"
  shift
  RUN=$((RUN + 1))
  D="$TMPROOT/run$RUN"
  mkdir -p "$D"
  local t0 t1
  t0="$(date +%s)"
  OUT="$(printf '%s' "$stdin" | env PATH="$FAKE/path" FAKE_DIR="$D" "$@" bash "$PERM" 2>"$D/stderr")"
  RC=$?
  t1="$(date +%s)"
  ELAPSED=$((t1 - t0))
}
calls() { cat "$D/n" 2>/dev/null || echo 0; }
quiet() { # quiet <label>: nothing printed, exit 0
  if [ -z "$OUT" ] && [ "$RC" -eq 0 ]; then ok "$1"; else bad "$1 (rc=$RC out=$OUT)"; fi
}

echo "== kb-perm.sh (DISP42) =="

# --- the two decision outputs, byte for byte -----------------------------------
run "$GOOD" FAKE_POLL_SEQ="pending allow"
if [ "$OUT" = "$ALLOW" ] && [ "$RC" -eq 0 ]; then ok "allow prints exactly the observed JSON (no updatedInput, no updatedPermissions)"; else bad "allow golden (rc=$RC out=$OUT)"; fi
case "$OUT" in *updated*) bad "allow carries an update field" ;; *) ok "allow has no 'updated*' key" ;; esac

run "$GOOD" FAKE_POLL_SEQ="deny:PINEAPPLE"
if [ "$OUT" = "$DENY_MSG" ] && [ "$RC" -eq 0 ]; then ok "deny + message matches the observed JSON"; else bad "deny golden (rc=$RC out=$OUT)"; fi

run "$GOOD" FAKE_POLL_SEQ="deny"
if [ "$OUT" = "$DENY_BARE" ]; then ok "deny without a message omits the message key"; else bad "bare deny (out=$OUT)"; fi
case "$OUT" in *interrupt*) bad "deny carries interrupt" ;; *) ok "deny never carries interrupt" ;; esac

# --- the wire --------------------------------------------------------------------
run "$GOOD" FAKE_POLL_SEQ="pending allow" KB_DAEMON_URL="http://127.0.0.1:4999/"
posted="$(cat "$D/body.1" 2>/dev/null)"
if [ "$(printf '%s' "$posted" | jq -r '.session_id')" = "sess-perm-1" ] \
  && [ "$(printf '%s' "$posted" | jq -r '.tool_name')" = "Bash" ] \
  && [ "$(printf '%s' "$posted" | jq -r '.tool_input.command')" = "touch /tmp/kbperm-a" ] \
  && [ "$(printf '%s' "$posted" | jq -r '.wait_secs')" = "120" ] \
  && [ "$(printf '%s' "$posted" | jq -r 'keys | join(",")')" = "session_id,tool_input,tool_name,wait_secs" ]; then
  ok "POST body is exactly {session_id, tool_name, tool_input, wait_secs} (120 by default)"
else bad "POST body (got: $posted)"; fi
if grep -qxE 'http://127.0.0.1:4999/api/dispatch/perm\?call=Bash:[0-9a-f]{16}' "$D/argv.1" \
  && grep -qx 'http://127.0.0.1:4999/api/dispatch/perm/d-7?session_id=sess-perm-1' "$D/argv.2"; then
  ok "POST /api/dispatch/perm?call=<tool>:<hash> then GET .../perm/<id>?session_id=<sid>"
else bad "urls (argv1: $(tr '\n' ' ' <"$D/argv.1"))"; fi
# The blocked beat of the same request, so that the daemon sees one question.
seen="$(printf '%s' "$GOOD" | env XDG_CACHE_HOME="$TMPROOT/cache-call" KB_BEAT_DRYRUN=1 KB_BEAT_PERMISSION_LOG=/dev/stdout \
  "$HOOKS_DIR/kb-beat-permission.sh" | jq -r '.detail.call')"
[ -n "$seen" ] && grep -qxF "http://127.0.0.1:4999/api/dispatch/perm?call=$seen" "$D/argv.1" \
  && ok "the call has the name the blocked beat gives it" || bad "call name (beat: $seen, argv1: $(tr '\n' ' ' <"$D/argv.1"))"
mv "$FAKE/path/sha256sum" "$FAKE/sha256sum.away"
run "$GOOD" FAKE_POLL_SEQ="allow" KB_DAEMON_URL="http://127.0.0.1:4999/"
[ "$OUT" = "$ALLOW" ] && grep -qx 'http://127.0.0.1:4999/api/dispatch/perm' "$D/argv.1" \
  && ok "without a hash program the request goes out unnamed" || bad "no sha256sum (out=$OUT)"
mv "$FAKE/sha256sum.away" "$FAKE/path/sha256sum"
# ASKTODO: a subagent's name rides the query, so the body stays as it was
run "$(printf '%s' "$GOOD" | jq -c '.agent_id="a1" | .agent_type="judge security"')" FAKE_POLL_SEQ="allow" KB_DAEMON_URL="http://127.0.0.1:4999/"
if grep -qxE 'http://127.0.0.1:4999/api/dispatch/perm\?asked_by=judge%20security&call=Bash:[0-9a-f]{16}' "$D/argv.1" \
  && [ "$(jq -r 'keys | join(",")' "$D/body.1")" = "session_id,tool_input,tool_name,wait_secs" ]; then
  ok "a subagent is named in the query; the body is unchanged"
else bad "asked_by query (argv1: $(tr '\n' ' ' <"$D/argv.1"))"; fi
run "$GOOD" FAKE_POLL_SEQ="pending allow" KB_DAEMON_URL="http://127.0.0.1:4999/"
if ! grep -q '^Authorization: Bearer' "$D"/headers.1; then ok "no token file: no Authorization header"; else bad "unexpected Authorization header"; fi
mkdir -p "$XDG_CONFIG_HOME/kb"
printf 'tok-synthetic-123\n' >"$XDG_CONFIG_HOME/kb/token"
run "$GOOD" FAKE_POLL_SEQ="pending allow"
if [ "$(grep -lx 'Authorization: Bearer tok-synthetic-123' "$D"/headers.* 2>/dev/null | wc -l | tr -d ' ')" = 3 ] && [ "$OUT" = "$ALLOW" ]; then ok "the token file rides as a bearer header on every call"; else bad "bearer header (calls=$(calls))"; fi
if grep -q 'tok-synthetic-123' "$D"/argv.*; then bad "the token is on a curl command line"; else ok "the token never reaches a curl command line"; fi

# --- which daemon may be asked at all --------------------------------------------
for u in "https://other.example" "http://127.0.0.1:4000@other.example" "http://127.0.0.1.other.example:4000" "http://localhost.other.example"; do
  run "$GOOD" FAKE_POLL_SEQ="allow" KB_DAEMON_URL="$u" XDG_CACHE_HOME="$TMPROOT/cache-url"
  quiet "KB_DAEMON_URL=$u: an allow from there is never used"
  [ "$(calls)" = 0 ] && ok "KB_DAEMON_URL=$u: not contacted, so it gets no token" || bad "$u was contacted"
done
mkdir -p "$TMPROOT/cache-url/kb"
run "$GOOD" FAKE_POLL_SEQ="allow" KB_DAEMON_URL="https://other.example" XDG_CACHE_HOME="$TMPROOT/cache-url"
if [ "$(wc -l <"$TMPROOT/cache-url/kb/token-withheld.log" 2>/dev/null | tr -d ' ')" = 1 ] && [ ! -s "$D/stderr" ]; then
  ok "the refusal logs one line to a file and keeps stderr silent"
else bad "refusal log ($(cat "$TMPROOT/cache-url/kb/token-withheld.log" 2>/dev/null))"; fi
printf 'https://other.example/\n' >"$XDG_CONFIG_HOME/kb/daemon-url"
run "$GOOD" FAKE_POLL_SEQ="allow" KB_DAEMON_URL="https://other.example"
if [ "$OUT" = "$ALLOW" ] && grep -qxE 'https://other.example/api/dispatch/perm\?call=Bash:[0-9a-f]{16}' "$D/argv.1" \
  && grep -qx 'Authorization: Bearer tok-synthetic-123' "$D/headers.1"; then
  ok "the URL stored beside the token is asked, with the token"
else bad "stored URL (rc=$RC out=$OUT)"; fi

# --- the terminals on a daemon of their own (KB_TERM_DAEMON_URL) ----------------------
TERM_URL=http://127.0.0.1:4010
TERM_TOK="$TMPROOT/term-token"
only_term() { ! cat "$D"/argv.* | grep -E '^https?://' | grep -qv "^$TERM_URL/"; }
run "$GOOD" FAKE_POLL_SEQ=allow KB_DAEMON_URL=https://other.example KB_TERM_DAEMON_URL="$TERM_URL/"
if [ "$OUT" = "$ALLOW" ] && [ "$(calls)" -gt 1 ] && only_term; then ok "a second daemon: it alone is asked"
else bad "second daemon (rc=$RC out=$OUT argv=$(cat "$D"/argv.* 2>/dev/null | grep ^http))"; fi
if grep -q '^Authorization' "$D"/headers.*; then bad "the other daemon's token went to the second one"; else ok "the token of the other daemon stays away from the second one"; fi
printf 'tok-term-456\nsecond line\n' >"$TERM_TOK"
run "$GOOD" FAKE_POLL_SEQ=allow KB_TERM_DAEMON_URL="$TERM_URL" KB_TERM_TOKEN_FILE="$TERM_TOK"
if grep -qx 'Authorization: Bearer tok-term-456' "$D/headers.1" && ! grep -q 'tok-synthetic-123' "$D"/headers.* && ! grep -q 'tok-term-456' "$D"/argv.*; then
  ok "KB_TERM_TOKEN_FILE: its first line rides, on no command line"
else bad "own token ($(tr '\n' '|' <"$D/headers.1"))"; fi
for t in 'tok-synthetic-123' 'two words' ''; do
  printf '%s\n' "$t" >"$TERM_TOK"
  run "$GOOD" FAKE_POLL_SEQ=allow KB_TERM_DAEMON_URL="$TERM_URL" KB_TERM_TOKEN_FILE="$TERM_TOK"
  if [ "$OUT" = "$ALLOW" ] && ! grep -q '^Authorization' "$D"/headers.*; then ok "a token file with '$t' gives no token"; else bad "token file '$t' was used"; fi
done
printf 'tok-term-456\r\n' >"$TERM_TOK"
run "$GOOD" FAKE_POLL_SEQ=allow KB_TERM_DAEMON_URL="$TERM_URL" KB_TERM_TOKEN_FILE="$TERM_TOK"
if grep -qx 'Authorization: Bearer tok-term-456' "$D/headers.1"; then ok "a token file with CRLF is read"; else bad "CRLF token file"; fi
printf 'tok-synthetic-123\n' >"$TERM_TOK"
printf 'tok-synthetic-123\r\n' >"$XDG_CONFIG_HOME/kb/token"
run "$GOOD" FAKE_POLL_SEQ=allow KB_TERM_DAEMON_URL="$TERM_URL" KB_TERM_TOKEN_FILE="$TERM_TOK"
if [ "$OUT" = "$ALLOW" ] && ! grep -q '^Authorization' "$D"/headers.*; then ok "the other daemon's token is known in a CRLF file too"; else bad "the shared token went out through a CRLF file"; fi
printf 'tok-synthetic-123\n' >"$XDG_CONFIG_HOME/kb/token"
run "$GOOD" FAKE_POLL_SEQ=allow KB_DAEMON_URL=http://127.0.0.1:4000 KB_TERM_DAEMON_URL=/
if [ "$OUT" = "$ALLOW" ] && grep -qxE 'http://127.0.0.1:4000/api/dispatch/perm\?call=Bash:[0-9a-f]{16}' "$D/argv.1"; then ok "a KB_TERM_DAEMON_URL of slashes only is an unset one"; else bad "KB_TERM_DAEMON_URL=/ (out=$OUT)"; fi
run "$GOOD" FAKE_POLL_SEQ=allow KB_TERM_DAEMON_URL="$TERM_URL" KB_TERM_TOKEN_FILE=token
if ! grep -q '^Authorization' "$D"/headers.*; then ok "a relative KB_TERM_TOKEN_FILE is not read"; else bad "relative token file"; fi
# Not even the address stored beside the token, and never the first daemon instead.
for u in https://other.example https://third.example 'http://127.0.0.1@other.example' 'http://127.0.0.1:4010#@x' http://192.0.2.1:4010; do
  run "$GOOD" FAKE_POLL_SEQ=allow KB_DAEMON_URL=http://127.0.0.1:4000 KB_TERM_DAEMON_URL="$u" XDG_CACHE_HOME="$TMPROOT/cache-url"
  if [ "$(calls)" = 0 ] && [ -z "$OUT" ]; then ok "KB_TERM_DAEMON_URL=$u: nobody is asked"; else bad "$u: calls=$(calls) out=$OUT"; fi
done
if grep -q KB_TERM_DAEMON_URL "$TMPROOT/cache-url/kb/token-withheld.log" && ! grep -q 192.0.2.1 "$TMPROOT/cache-url/kb/token-withheld.log"; then
  ok "the refusal names the variable, not the address"
else bad "refusal log ($(cat "$TMPROOT/cache-url/kb/token-withheld.log" 2>/dev/null))"; fi
run "$GOOD" FAKE_POLL_SEQ=allow KB_DAEMON_URL=https://other.example KB_TERM_DAEMON_URL=https://other.example/
if [ "$OUT" = "$ALLOW" ] && grep -qx 'Authorization: Bearer tok-synthetic-123' "$D/headers.1"; then ok "the same address twice is one daemon, with its token"; else bad "same address (out=$OUT)"; fi
rm -f "$XDG_CONFIG_HOME/kb/token" "$XDG_CONFIG_HOME/kb/daemon-url"

# --- every other path prints NOTHING -----------------------------------------------
run "$GOOD" FAKE_CONNECT_FAIL=1
quiet "an unreachable daemon prints nothing"
[ "$(calls)" = 1 ] && ok "an unreachable daemon is not retried in a loop" || bad "unreachable: $(calls) calls"

run "$GOOD" FAKE_POST_CODE=404 FAKE_POST_BODY=""
quiet "404 (the feature is off) prints nothing"
[ "$(calls)" = 1 ] && ok "404 makes no poll" || bad "404 polled"
run "$GOOD" FAKE_POST_CODE=503 FAKE_POST_BODY='{"type":"urn:kb:errors:dispatch-paused"}'
quiet "503 (global pause) falls through to the native dialog"
run "$GOOD" FAKE_POST_CODE=409 FAKE_POST_BODY='{"type":"urn:kb:errors:hands-off"}'
quiet "409 (hands-off) falls through"
run "$GOOD" FAKE_POST_CODE=429 FAKE_POST_BODY='{}'
quiet "429 (rate cap) falls through"
run "$GOOD" FAKE_POST_CODE=200 FAKE_POST_BODY='{"id":"d-7"}'
quiet "a 200 is not the 202 contract: nothing"
run "$GOOD" FAKE_POST_BODY='not json'
quiet "an unparseable 202 body prints nothing"
run "$GOOD" FAKE_POST_BODY='{"id":"../etc"}'
quiet "a hostile id is refused before any poll"
[ "$(calls)" = 1 ] && ok "no poll for a bad id" || bad "polled a bad id"
run "$GOOD" FAKE_POLL_SEQ="http500"
quiet "a poll error prints nothing"
run "$GOOD" FAKE_POLL_SEQ="junk"
quiet "an unparseable poll prints nothing"
run "$GOOD" FAKE_POLL_SEQ="mystery"
quiet "an unknown state prints nothing"

run "$GOOD" FAKE_POLL_SEQ="gone"
quiet "gone prints nothing"
[ "$(calls)" = 2 ] && ok "gone exits at once (one poll)" || bad "gone: $(calls) calls"
[ "$ELAPSED" -le 4 ] && ok "gone returns without waiting" || bad "gone took ${ELAPSED}s"

run "$GOOD" FAKE_POLL_SEQ="pending" KB_PERM_WAIT_SECS=5
quiet "the hard deadline prints nothing"
if [ "$ELAPSED" -ge 4 ] && [ "$ELAPSED" -le 14 ]; then ok "the deadline returns near KB_PERM_WAIT_SECS (${ELAPSED}s for 5)"; else bad "deadline took ${ELAPSED}s"; fi
n="$(calls)"
if grep -qx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D/argv.$n" \
  && [ "$(jq -r '.session_id' "$D/body.$n")" = "sess-perm-1" ] \
  && [ "$(jq -r 'keys | join(",")' "$D/body.$n")" = "session_id" ]; then
  ok "at the deadline the hook reports its give-up, exactly once, as the last call"
else bad "no giveup at the deadline (last argv: $(tr '\n' ' ' <"$D/argv.$n"))"; fi
if [ "$(grep -lx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D"/argv.* | wc -l)" = 1 ]; then ok "one giveup call, not a loop"; else bad "several giveup calls"; fi
if [ "$(jq -r '.wait_secs' "$D/body.1")" = "5" ]; then ok "the announced wait is the clamped KB_PERM_WAIT_SECS"; else bad "wait_secs in the body"; fi

# The giveup is a last poll: a decision that landed in the last second is
# still printed.
run "$GOOD" FAKE_POLL_SEQ="pending" KB_PERM_WAIT_SECS=5 FAKE_GIVEUP_BODY='{"state":"allow"}'
if [ "$OUT" = "$ALLOW" ] && [ "$RC" -eq 0 ]; then ok "a tap in the last second: the giveup's answer is printed (allow)"; else bad "late allow lost (rc=$RC out=$OUT)"; fi
run "$GOOD" FAKE_POLL_SEQ="pending" KB_PERM_WAIT_SECS=5 FAKE_GIVEUP_BODY='{"state":"deny","message":"PINEAPPLE"}'
if [ "$OUT" = "$DENY_MSG" ]; then ok "a tap in the last second: the giveup's answer is printed (deny + message)"; else bad "late deny lost (out=$OUT)"; fi
run "$GOOD" FAKE_POLL_SEQ="pending" KB_PERM_WAIT_SECS=5 FAKE_GIVEUP_CODE=500 FAKE_GIVEUP_BODY=''
quiet "a failing giveup prints nothing"
run "$GOOD" FAKE_POLL_SEQ="pending" KB_PERM_WAIT_SECS=5 FAKE_GIVEUP_BODY='{"state":"gone"}'
quiet "a giveup answered gone prints nothing"

# How often it asks. A fake clock: `sleep` only moves the time `date` reports, and
# without EPOCHSECONDS (unset loses its meaning) the hook asks `date`.
cp -R "$FAKE/path" "$FAKE/clockpath"
rm -f "$FAKE/clockpath/date" "$FAKE/clockpath/sleep"
printf '#!/usr/bin/env bash\ncat "$FAKE_CLOCK"\n' >"$FAKE/clockpath/date"
printf '#!/usr/bin/env bash\necho $(( $(cat "$FAKE_CLOCK") + $1 )) >"$FAKE_CLOCK"\n' >"$FAKE/clockpath/sleep"
chmod +x "$FAKE/clockpath/date" "$FAKE/clockpath/sleep"
printf 'unset EPOCHSECONDS\n' >"$TMPROOT/noepoch.sh"
polls_over() { # <wait secs> [env...]: sets N to the number of polls of one unanswered wait
  local w="$1"
  shift
  echo 1000000 >"$TMPROOT/clock"
  run "$GOOD" PATH="$FAKE/clockpath" FAKE_CLOCK="$TMPROOT/clock" BASH_ENV="$TMPROOT/noepoch.sh" \
    FAKE_POLL_SEQ=pending KB_PERM_WAIT_SECS="$w" "$@"
  N="$(cat "$D/p" 2>/dev/null || echo 0)"
}
# 0..14 every second, then 15, 17, ... 119; the give-up is a call of its own.
polls_over 120
[ "$N" = 68 ] && ok "a 120 s wait polls every second for 15 s, then every 2 s (68 polls)" || bad "polls over 120 s: $N (want 68)"
[ "$(calls)" = 70 ] && ok "and still ends with one give-up" || bad "calls over 120 s: $(calls) (want 70)"
polls_over 40 KB_PERM_POLL_SECS=5
[ "$N" = 8 ] && ok "a longer KB_PERM_POLL_SECS is kept after the first 15 s" || bad "polls over 40 s at 5 s: $N (want 8)"

# Any other way of leaving without an answer reports it too.
run "$GOOD" FAKE_POLL_SEQ="http500"
quiet "a poll error prints nothing, even with a giveup"
n="$(calls)"
if grep -qx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D/argv.$n"; then ok "a poll error also reports the give-up"; else bad "no giveup after a poll error"; fi
run "$GOOD" FAKE_POLL_SEQ="gone"
if ! grep -lx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D"/argv.* >/dev/null 2>&1; then ok "gone needs no giveup (the daemon already closed it)"; else bad "giveup after gone"; fi
run "$GOOD" FAKE_POLL_SEQ="allow"
if ! grep -lx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D"/argv.* >/dev/null 2>&1; then ok "an answered request needs no giveup"; else bad "giveup after an answer"; fi

# --- gates: nothing posted at all ------------------------------------------------------
run "$GOOD" KB_PERM=0
quiet "KB_PERM=0 prints nothing"
[ "$(calls)" = 0 ] && ok "KB_PERM=0 contacts nobody" || bad "KB_PERM=0 called curl"
run "$GOOD" KB_SESSIONS_DIR=
quiet "no KB_SESSIONS_DIR prints nothing"
[ "$(calls)" = 0 ] && ok "no KB_SESSIONS_DIR contacts nobody" || bad "called curl"
run ""
quiet "empty stdin prints nothing"
run "not json"
quiet "malformed stdin prints nothing"
run '{"tool_name":"Bash"}'
quiet "a missing session_id prints nothing"
run '{"session_id":"s1"}'
quiet "a missing tool_name prints nothing"
run '"a string"'
quiet "a non-object payload prints nothing"
run '{"session_id":"bad id!","tool_name":"Bash"}'
quiet "a non-token session id prints nothing"
[ "$(calls)" = 0 ] && ok "a bad session id never reaches curl" || bad "bad sid reached curl"

BASH_BIN="$(command -v bash)"
# no jq / no curl: only the other tool's directory on PATH
mkdir -p "$TMPROOT/only-curl" "$TMPROOT/only-jq"
ln -sf "$FAKE/bin/curl" "$TMPROOT/only-curl/curl"
ln -sf "$(command -v jq)" "$TMPROOT/only-jq/jq"
OUT="$(printf '%s' "$GOOD" | env PATH="$TMPROOT/only-curl" FAKE_DIR="$TMPROOT/x" "$BASH_BIN" "$PERM" 2>/dev/null)"
RC=$?
quiet "no jq prints nothing"
OUT="$(printf '%s' "$GOOD" | env PATH="$TMPROOT/only-jq" "$BASH_BIN" "$PERM" 2>/dev/null)"
RC=$?
quiet "no curl prints nothing"

# --- hostile arguments land only inside the JSON body ---------------------------------------
PWN="$TMPROOT/pwned"
HOSTILE_CMD="\$(touch $PWN); \`touch $PWN\`; echo \"q\" 'x'
-rf --version"
hostile="$(jq -nc --arg c "$HOSTILE_CMD" '{session_id:"sess-h",tool_name:"Bash",tool_input:{command:$c}}')"
run "$hostile" FAKE_POLL_SEQ="allow"
[ "$OUT" = "$ALLOW" ] && ok "a hostile command still round-trips to a clean allow" || bad "hostile run (out=$OUT)"
got="$(jq -r '.tool_input.command' "$D/body.1")"
[ "$got" = "$HOSTILE_CMD" ] && ok "the hostile command is carried byte-exact inside the JSON body" || bad "body mangled the command"
[ ! -e "$PWN" ] && ok "nothing in the command was ever executed" || bad "the command was executed"
if grep -qF -e 'touch' "$D"/argv.*; then bad "an argument reached a curl argv"; else ok "no part of the tool input reaches an argv"; fi

# a huge string is cut before it is posted
big="$(jq -nc --arg c "$(head -c 20000 /dev/zero | tr '\0' 'a')" '{session_id:"sess-b",tool_name:"Write",tool_input:{file_path:"/w/a",content:$c}}')"
run "$big" FAKE_POLL_SEQ="allow"
len="$(jq -r '.tool_input.content | rtrimstr("...[truncated]") | length' "$D/body.1")"
[ "$len" = 4000 ] && ok "strings over 4000 characters are cut before posting, and marked" || bad "content length $len"
# PERMCARD: the command is what the operator decides on.
for n in 15000 20000; do
  cmd="$(jq -nc --arg c "$(head -c "$n" /dev/zero | tr '\0' 'a')" '{session_id:"sess-b",tool_name:"Bash",tool_input:{command:$c,description:"d"}}')"
  run "$cmd" FAKE_POLL_SEQ="allow"
  got="$(jq -r '.tool_input.command | "\(rtrimstr("...[truncated]") | length) \(endswith("...[truncated]"))"' "$D/body.1")"
  [ "$n" = 15000 ] && want="15000 false" || want="16000 true"
  [ "$got" = "$want" ] && ok "a command of $n characters: $want" || bad "a command of $n characters: $got (want $want)"
done

# --- an orphaned hook ends --------------------------------------------------------------------
D="$TMPROOT/orphan"
mkdir -p "$D"
printf '%s' "$GOOD" >"$D/in"
(
  env PATH="$FAKE/path" FAKE_DIR="$D" FAKE_POLL_SEQ=pending KB_PERM_WAIT_SECS=60 \
    bash -c '"$0" <"$1" >"$2" 2>/dev/null & echo $! >"$3"; sleep 1' "$PERM" "$D/in" "$D/out" "$D/pid"
)
pid="$(cat "$D/pid" 2>/dev/null)"
gone=0
for _ in 1 2 3 4 5 6 7 8 9 10; do
  kill -0 "$pid" 2>/dev/null || { gone=1; break; }
  sleep 1
done
if [ "$gone" = 1 ]; then ok "an orphaned hook (its parent is gone) exits within a few polls"; else bad "orphan still running"; kill "$pid" 2>/dev/null; fi
[ ! -s "$D/out" ] && ok "the orphan printed nothing" || bad "the orphan printed: $(cat "$D/out")"
if grep -lx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D"/argv.* >/dev/null 2>&1; then ok "the orphan reported its give-up"; else bad "the orphan did not report"; fi

# A signal (Claude's own timeout) is a way of leaving too.
D="$TMPROOT/signal"
mkdir -p "$D"
printf '%s' "$GOOD" >"$D/in"
env PATH="$FAKE/path" FAKE_DIR="$D" FAKE_POLL_SEQ=pending FAKE_GIVEUP_BODY='{"state":"allow"}' KB_PERM_WAIT_SECS=60 \
  bash "$PERM" <"$D/in" >"$D/out" 2>/dev/null &
spid=$!
sleep 2
kill -TERM "$spid" 2>/dev/null
gone=0
for _ in 1 2 3 4 5 6 7 8; do
  kill -0 "$spid" 2>/dev/null || { gone=1; break; }
  sleep 1
done
if [ "$gone" = 1 ]; then ok "a TERM ends the hook"; else bad "still running after TERM"; kill -KILL "$spid" 2>/dev/null; fi
if grep -lx 'http://127.0.0.1:4000/api/dispatch/perm/d-7/giveup' "$D"/argv.* >/dev/null 2>&1; then ok "a TERM reports the give-up"; else bad "no giveup after TERM"; fi
[ ! -s "$D/out" ] && ok "a signalled hook prints nothing (not even a late allow)" || bad "signalled hook printed: $(cat "$D/out")"

# --- static properties ---------------------------------------------------------------------------
word="ev""al"
if grep -vE '^[[:space:]]*#' "$PERM" | grep -qE "(^|[^A-Za-z_])${word}([^A-Za-z_]|\$)"; then bad "kb-perm.sh runs a dynamic-code builtin"; else ok "kb-perm.sh has no dynamic-code builtin"; fi
if grep -vE '^[[:space:]]*#' "$PERM" | grep -qE 'exit 2'; then bad "kb-perm.sh can exit 2"; else ok "kb-perm.sh never exits 2"; fi
if jq -e '
     .hooks.PermissionRequest as $g
     | ($g | length) == 1
     and ($g[0].hooks | length) == 2
     and ($g[0].hooks[0].command | endswith("kb-beat-permission.sh\""))
     and ($g[0].hooks[0].timeout == 5)
     and ($g[0].hooks[1].command == "\"${CLAUDE_PLUGIN_ROOT}/hooks/kb-perm.sh\"")
     and ($g[0].hooks[1].timeout == 130)' "$HOOKS_DIR/hooks.json" >/dev/null 2>&1; then
  ok "hooks.json: kb-perm.sh joins the PermissionRequest group (130 s), the observer is untouched"
else bad "hooks.json wiring"; fi

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
