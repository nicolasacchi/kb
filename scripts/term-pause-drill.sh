#!/usr/bin/env bash
# term-pause-drill.sh - operator-run host drill for "Pause to free memory" (BPH-S4).
#
# NEVER run in CI. Run it by hand, on the kb host, in a quiet window, as the
# user that owns the kb-term runner. It proves the whole chain on THROWAWAY
# terminals it creates itself:
#
#   1. preflight   the runner answers, the kb-term@ cgroup path resolves and its
#                  memory files are readable, user.slice PSI is readable.
#   2. oom         a throwaway terminal whose unit is capped (MemoryMax, no swap)
#                  gets a real memory hog started inside the unit's cgroup, so the
#                  KERNEL oom-kills it. Three sub-checks: (a) child kill: with the
#                  host's OOMPolicy=continue the holder LIVES and no exit record
#                  exists (under the shipped default `stop` the row says
#                  oom_kill instead); (b) holder kill: SIGKILL of the main pid
#                  ends the unit with Result=signal, the row reaches ended reason
#                  signal|oom_kill and the exit record survives the reap guard;
#                  (c) a cgroup SIGKILL probe whose systemd result is recorded.
#   3. pause       a second throwaway terminal is paused through `kb-term pause
#                  <id>` (the runner's guarded manual pause; a build without the
#                  verb fails the phase): checks the paused record, row, event, the freed
#                  memory, and a Resume that lands on the same id.
#   4. trace       a PSI / swap / MemAvailable trace of the whole run, for tuning
#                  the arm thresholds against real numbers.
#
# SAFETY (the drill never touches anything it did not create):
#   * every id it acts on is minted by `kb-term new` in THIS run, was absent from
#     `kb-term ls` before, and is recorded in the run's own state file;
#   * every systemctl / tmux / kb-term call goes through guard_owned or
#     guard_unit, which refuse an id that is not in that file or a unit name
#     that is not exactly kb-term@<that id>.service;
#   * the cap is clamped (64..2048 MiB) and the hog must exceed it, so the
#     kernel kills the hog inside the capped unit and never reaches host memory;
#   * it never edits /etc, oomd config, kb.toml or any unit file (the cap is a
#     runtime property of the throwaway unit and dies with it);
#   * it never talks to the kb daemon except to READ events (`kb events`).
#
# Usage:
#   scripts/term-pause-drill.sh [--yes] [--phase preflight|oom|pause|all]
#                               [--cap-mib N] [--hog-mib N] [--harness omp|claude]
#                               [--ledger PATH] [--work DIR] [--quiet-check-off]
#
#   --yes            skip the "box is quiet and I am present" confirmation
#   --cap-mib N      MemoryMax of the throwaway unit (default 256)
#   --hog-mib N      what the hog tries to allocate (default 2x the cap)
#   --harness H      harness of the throwaway terminals (default omp). It must be
#                    installed and on the RUNNER's PATH (kb-term doctor checks it)
#   --ledger PATH    the daemon's term-pauses ledger.jsonl, when it is readable
#                    from this host; without it that check is SKIPped
#   --work DIR       where the log, trace and state file go (default: a new
#                    mktemp dir, kept)
#
# Exit status: 0 = every check PASSed or SKIPped, 1 = at least one FAIL,
# 2 = usage / refused to start.
#
# The omp "mid-subagent veto" and "oomd does not fire first" steps need a real
# agent run and a real pressure episode; they are printed as a manual checklist
# at the end (see docs/terminal-pause.md "The host drill").

set -u -o pipefail

PHASE=all
YES=0
CAP_MIB=256
HOG_MIB=""
HARNESS=omp
LEDGER=""
WORK=""
QUIET_CHECK=1

die() { printf 'drill: %s\n' "$*" >&2; exit 2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --yes) YES=1 ;;
    --phase) PHASE="${2:-}"; shift ;;
    --cap-mib) CAP_MIB="${2:-}"; shift ;;
    --hog-mib) HOG_MIB="${2:-}"; shift ;;
    --harness) HARNESS="${2:-}"; shift ;;
    --ledger) LEDGER="${2:-}"; shift ;;
    --work) WORK="${2:-}"; shift ;;
    --quiet-check-off) QUIET_CHECK=0 ;;
    -h | --help) sed -n '2,/^set -u/p' "$0" | sed 's/^# \{0,1\}//' | sed '$d'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
  shift
done

case "$PHASE" in preflight | oom | pause | all) ;; *) die "bad --phase: $PHASE" ;; esac
case "$HARNESS" in omp | claude | codex | grok | opencode) ;; *) die "bad --harness: $HARNESS" ;; esac
case "$CAP_MIB" in '' | *[!0-9]*) die "--cap-mib must be a number" ;; esac
[ "$CAP_MIB" -ge 64 ] && [ "$CAP_MIB" -le 2048 ] || die "--cap-mib must be 64..2048"
[ -n "$HOG_MIB" ] || HOG_MIB=$((CAP_MIB * 2))
case "$HOG_MIB" in '' | *[!0-9]*) die "--hog-mib must be a number" ;; esac
[ "$HOG_MIB" -gt "$CAP_MIB" ] || die "--hog-mib must exceed --cap-mib (the kernel must kill the hog inside the unit)"
[ "$HOG_MIB" -le 8192 ] || die "--hog-mib above 8192 refused"

for need in kb-term systemctl jq python3; do
  command -v "$need" >/dev/null 2>&1 || die "$need is required on PATH"
done
HAVE_KB=0
command -v kb >/dev/null 2>&1 && HAVE_KB=1

[ "$(id -u)" -ne 0 ] || die "refusing to run as root: run as the user that owns the kb-term runner"

if [ -z "$WORK" ]; then
  WORK="$(mktemp -d "${TMPDIR:-/tmp}/kb-pause-drill.XXXXXX")" || die "mktemp failed"
else
  mkdir -p "$WORK" || die "cannot create $WORK"
fi
STATE="$WORK/created-ids"
LOG="$WORK/drill.log"
TRACE="$WORK/trace.tsv"
EVENTS="$WORK/events.ndjson"
HOG="$WORK/hog.py"
: >"$STATE"
: >"$LOG"
: >"$EVENTS"
TRACE_PID=""
EVENTS_PID=""

PASS=0
FAIL=0
SKIP=0
say() { printf '%s\n' "$*" | tee -a "$LOG"; }
pass() { PASS=$((PASS + 1)); say "PASS  $*"; }
fail() { FAIL=$((FAIL + 1)); say "FAIL  $*"; }
skip() { SKIP=$((SKIP + 1)); say "SKIP  $*"; }

# The hog: touches every page so the memory is really charged to the cgroup.
cat >"$HOG" <<'PY'
import sys
import time

limit_mib = int(sys.argv[1])
blocks = []
while len(blocks) * 8 < limit_mib:
    blk = bytearray(8 << 20)
    for off in range(0, len(blk), 4096):
        blk[off] = 1
    blocks.append(blk)
    time.sleep(0.01)
time.sleep(600)
PY

# ---------------------------------------------------------------- guard rails

ID_RE='^[A-Za-z0-9_-]{4,64}$'

guard_owned() { # <id> : refuse anything this run did not create
  local id="$1"
  [[ "$id" =~ $ID_RE ]] || { say "REFUSED: malformed id '$id'"; return 1; }
  grep -Fxq -- "$id" "$STATE" || { say "REFUSED: '$id' was not created by this drill run"; return 1; }
  return 0
}

unit_of() { printf 'kb-term@%s.service' "$1"; }

guard_unit() { # <id> <unit> : the unit must be exactly kb-term@<owned id>.service
  guard_owned "$1" || return 1
  [ "$2" = "$(unit_of "$1")" ] || { say "REFUSED: unit '$2' is not kb-term@$1.service"; return 1; }
}

ids_now() { kb-term ls --json 2>/dev/null | jq -r '[.. | objects | .id? | strings] | unique[]' 2>/dev/null; }

new_throwaway() { # <label> -> prints the new id; records it
  local label="$1" before after id cwd
  before="$(ids_now)"
  cwd="$WORK/cwd-$label"
  mkdir -p "$cwd"
  id="$(kb-term new "$HARNESS" --cwd "$cwd" --no-attach 2>>"$LOG" | tail -n 1 | tr -d '[:space:]')"
  [[ "$id" =~ $ID_RE ]] || { say "kb-term new did not print a usable id (got '$id')"; return 1; }
  if printf '%s\n' "$before" | grep -Fxq -- "$id"; then
    say "REFUSED: id '$id' already existed before this run"
    return 1
  fi
  after="$(ids_now)"
  printf '%s\n' "$after" | grep -Fxq -- "$id" || { say "new id '$id' is not in kb-term ls"; return 1; }
  printf '%s\n' "$id" >>"$STATE"
  printf '%s' "$id"
}

cgroup_dir() { # <id> -> /sys/fs/cgroup/... of the unit's control group
  local id="$1" cg
  guard_unit "$id" "$(unit_of "$id")" || return 1
  cg="$(systemctl --user show -p ControlGroup --value "$(unit_of "$id")" 2>/dev/null)"
  [ -n "$cg" ] && [ -d "/sys/fs/cgroup$cg" ] || return 1
  printf '/sys/fs/cgroup%s' "$cg"
}

cleanup() {
  local id
  while IFS= read -r id; do
    [ -n "$id" ] || continue
    guard_owned "$id" || continue
    # the runner's own kill op; a no-op for an id that already ended
    kb-term kill "$id" --grace 5 >>"$LOG" 2>&1 || true
  done <"$STATE"
  [ -z "$TRACE_PID" ] || kill "$TRACE_PID" 2>/dev/null || true
  [ -z "$EVENTS_PID" ] || kill "$EVENTS_PID" 2>/dev/null || true
  say "work dir kept: $WORK"
}
trap cleanup EXIT

# ---------------------------------------------------------------- traces

psi_avg10() { # <file> <some|full>
  awk -v k="$2" '$1 == k { for (i = 1; i <= NF; i++) if ($i ~ /^avg10=/) { sub("avg10=", "", $i); print $i } }' "$1" 2>/dev/null
}

USER_SLICE_CG="/sys/fs/cgroup/user.slice"
[ -r "$USER_SLICE_CG/memory.pressure" ] || USER_SLICE_CG=""

sample_line() {
  local now full some avail swt swf
  now="$(date +%s)"
  full="NA"
  some="NA"
  if [ -n "$USER_SLICE_CG" ]; then
    full="$(psi_avg10 "$USER_SLICE_CG/memory.pressure" full)"
    some="$(psi_avg10 "$USER_SLICE_CG/memory.pressure" some)"
  fi
  avail="$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)"
  swt="$(awk '/^SwapTotal:/ { print int($2 / 1024) }' /proc/meminfo)"
  swf="$(awk '/^SwapFree:/ { print int($2 / 1024) }' /proc/meminfo)"
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$now" "${full:-NA}" "${some:-NA}" "$avail" "$swt" "$swf"
}

start_trace() {
  printf 'unix\tuser_slice_full_avg10\tuser_slice_some_avg10\tmem_available_mib\tswap_total_mib\tswap_free_mib\n' >"$TRACE"
  ( while :; do sample_line >>"$TRACE"; sleep 2; done ) &
  TRACE_PID=$!
}

start_events() {
  [ "$HAVE_KB" -eq 1 ] || return 0
  [ -z "$EVENTS_PID" ] || return 0
  # server-side filtered, one NDJSON line per event; read-only
  kb events --follow --json --types 'term.*' >"$EVENTS" 2>>"$LOG" &
  EVENTS_PID=$!
}

wait_for() { # <seconds> <cmd...> : poll once a second
  local n="$1" i
  shift
  for ((i = 0; i < n; i++)); do
    "$@" && return 0
    sleep 1
  done
  return 1
}

row_json() { # <id> : the row of kb-term ls for that id (any shape that carries .id)
  kb-term ls --json 2>/dev/null | jq -c --arg id "$1" '[.. | objects | select(.id? == $id)] | first // empty'
}

row_has() { # <id> <regex>
  row_json "$1" | grep -Eq -- "$2"
}

event_seen() { # <id> <regex>
  [ -s "$EVENTS" ] && grep -F -- "$1" "$EVENTS" | grep -Eq -- "$2"
}

ledger_seen() { # <id> <regex>
  [ -n "$LEDGER" ] && [ -r "$LEDGER" ] && grep -F -- "$1" "$LEDGER" | grep -Eq -- "$2"
}

ask_yn() { # <question> -> 0 yes, 1 no, 2 not interactive
  local a
  [ -t 0 ] || return 2
  printf '%s [y/n] ' "$1" >&2
  read -r a
  [ "$a" = y ] || [ "$a" = Y ]
}

# ---------------------------------------------------------------- phases

phase_preflight() {
  say "== preflight =="
  if kb-term ls --json >/dev/null 2>&1; then pass "the runner answers (kb-term ls)"; else fail "the runner does not answer (kb-term ls failed); nothing else can run"; return 1; fi
  if kb-term doctor >>"$LOG" 2>&1; then pass "kb-term doctor reports no FAIL"; else fail "kb-term doctor reports a FAIL (see $LOG)"; fi
  if [ -n "$USER_SLICE_CG" ]; then
    pass "user.slice memory.pressure is readable (full avg10 $(psi_avg10 "$USER_SLICE_CG/memory.pressure" full))"
  else
    fail "/sys/fs/cgroup/user.slice/memory.pressure is not readable: the policy cannot sample oomd's own signal"
  fi
  if [ "$QUIET_CHECK" -eq 1 ] && [ -n "$USER_SLICE_CG" ]; then
    local f
    f="$(psi_avg10 "$USER_SLICE_CG/memory.pressure" full)"
    if awk -v f="${f:-0}" 'BEGIN { exit !(f < 5) }'; then
      pass "the box is quiet (user.slice full avg10 $f < 5)"
    else
      fail "the box is not quiet (user.slice full avg10 $f >= 5): run the drill later or pass --quiet-check-off"
      return 1
    fi
  fi
  local sw
  sw="$(awk '/^SwapTotal:/ { t = $2 } /^SwapFree:/ { f = $2 } END { if (t > 0) printf "%d", (t - f) * 100 / t; else print 0 }' /proc/meminfo)"
  say "info  swap used ${sw}% (oomd's swap rule is 80%; the policy arms at 70% with low MemAvailable)"
  return 0
}

unit_prop() { # <id> <property> : a systemd property of the OWNED unit only
  guard_unit "$1" "$(unit_of "$1")" || return 1
  systemctl --user show -p "$2" --value "$(unit_of "$1")" 2>/dev/null
}

phase_oom() {
  say "== oom: a kernel oom-kill inside a capped throwaway unit, then a holder kill =="
  local id unit cg tmuxbin sock f kills=0 seen=0 policy result pid
  id="$(new_throwaway oom)" || { fail "could not create the throwaway terminal"; return 1; }
  unit="$(unit_of "$id")"
  say "info  throwaway terminal $id ($unit), harness $HARNESS"
  guard_unit "$id" "$unit" || return 1
  cg="$(cgroup_dir "$id")" || { fail "cannot resolve the cgroup of $unit"; return 1; }
  say "info  cgroup $cg"
  local missing=""
  for f in memory.current memory.peak memory.stat memory.swap.current memory.events memory.pressure cpu.stat; do
    [ -r "$cg/$f" ] || missing="$missing $f"
  done
  if [ -z "$missing" ]; then pass "the unit's memory files are readable without root"; else fail "unreadable under the unit cgroup:$missing"; fi

  policy="$(unit_prop "$id" OOMPolicy)"
  say "info  the unit's OOMPolicy is '${policy:-unknown}' (the host drop-in sets continue; the shipped default is stop)"

  # The cap is a RUNTIME property of this one throwaway unit; no file is written.
  if systemctl --user set-property --runtime "$unit" "MemoryMax=${CAP_MIB}M" "MemorySwapMax=0" >>"$LOG" 2>&1; then
    pass "capped $unit at ${CAP_MIB} MiB, no swap (runtime only)"
  else
    fail "could not cap $unit (is the memory controller delegated to the user manager?)"
    return 1
  fi

  # The hog runs as a tmux window of THIS terminal's own server, so it lives in
  # the unit's cgroup and the kernel (not oomd) kills it at the cap.
  tmuxbin="${KB_TMUX_BIN:-$HOME/.local/libexec/kb-term/tmux}"
  sock="/run/kb-term/s/$id.sock"
  { [ -x "$tmuxbin" ] && [ -S "$sock" ]; } || { fail "tmux binary or socket for $id not found ($tmuxbin, $sock)"; return 1; }
  start_events
  say "info  (a) child kill: starting a memory hog (grows to ${HOG_MIB} MiB) inside $unit"
  "$tmuxbin" -S "$sock" new-window -d "python3 $HOG $((HOG_MIB))" >>"$LOG" 2>&1 || { fail "could not start the hog window"; return 1; }

  # a real oom-kill: the unit's memory.events oom_kill counter
  for _ in $(seq 1 90); do
    [ -r "$cg/memory.events" ] || break # the cgroup is gone: the unit stopped
    kills="$(awk '$1 == "oom_kill" { print $2 }' "$cg/memory.events" 2>/dev/null)"
    if [ "${kills:-0}" -ge 1 ]; then seen=1; break; fi
    sleep 1
  done
  result="$(unit_prop "$id" Result)"
  if [ "$seen" -eq 1 ] || [ "$result" = oom-kill ]; then
    pass "the kernel oom-killed inside $unit (memory.events oom_kill=${kills:-?}, unit result '${result:-n/a}')"
  else
    fail "no oom-kill observed in 90 s (unit result '${result:-n/a}'); the hog may not have started"
  fi

  say "info  waiting up to 30 s for the chain to settle"
  if [ "$policy" = continue ]; then
    # OOMPolicy=continue: the kernel kills the hog (a child) and the HOLDER LIVES.
    # No exit record exists, so the row has no ended block and no event fires.
    sleep 5
    if [ "$(unit_prop "$id" ActiveState)" = active ]; then pass "(a) the holder survived the child kill (OOMPolicy=continue): the terminal stays up"; else fail "(a) the unit is no longer active after a child kill under OOMPolicy=continue"; fi
    if row_json "$id" | jq -e '.ended == null' >/dev/null 2>&1; then pass "(a) no exit record and no ended row, as expected for a child kill"; else fail "(a) the row for $id carries an ended block after a child kill (row: $(row_json "$id"))"; fi
    if [ "$HAVE_KB" -eq 1 ]; then
      if event_seen "$id" 'term\.ended'; then fail "(a) a term.ended event fired for a child kill"; else pass "(a) no term.ended event for a child kill"; fi
    fi
    phase_oom_holder_kill "$id" || true
  else
    # Shipped default (OOMPolicy=stop): the whole unit result is oom-kill.
    if wait_for 30 row_has "$id" 'oom_kill'; then pass "the row says oom_kill (the ended record, not inferred)"; else fail "the row for $id does not carry oom_kill (row: $(row_json "$id"))"; fi
    if [ "$HAVE_KB" -eq 1 ]; then
      if wait_for 30 event_seen "$id" 'oom_kill|signal'; then pass "the daemon fired term.ended with reason oom_kill or signal"; else fail "no ended event with oom_kill or signal for $id in $EVENTS"; fi
    else
      skip "kb is not on PATH: the term.ended event was not checked"
    fi
    ledger_check_ended "$id"
  fi
  phase_oomd_probe || true
  ask_yn "Did the browser show the terminal as Ended (with Resume) or 'Stopped by the out-of-memory killer' for the holder kill?"
  case $? in
    0) pass "operator confirmed the card" ;;
    2) skip "not interactive: the card was not confirmed" ;;
    *) fail "operator did not see the expected card" ;;
  esac
}

ledger_check_ended() { # <id> : the daemon ledger row for a killed holder
  if [ -n "$LEDGER" ]; then
    if wait_for 30 ledger_seen "$1" '"kind":"ended_seen".*"reason":"(signal|oom_kill)"|"reason":"(signal|oom_kill)".*"kind":"ended_seen"'; then pass "the ledger recorded the kill as ended_seen (reason signal or oom_kill)"; else fail "no ended_seen signal/oom_kill row for $1 in $LEDGER"; fi
  else
    skip "no --ledger given: the ledger row was not checked"
  fi
}

# (b) holder kill: the shape the host really produces. Under OOMPolicy=continue
# a kernel kill of the MAIN process ends the unit with Result=signal.
phase_oom_holder_kill() { # <id>
  local id="$1" unit pid
  unit="$(unit_of "$id")"
  guard_unit "$id" "$unit" || return 1
  pid="$(unit_prop "$id" MainPID)"
  case "$pid" in '' | 0 | *[!0-9]*) fail "(b) the unit has no main pid to kill"; return 1 ;; esac
  say "info  (b) holder kill: SIGKILL of main pid $pid of $unit"
  kill -KILL "$pid" 2>>"$LOG" || { fail "(b) could not signal pid $pid"; return 1; }
  if wait_for 60 row_has "$id" '"reason":"(signal|oom_kill)"'; then
    pass "(b) the row reached ended reason signal or oom_kill (the exit record survived the host reap guard)"
  else
    fail "(b) the row for $id has no signal/oom_kill ended reason (row: $(row_json "$id")); if the host reap-on-abnormal-exit.conf drop-in is still installed it deletes the record first (docs/terminal-pause.md, host steps)"
  fi
  if [ "$HAVE_KB" -eq 1 ]; then
    if wait_for 30 event_seen "$id" 'signal|oom_kill'; then pass "(b) the daemon fired term.ended with reason signal or oom_kill"; else fail "(b) no ended event for $id in $EVENTS"; fi
  fi
  ledger_check_ended "$id"
}

# (c) oomd-style probe: a cgroup SIGKILL of a THIRD owned throwaway unit. The
# result systemd reports for it is written down (docs/spike-findings.md): on
# this host oomd kills may read "signal" (Ended + Resume), not "oom_kill".
phase_oomd_probe() {
  local id unit result
  id="$(new_throwaway oomd-probe)" || { fail "(c) could not create the probe terminal"; return 1; }
  unit="$(unit_of "$id")"
  guard_unit "$id" "$unit" || return 1
  sleep 3
  say "info  (c) cgroup SIGKILL probe of $unit (the shape of a systemd-oomd kill)"
  systemctl --user kill --signal=SIGKILL "$unit" >>"$LOG" 2>&1 || { fail "(c) systemctl kill failed"; return 1; }
  wait_for 30 row_has "$id" '"ended"' || true
  result="$(unit_prop "$id" Result)"
  say "info  (c) a cgroup SIGKILL ends kb-term@$id with Result='${result:-unknown}'; row: $(row_json "$id")"
  printf 'cgroup-sigkill Result=%s row=%s\n' "${result:-unknown}" "$(row_json "$id")" >"$WORK/oomd-probe.txt"
  pass "(c) recorded the cgroup SIGKILL result in $WORK/oomd-probe.txt (copy it to docs/spike-findings.md)"
}

phase_pause() {
  say "== pause: a real controlled pause of a throwaway terminal =="
  local id unit cg before="" t0 t1 pid
  id="$(new_throwaway pause)" || { fail "could not create the throwaway terminal"; return 1; }
  unit="$(unit_of "$id")"
  guard_unit "$id" "$unit" || return 1
  say "info  throwaway terminal $id ($unit)"
  start_events
  sleep 5
  if cg="$(cgroup_dir "$id")"; then before="$(cat "$cg/memory.current" 2>/dev/null)"; fi
  say "info  memory.current before the pause: ${before:-unknown} bytes"
  t0="$(date +%s)"
  if ! kb-term pause --help >/dev/null 2>&1; then
    fail "this kb-term has no pause verb (install the BPH-S1 runner); nothing was paused"
    return 1
  fi
  say "info  pausing through kb-term pause $id (manual, guarded)"
  if kb-term pause "$id" >>"$LOG" 2>&1; then pass "the runner accepted the pause"; else fail "kb-term pause refused or failed (see $LOG)"; fi
  if wait_for 60 row_has "$id" 'paused_manual|paused_memory'; then
    t1="$(date +%s)"
    pass "the row says paused (in $((t1 - t0)) s)"
  else
    fail "the row for $id never reached a paused reason (row: $(row_json "$id"))"
  fi
  pid="$(systemctl --user show -p MainPID --value "$unit" 2>/dev/null)"
  if [ -n "$pid" ] && [ "$pid" != 0 ]; then
    fail "the unit $unit still has a main process ($pid) after the pause: a paused terminal must hold no memory"
  else
    pass "no holder remains: the unit's memory is freed (before: ${before:-unknown} bytes)"
  fi
  if [ "$HAVE_KB" -eq 1 ]; then
    if wait_for 30 event_seen "$id" 'paused_manual|paused_memory'; then pass "the daemon event carried the paused reason"; else fail "no paused event for $id in $EVENTS"; fi
  else
    skip "kb is not on PATH: events were not checked"
  fi
  if [ -n "$LEDGER" ]; then
    # a throwaway terminal has no daemon pause_planned row: the ended tick
    # ingests the runner's exit record as kind pause (reason paused_manual)
    if wait_for 30 ledger_seen "$id" '"kind":"pause"'; then pass "the ledger recorded the pause (ingested from the runner's exit record)"; else fail "no kind=pause row for $id in $LEDGER"; fi
  else
    skip "no --ledger given: the ledger row was not checked"
  fi
  ask_yn "Did the browser show 'Paused to free memory' with a Resume button, and a notification?"
  case $? in
    0) pass "operator confirmed the paused card and the notification" ;;
    2) skip "not interactive: the notification was not confirmed" ;;
    *) fail "operator did not see the paused card or the notification" ;;
  esac
  ask_yn "Press Resume in the SPA now. Did it land on the same URL with the same terminal id?"
  case $? in
    0) pass "Resume kept the id $id" ;;
    2) skip "not interactive: Resume was not confirmed" ;;
    *) fail "Resume did not land on the same terminal id" ;;
  esac
}

# ---------------------------------------------------------------- main

say "kb pause drill, work dir $WORK"
say "phase: $PHASE, harness: $HARNESS, cap: ${CAP_MIB} MiB, hog: ${HOG_MIB} MiB"
say "This creates throwaway terminals and a memory hog INSIDE a capped throwaway unit."
say "It never acts on a terminal it did not create."
if [ "$YES" -ne 1 ]; then
  ask_yn "Is the box quiet and are you present to watch the browser?" || die "not confirmed (use --yes in a non-interactive run you attend)"
fi

start_trace

rc=0
case "$PHASE" in
  preflight) phase_preflight || rc=1 ;;
  oom) phase_preflight && phase_oom || rc=1 ;;
  pause) phase_preflight && phase_pause || rc=1 ;;
  all)
    if phase_preflight; then
      phase_oom || rc=1
      phase_pause || rc=1
    else
      rc=1
    fi
    ;;
esac

say ""
say "== trace =="
if [ -s "$TRACE" ]; then
  awk -F'\t' 'NR > 1 && $2 != "NA" { if ($2 + 0 > m) m = $2 + 0; n++ } END { if (n) printf "info  peak user.slice full avg10 %.2f over %d samples (arm threshold 30, oomd 80)\n", m, n }' "$TRACE" | tee -a "$LOG"
  say "info  full trace: $TRACE"
fi

say ""
say "== manual checklist (needs a real agent run; see docs/terminal-pause.md) =="
say "  [ ] omp mid-subagent: start 4 subagents in a throwaway omp terminal, let the turn end; its row must read Waiting with a count and Next to pause must show 'busy'"
say "  [ ] forced stop: a throwaway terminal whose harness ignores the exit keys is stopped, not cleanly (the row says so)"
say "  [ ] oomd does not fire first: journalctl -u systemd-oomd shows no kill of a kb-term@ unit during this run"
say "  [ ] optional: the oomd pre-kill hook, when the operator enabled it, labels an oomd kill with its facts"
say ""
say "result: PASS=$PASS FAIL=$FAIL SKIP=$SKIP"
if [ "$FAIL" -eq 0 ] && [ "$rc" -eq 0 ]; then exit 0; fi
exit 1
