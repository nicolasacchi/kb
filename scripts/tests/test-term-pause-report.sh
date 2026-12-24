#!/usr/bin/env bash
# test-term-pause-report.sh - smoke test for scripts/term-pause-report.sh (BPH-S4).
# Builds a ledger shaped from the real kb-term-pauses kinds and fields
# (pause_planned, pause, would_pause, pause_cancelled, resume, ended_seen) and
# checks the report reads them: policy vs manual, trigger, why, oom_kill.
set -eu -o pipefail

here="$(cd "$(dirname -- "$0")" && pwd)"
report="$here/../term-pause-report.sh"
command -v jq >/dev/null 2>&1 || { echo "SKIP: jq missing"; exit 0; }

tmp="$(mktemp -d "${TMPDIR:-/tmp}/pause-report-test.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
now="$(date +%s)"
row() { printf '%s\n' "$1" | jq -c --argjson now "$now" '. + {at: ($now - .age)} | del(.age)'; }

{
  row '{"seq":1,"age":600,"kind":"pause_planned","term":"aaaa1111","by":"policy","trigger":"psi","psi_full_avg10":31.5,"harness":"claude"}'
  row '{"seq":2,"age":590,"kind":"pause","term":"aaaa1111","by":"policy","reason":"paused_memory","trigger":"psi","psi_full_avg10":31.5,"swap_pct":40,"harness":"claude","freed_bytes_est":1073741824,"forced":false}'
  row '{"seq":3,"age":300,"kind":"pause","term":"bbbb2222","by":"operator","reason":"paused_manual","trigger":"manual","harness":"omp","freed_bytes_est":1073741824,"forced":true}'
  row '{"seq":4,"age":280,"kind":"would_pause","term":"cccc3333","by":"policy","trigger":"swap","swap_pct":72,"harness":"omp"}'
  row '{"seq":5,"age":270,"kind":"pause_cancelled","term":"dddd4444","by":"policy","why":"subagents_running"}'
  row '{"seq":6,"age":100,"kind":"resume","term":"aaaa1111"}'
  row '{"seq":7,"age":50,"kind":"ended_seen","term":"eeee5555","reason":"oom_kill"}'
  printf 'not json\n'
} >"$tmp/ledger.jsonl"

out="$("$report" --ledger "$tmp/ledger.jsonl" --days 1)"
fail=0
need() { printf '%s\n' "$out" | grep -Eq -- "$1" || { echo "FAIL: missing /$1/"; fail=1; }; }
need 'pause: 2'
need 'ended_seen: 1'
need '^  psi: 1'
need 'manual: 1'
need 'subagents_running: 1'
need '^  1 of 2 \(50%\)   ALERT'
need 'Misses.*oom_kill'
need '^  1 terminal\(s\)'
need 'n=1  min=490  median=490  max=490'
need 'not recorded|n=1  min=31.5'
if printf '%s\n' "$out" | grep -q oom_seen; then echo "FAIL: oom_seen is not a ledger kind"; fail=1; fi

doc='{"checks":[{"id":"memory_psi","status":"ok","detail":"x"},{"id":"exit_records","status":"ok","detail":"y"},{"id":"tmux","status":"ok"}]}'
dout="$(printf '%s' "$doc" | "$report" --ledger "$tmp/ledger.jsonl" --doctor -)"
printf '%s\n' "$dout" | grep -q 'memory_psi: ok' || { echo "FAIL: doctor memory_psi row"; fail=1; }
printf '%s\n' "$dout" | grep -q 'tmux' && { echo "FAIL: doctor row tmux should be filtered"; fail=1; }

[ "$fail" -eq 0 ] && echo "PASS: term-pause-report smoke" || { printf '%s\n' "$out"; exit 1; }
