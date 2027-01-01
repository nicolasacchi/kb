#!/usr/bin/env bash
# Run the hook test scripts of ci.yml's `hook-omp` job in four parallel lanes.
#
# Run one after another the first ten scripts measured 276 s, nearly all of it
# waiting on bun startups and deliberate timeouts rather than on a CPU. They
# are hermetic (each builds its own mktemp sandbox with fake `kb` / `curl` /
# daemon fixtures), so they can overlap - with one exception: the scripts of
# lane 4 are the only users of real sockets. test-beat.sh assumes
# 127.0.0.1:39217 is closed; test-ask.sh, test-omp-perm.sh,
# test-omp-words.sh and test-omp-back.sh bind port 0 and assert that no stray
# request arrives. Those five therefore stay serial with each other, in this order. Lane sums
# measured ~81 / 73 / 66 / 56 s before test-omp-words.sh (a few seconds).
#
# Scripts inside a lane run serially. Every script runs even after a failure
# (hence `set -u` without `-e`) and gets its own log; the logs are printed
# once all lanes are done, one `::group::` per script, so parallel output
# never interleaves. Exit 1 when any script fails, when a script left no
# result (its lane died) or when the number of scripts run is not EXPECTED.
#
# The environment passes through untouched: KB_REQUIRE_BUN=1 (set by the CI
# job) turns an absent bun into a failure instead of a skip.
#
# Usage: run-lanes.sh [--list]
#   --list  print "<lane> <script>" for every script and exit.
set -u

EXPECTED=19

LANE_1=(
  # OL PRES4 - kb-omp.ts's tool_call path hand-off and blocked/unblocked beats.
  test-omp-beats.sh
)
LANE_2=(
  # kb-omp.ts's env/identity/slate surface (v0.44 X6: these used to SKIP
  # wherever bun was absent, i.e. in CI, so they pinned nothing).
  test-omp-slate.sh
  # KBCMD - kb_search: the commands it runs, the reference it opens, its size.
  test-omp-search.sh
  # DISP34 - the dispatch extension channel (watch child, gates, delivery seam).
  test-omp-dispatch.sh
  # v0.45 OC - the capture spawn path: owned (own process group),
  # terminated on timeout/abort, omp's group never signalled.
  test-omp-capture-lifecycle.sh
)
LANE_3=(
  # DISP42 - the Claude permission hook (fake curl, nothing prints on any fall-through path).
  test-perm.sh
  # kb-status-tee.sh, the statusLine pass-through wrapper, and the
  # floor/dedupe marker it shares with kb-beat.sh.
  test-status-tee.sh
  # A6 - the commit-trailer matrix.
  test-git-trailer.sh
  # A session omp stopped saving: noticed, copied, said once, captured from the copy.
  test-omp-save.sh
  # WAYS-LEFT - the repair that captures again what older omp captures left out.
  test-omp-left.sh
  # The wake sentence on `kb desk`, for a Claude Code and an omp session start.
  test-wake-desk.sh
  # The weekly care of the memories (python3 stdlib; fake kb, claude and omp).
  test-memory-care.sh
  # The start text on the groups of terminals, for both as well.
  test-wake-group.sh
  # WAYS-ACT - the sentence at the start of another way, for both tools.
  test-way-start.sh
)
# Lane 4: the real-socket users (see the header). Keep them in one lane.
LANE_4=(
  # OL PRES1 - the write-tool beat path matrix, KB_BEAT_PATHS=0 and
  # repo-identity caching (git + jq are preinstalled on the runner).
  test-beat.sh
  # DISP41 - kb-ask.sh against a fake daemon (python3 stdlib): the exact
  # updatedInput golden, and every other path prints nothing.
  test-ask.sh
  # DISP44 - omp permission capture (fake daemon, recording resolveToolApproval).
  test-omp-perm.sh
  # LIVEWORDS - the message omp is writing (rules on a fake clock, fake daemon).
  test-omp-words.sh
  # WAYS-LEFT - omp says a go-back at once (fake daemon).
  test-omp-back.sh
)
LANES=(LANE_1 LANE_2 LANE_3 LANE_4)

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 1

case "${1:-}" in
  '') ;;
  --list)
    for lane in "${LANES[@]}"; do
      declare -n scripts="${lane}"
      for script in "${scripts[@]}"; do
        printf '%s %s\n' "${lane#LANE_}" "${script}"
      done
    done
    exit 0 ;;
  *)
    printf 'usage: run-lanes.sh [--list]\n' >&2
    exit 2 ;;
esac

logs="$(mktemp -d)" || { printf 'run-lanes: mktemp -d failed\n' >&2; exit 1; }
trap 'rm -rf "${logs}"' EXIT

run_lane() {
  # One lane: its scripts in order, each with its own log, stdin closed off
  # and "<exit code> <seconds>" recorded only once the script has returned.
  local script start rc
  # bash starts a background job of a non-interactive shell with SIGINT and
  # SIGQUIT ignored, and an ignored signal stays ignored in every child.
  # Restore the dispositions the scripts get when run one by one.
  trap - INT QUIT
  for script in "$@"; do
    start="${SECONDS}"
    bash "${here}/${script}" >"${logs}/${script}.log" 2>&1 </dev/null
    rc=$?
    printf '%s %s\n' "${rc}" "$(( SECONDS - start ))" >"${logs}/${script}.rc"
  done
}

total=0
for lane in "${LANES[@]}"; do
  declare -n scripts="${lane}"
  total=$(( total + ${#scripts[@]} ))
  ( run_lane "${scripts[@]}" ) &
done
printf 'run-lanes: %s scripts in %s lanes; the logs follow once every lane is done\n' "${total}" "${#LANES[@]}"
wait

ran=0
failed=0
for lane in "${LANES[@]}"; do
  declare -n scripts="${lane}"
  for script in "${scripts[@]}"; do
    rc="no result"
    secs="?"
    if [ -r "${logs}/${script}.rc" ] && read -r rc secs <"${logs}/${script}.rc"; then
      ran=$(( ran + 1 ))
    fi
    printf '::group::%s (exit %s, %ss)\n' "${script}" "${rc}" "${secs}"
    cat "${logs}/${script}.log" 2>/dev/null
    printf '::endgroup::\n'
    if [ "${rc}" != "0" ]; then
      printf '::error::%s failed (exit %s, lane %s)\n' "${script}" "${rc}" "${lane#LANE_}"
      failed=$(( failed + 1 ))
    fi
  done
done

if [ "${ran}" -ne "${EXPECTED}" ]; then
  printf '::error::run-lanes ran %s hook test scripts, expected %s\n' "${ran}" "${EXPECTED}"
  failed=$(( failed + 1 ))
fi

printf 'run-lanes: %s of %s scripts ran in %ss, %s problem(s)\n' "${ran}" "${EXPECTED}" "${SECONDS}" "${failed}"
[ "${failed}" -eq 0 ] || exit 1
