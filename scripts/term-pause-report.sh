#!/usr/bin/env bash
# term-pause-report.sh - weekly summary of what "Pause to free memory" did (BPH-S4).
#
# Read-only. It reads the pause ledger (kb-term-pauses/1, one JSON row per line)
# and, optionally, `kb-term doctor --json`, and prints the numbers the
# operator needs to judge the policy: what it did, what it would have done
# (dry_run), why it declined, whether it was forced, whether pausing helped,
# and whether the host's out-of-memory killer still got a terminal first.
#
# Usage:
#   scripts/term-pause-report.sh --ledger PATH [--doctor FILE|-] [--days N]
#   kb-term doctor --json | scripts/term-pause-report.sh --ledger PATH --doctor -
#
#   --ledger PATH   the daemon's <state>/term-pauses/ledger.jsonl (and, with it,
#                   any rotated ledger.<gen>.jsonl beside it, read oldest first)
#   --doctor FILE   saved `kb-term doctor --json` output, or - for stdin; the
#                   memory_psi, holder_cgroup, exit_records and oomd_prekill rows
#                   are echoed (pause mode and last act live in GET /api/terms/memory)
#   --days N        window, default 7
#
# Field names read from a ledger row (the first present wins):
#   kind  = .kind // .ev // .type        pause_planned|pause|would_pause|pause_cancelled|
#                                        pause_failed|resume|remove|keep|unkeep|ended_seen
#   when  = .at // .at_unix // .ts       unix seconds
#   term  = .term // .id
#   by (policy|operator|...), reason, why (the closed decline / cancel word),
#   trigger (psi|swap|avail|manual), psi_full_avg10, swap_pct, forced,
#   harness, freed_bytes_est
# There is no oom_seen kind: a kernel or oomd kill the runner recorded is an
# ended_seen row with reason "oom_kill".
# A row without a field simply does not count towards that line; nothing is
# guessed. A row older than --days is ignored.
#
# Exit status: 0 on a report, 2 on bad usage or an unreadable ledger.

set -u -o pipefail

LEDGER=""
DOCTOR=""
DAYS=7

die() { printf 'report: %s\n' "$*" >&2; exit 2; }

while [ $# -gt 0 ]; do
  case "$1" in
    --ledger) LEDGER="${2:-}"; shift ;;
    --doctor) DOCTOR="${2:-}"; shift ;;
    --days) DAYS="${2:-}"; shift ;;
    -h | --help) sed -n '2,/^set -u/p' "$0" | sed 's/^# \{0,1\}//' | sed '$d'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
  shift
done

command -v jq >/dev/null 2>&1 || die "jq is required"
[ -n "$LEDGER" ] || die "--ledger PATH is required"
[ -r "$LEDGER" ] || die "cannot read $LEDGER"
case "$DAYS" in '' | *[!0-9]*) die "--days must be a number" ;; esac

dir="$(dirname -- "$LEDGER")"
base="$(basename -- "$LEDGER")"
rotated=()
for f in "$dir"/ledger.*.jsonl; do
  [ -e "$f" ] && [ "$f" != "$dir/$base" ] && rotated+=("$f")
done

now="$(date +%s)"
since=$((now - DAYS * 86400))

# every readable row, malformed lines skipped (a torn last line must not kill the report)
rows() {
  if [ "${#rotated[@]}" -gt 0 ]; then
    cat "${rotated[@]}" "$LEDGER"
  else
    cat "$LEDGER"
  fi | jq -cR --argjson since "$since" '
      fromjson? | select(type == "object")
      | . + { _kind: (.kind // .ev // .type // "unknown"),
              _at: (.at // .at_unix // .ts // 0),
              _term: (.term // .id // "") }
      | select(._at >= $since)' 2>/dev/null
}

R="$(rows)"

printf 'Pause to free memory: last %s days (ledger %s)\n\n' "$DAYS" "$LEDGER"

if [ -z "$R" ]; then
  echo "No ledger rows in the window. Nothing was paused, planned or recorded."
else
  echo "Rows by kind"
  printf '%s\n' "$R" | jq -rs 'group_by(._kind) | map({k: .[0]._kind, n: length}) | sort_by(-.n)[] | "  \(.k): \(.n)"'

  echo
  echo "Policy pauses (kind=pause, by=policy) by trigger"
  printf '%s\n' "$R" | jq -rs '[.[] | select(._kind == "pause" and .by == "policy")] | group_by(.trigger // "unknown") | map({k: (.[0].trigger // "unknown"), n: length})[] | "  \(.k): \(.n)"'
  echo
  echo "Manual pauses (kind=pause, by not policy), counted apart"
  printf '%s\n' "$R" | jq -rs '[.[] | select(._kind == "pause" and .by != "policy")] | length | "  manual: \(.)"'

  echo
  echo "Forced stops (a pause that needed the control-group kill)"
  printf '%s\n' "$R" | jq -rs '
    [.[] | select(._kind == "pause")] as $p
    | ($p | length) as $n | ([$p[] | select(.forced == true)] | length) as $f
    | "  \($f) of \($n)" + (if $n > 0 then " (\(($f * 100 / $n) | floor)%)" + (if ($f * 100 / $n) > 25 then "   ALERT: above 25%" else "" end) else "" end)'

  echo
  echo "Would have paused (dry_run), by harness"
  printf '%s\n' "$R" | jq -rs '[.[] | select(._kind == "would_pause")] | group_by(.harness // "unknown") | map({k: (.[0].harness // "unknown"), n: length})[] | "  \(.k): \(.n)"'

  echo
  echo "Declined or cancelled (the closed word in why), by reason"
  printf '%s\n' "$R" | jq -rs '[.[] | select(.why != null and .why != "")] | group_by(.why) | map({k: .[0].why, n: length}) | sort_by(-.n)[] | "  \(.k): \(.n)"'

  echo
  echo "Pause -> resume (seconds, per terminal, first resume after each pause)"
  printf '%s\n' "$R" | jq -rs '
    sort_by(._at) as $r
    | [ $r | group_by(._term)[] | . as $g
        | [ $g[] | select(._kind == "pause" or ._kind == "resume") ] as $e
        | reduce $e[] as $x ({open: null, out: []};
            if $x._kind == "pause" then .open = $x._at
            elif $x._kind == "resume" and .open != null then .out += [($x._at - .open)] | .open = null
            else . end) | .out[] ] as $d
    | if ($d | length) == 0 then "  none resumed in the window"
      else "  n=\($d | length)  min=\($d | min)  median=\($d | sort | .[(length / 2 | floor)])  max=\($d | max)" end'

  echo
  echo "Flap: the same terminal paused twice within 24 h"
  printf '%s\n' "$R" | jq -rs '
    [ .[] | select(._kind == "pause" and ._term != "") ] | sort_by(._at) | group_by(._term)
    | map(select(length > 1) | [range(1; length) as $i | select(.[$i]._at - .[$i - 1]._at < 86400)] | length)
    | add // 0 | "  \(.) repeat pause(s)"'

  echo
  echo "Misses: the out-of-memory killer ended a terminal (ended_seen, reason oom_kill)"
  printf '%s\n' "$R" | jq -rs '[.[] | select(._kind == "ended_seen" and .reason == "oom_kill")] | length | "  \(.) terminal(s)  (each is a candidate for tuning the preset earlier if eligible sessions existed; on a host with OOMPolicy=continue an oomd kill may read reason signal instead, see docs/terminal-pause.md)"'

  echo
  echo "Pressure at the moment of each pause (psi_full_avg10, when recorded)"
  printf '%s\n' "$R" | jq -rs '[.[] | select(._kind == "pause" and .psi_full_avg10 != null) | .psi_full_avg10] as $v
    | if ($v | length) == 0 then "  not recorded" else "  n=\($v | length)  min=\($v | min)  max=\($v | max)" end'

  echo
  echo "Freed (estimated, bytes, sum over policy and manual pauses)"
  printf '%s\n' "$R" | jq -rs '[.[] | select(._kind == "pause" and .freed_bytes_est != null) | .freed_bytes_est] | add // 0 | "  \(.) bytes (~\((. / 1073741824 * 10 | floor) / 10) GiB)"'
fi

if [ -n "$DOCTOR" ]; then
  echo
  echo "kb-term doctor (memory, cgroup, exit-record rows)"
  if [ "$DOCTOR" = "-" ]; then src="$(cat)"; else src="$(cat -- "$DOCTOR" 2>/dev/null)" || die "cannot read $DOCTOR"; fi
  printf '%s\n' "$src" | jq -r '
      [.. | objects | select((.id? // "") | tostring | test("memory_psi|holder_cgroup|exit_records|oomd_prekill"; "i"))]
      | if length == 0 then "  no memory/exit-record rows in this doctor output (an older kb-term?)"
        else .[] | "  \(.id): \(.status // "") \(.detail // "")" end' 2>/dev/null \
    || echo "  doctor output was not JSON"
fi

echo
echo "How to read this: false positives (a would_pause on a session that was working) should be zero."
echo "Brake, forced-stop rate above 25%, and any oom_kill ended_seen row while eligible sessions existed are the three alerts (docs/terminal-pause.md)."
