#!/usr/bin/env bash
# test-capture-claude-segments.sh - CAPSEG: a long Claude Code transcript is
# captured as an ORDERED CHAIN of ordinary sessions (kb-capture.sh sourcing
# kb-capture-claude-seg.sh), through the REAL `kb` binary (segment-plan --harness
# claude + sessions capture + drop-part), under the one per-transcript lock.
#
#   g1  below the threshold: the unchanged single capture (one call, no planner)
#   g2  segmented golden: part 1 bare id, part k `<id>-pNN`, chain == source bytes
#   g3  growth: closed parts cost ZERO capture calls, only the tail is re-landed
#   g4  migration: an existing whole capture converts without duplicating a turn;
#       an interrupted conversion leaves a consistent chain and resumes
#   g5  kill switch + planner unavailable: CAPFIX behaviour (single path / refused)
#   g6  over the cap: segmented into parts that each fit (the cap is not raised)
#   g8  growth interrupted after a new cut: a stale old tail is never next to the new one
#   g9  nothing landed yet but parts remain: handed over (timeout), never a bare error
#   g10 workflow agents count in the last part only, also after growth
#   g11 lost checkpoint and table: parts that still fit are kept, other cuts replace
#       the old parts without a turn ever being there twice, and none is left behind
#   g12 a rewind behind a closed part, interrupted: no turn twice, the parts before stay
#   g13 parallel tool calls: cut into parts, not refused over the cap
#   g14 a transcript rewritten to one part: the old parts go, also with the table
#       lost; they stay when the whole is refused; no time to drop is a timeout
#   g7  content-free: a sentinel in the transcript never reaches a marker, beat or stderr
#
# Synthetic transcripts only (fixtures/claude-chain-tool.py). Needs the REAL `kb`.
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-capture-claude-segments.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
TOOL="$SCRIPT_DIR/fixtures/claude-chain-tool.py"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-claude-seg-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }
check() { # <desc> <expected> <got>
  if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want '$2', got '$3')"; fi
}

REAL_PATH="$PATH"
[ -n "${KB_BIN_DIR:-}" ] && REAL_PATH="$KB_BIN_DIR:$PATH"
REAL_KB="$(PATH="$REAL_PATH" command -v kb || true)"
if [ -z "$REAL_KB" ] || ! command -v jq >/dev/null 2>&1 || ! command -v python3 >/dev/null 2>&1; then
  echo "not ok  - needs the real kb, jq and python3"
  exit 1
fi

SENTINEL="SENTINEL-DO-NOT-LEAK-7f3a"
SID="claude-seg-sess"

# One isolated rig: the real hook files beside a recording fake kb-beat.sh and a
# kb shim that logs every call and then runs the REAL kb.
setup_rig() {
  rig="$TMPROOT/$1"
  mkdir -p "$rig/hooks" "$rig/bin" "$rig/sessions"
  cp "$HOOKS_DIR/kb-capture.sh" "$HOOKS_DIR/kb-capture-claude-seg.sh" "$HOOKS_DIR/kb-hook-lib.sh" "$rig/hooks/"
  cat >"$rig/hooks/kb-beat.sh" <<'BEAT'
#!/usr/bin/env bash
{ printf '%s ' "$*"; cat; printf '\n'; } >>"$MOCK_BEAT_LOG"
BEAT
  cat >"$rig/bin/kb" <<KB
#!/usr/bin/env bash
echo "\$*" >>"\$MOCK_KB_LOG"
if [ "\${1:-}" = sessions ] && [ "\${2:-}" = segment-plan ] && [ -n "\${MOCK_NO_PLANNER:-}" ]; then
  echo "error: unexpected argument '--harness' found" >&2
  exit 2
fi
if [ "\${1:-}" = sessions ] && [ "\${2:-}" = capture ] && [ -n "\${MOCK_FAIL_CAPTURE_FROM:-}" ]; then
  n="\$(grep -c 'sessions capture' "\$MOCK_KB_LOG")"
  [ "\$n" -ge "\$MOCK_FAIL_CAPTURE_FROM" ] && exit 1
fi
[ "\${1:-} \${2:-}" = "sessions drop-part" ] && [ -n "\${MOCK_DROP_TIMEOUT:-}" ] && exit 124
exec "$REAL_KB" "\$@"
KB
  chmod +x "$rig/bin/kb" "$rig/hooks/kb-beat.sh"
  export MOCK_BEAT_LOG="$rig/beats.log" MOCK_KB_LOG="$rig/kb.log"
  : >"$MOCK_BEAT_LOG"
  : >"$MOCK_KB_LOG"
  export KB_SESSIONS_DIR="$rig/sessions" KB_CAPTURE_SPOOL="$rig/spool" KB_CAPTURE_LOCKS="$rig/locks"
  export KB_CAPTURE_SYNC=1 KB_CAPTURE_BUDGET_SECS=60
  unset MOCK_NO_PLANNER MOCK_DROP_TIMEOUT MOCK_FAIL_CAPTURE_FROM KB_CAPTURE_CLAUDE_SEGMENTS KB_CAPTURE_SEGMENT_BYTES \
    KB_CAPTURE_SEG_FREEZE_PER_PASS KB_CAPTURE_DETACHED_BUDGET_SECS
  marker="$XDG_CACHE_HOME/kb/capture-state-$SID"
  rm -f "$marker"
  tr="$rig/t.jsonl"
  payload="{\"session_id\":\"$SID\",\"transcript_path\":\"$tr\",\"cwd\":\"$rig\"}"
  errlog="$rig/hook.err"
  : >"$errlog"
}
stop() { printf '%s' "$payload" | PATH="$rig/bin:$PATH" bash "$rig/hooks/kb-capture.sh" >/dev/null 2>>"$errlog"; }
mval() { sed -n "s/^$1=//p" "$marker" 2>/dev/null | head -1; }
gen() { python3 -I "$TOOL" gen "$tr" "$1" "$2" "${3:-}"; }
calls() { grep -c "$1" "$MOCK_KB_LOG" 2>/dev/null || true; }
nparts() { python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID" | grep -c . || true; }
# Rebuild the chained transcript and compare it with the source bytes.
chain_equals_source() {
  python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/chain.jsonl" 2>"$rig/chain.err" || return 1
  cmp -s "$rig/chain.jsonl" "$tr"
}
mtimes() { for f in $(python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID"); do printf '%s %s\n' "$f" "$(stat -c %y "$KB_SESSIONS_DIR/$f")"; done; }

echo "== g1: below the threshold nothing changes: one capture call, no planner =="
setup_rig g1
gen 6 700
export KB_CAPTURE_SEGMENT_BYTES=10000000
stop
check "one capture call" "1" "$(calls 'sessions capture')"
check "no planner call" "0" "$(calls 'segment-plan')"
check "one capture file" "1" "$(nparts)"
check "marker ok" "ok" "$(mval state)"
chain_equals_source && ok "the single capture is the source bytes" || bad "single capture differs from the source"

echo "== g2: a long transcript lands as a chain: bare id + <id>-pNN, byte-identical =="
setup_rig g2
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
stop
n="$(nparts)"
[ "$n" -ge 3 ] && ok "segmented into $n parts" || bad "expected >= 3 parts, got $n"
check "marker ok" "ok" "$(mval state)"
python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID" | sed -n 1p | grep -q "^session-.*-$SID.html$" \
  && ok "part 1 keeps the bare session id" || bad "part 1 is not the bare id"
python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID" | sed -n 2p | grep -q -- "-$SID-p02.html$" \
  && ok "part 2 is <id>-p02" || bad "part 2 is not <id>-p02"
chain_equals_source && ok "the chain reproduces the source bytes (what claude -r reads)" \
  || bad "chain differs from the source: $(head -c 200 "$rig/chain.err")"
python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/chain2.jsonl"
check "no turn appears twice in the chain" "0" "$(python3 -I "$TOOL" dups "$rig/chain2.jsonl")"
first_pre="$(python3 - "$KB_SESSIONS_DIR" "$SID" <<'PY'
import glob, re, sys
d, sid = sys.argv[1:3]
p = sorted(glob.glob("%s/session-*-%s.html" % (d, sid)))[-1]
s = open(p, encoding="utf-8").read()
print(re.search(r"<pre>(.*?)</pre>", s, re.S).group(1).split("\n", 1)[0][:20])
PY
)"
case "$first_pre" in '{"type": "file-histo'*) ok "part 1 starts with the transcript's own first record (no header)" ;; *) bad "part 1 first line: $first_pre" ;; esac

echo "== g3: growth - closed parts cost zero capture calls; only the tail is re-landed =="
before="$(mtimes)"
: >"$MOCK_KB_LOG"
stop
check "an unchanged transcript lands nothing" "0" "$(calls 'sessions capture')"
gen 61 1000
: >"$MOCK_KB_LOG"
stop
caps1="$(calls 'sessions capture')"
{ [ "$caps1" -ge 1 ] && [ "$caps1" -le 2 ]; } && ok "one more turn lands the tail only ($caps1 capture call(s))" \
  || bad "one more turn: $caps1 capture calls"
after="$(mtimes)"
keep=$((n - 2))
check "every closed part is untouched" "$(printf '%s\n' "$before" | head -n "$keep")" \
  "$(printf '%s\n' "$after" | head -n "$keep")"
chain_equals_source && ok "the chain still equals the source" || bad "chain differs after growth"
gen 120 1000
: >"$MOCK_KB_LOG"
stop
n2="$(nparts)"
[ "$n2" -gt "$n" ] && ok "a longer transcript grows the chain ($n -> $n2)" || bad "chain did not grow ($n -> $n2)"
chain_equals_source && ok "the grown chain equals the source" || bad "grown chain differs"
python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/chain3.jsonl"
check "still no duplicated turn" "0" "$(python3 -I "$TOOL" dups "$rig/chain3.jsonl")"
caps="$(calls 'sessions capture')"
[ "$caps" -le $((n2 - n + 2)) ] && ok "the second pass landed only the new parts ($caps captures)" || bad "too many captures: $caps"

echo "== g4: a session captured whole converts without duplicating a turn =="
setup_rig g4
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=100000000
stop
check "captured whole first" "1" "$(nparts)"
export KB_CAPTURE_SEGMENT_BYTES=60000
: >"$MOCK_KB_LOG"
MOCK_FAIL_CAPTURE_FROM=2 stop
python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/mid.jsonl" 2>/dev/null
check "interrupted conversion: no duplicated turn" "0" "$(python3 -I "$TOOL" dups "$rig/mid.jsonl")"
mid_n="$(nparts)"
check "interrupted conversion: only part 1 (the slice) is in" "1" "$mid_n"
[ "$(stat -c %s "$rig/mid.jsonl")" -lt "$(stat -c %s "$tr")" ] \
  && ok "part 1 was re-landed as the first slice, not the whole file" || bad "part 1 is still the whole transcript"
cmp -s <(head -c "$(stat -c %s "$rig/mid.jsonl")" "$tr") "$rig/mid.jsonl" \
  && ok "the landed slice is a byte prefix of the source" || bad "landed slice is not a prefix"
check "the failure is recorded, not hidden" "failed" "$(mval state)"
: >"$MOCK_KB_LOG"
stop
chain_equals_source && ok "the next pass resumes and completes the chain" || bad "chain incomplete after resume"
python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/done.jsonl"
check "converted: no duplicated turn" "0" "$(python3 -I "$TOOL" dups "$rig/done.jsonl")"
check "part 1 was not re-landed on the resume" "0" "$(grep -c -- '--emit 1 ' "$MOCK_KB_LOG" || true)"

echo "== g5: kill switch and an unavailable planner behave exactly as CAPFIX =="
setup_rig g5a
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000 KB_CAPTURE_CLAUDE_SEGMENTS=0
stop
check "kill switch: one single capture" "1" "$(nparts)"
check "kill switch: no planner call" "0" "$(calls 'segment-plan')"
setup_rig g5b
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
MOCK_NO_PLANNER=1 stop
check "old kb without --harness: below the cap the whole transcript still lands" "1" "$(nparts)"
check "and the marker is ok" "ok" "$(mval state)"
setup_rig g5c
truncate -s 50331649 "$tr"
MOCK_NO_PLANNER=1 stop
check "over the cap and no planner: refused" "refused" "$(mval state)"
check "reason over_cap" "over_cap" "$(mval reason)"
check "no capture call" "0" "$(calls 'sessions capture')"
[ -z "$(ls "$KB_CAPTURE_SPOOL" 2>/dev/null)" ] && ok "nothing spooled" || bad "something was spooled"
setup_rig g5d
truncate -s 50331649 "$tr"
KB_CAPTURE_CLAUDE_SEGMENTS=0 stop
check "kill switch over the cap: refused without any kb call" "0" "$(wc -l <"$MOCK_KB_LOG" | tr -d ' ')"
check "kill switch over the cap: refused" "refused" "$(mval state)"

echo "== g6: over the 48 MiB cap it is segmented into parts that each fit =="
setup_rig g6
gen 2700 5000
size="$(stat -c %s "$tr")"
[ "$size" -gt 50331648 ] && ok "fixture is over the cap ($size bytes)" || bad "fixture is not over the cap ($size)"
unset KB_CAPTURE_SEGMENT_BYTES
export KB_CAPTURE_SEG_FREEZE_PER_PASS=1
stop
check "marker is ok, not refused" "ok" "$(mval state)"
[ "$(nparts)" -ge 3 ] && ok "$(nparts) parts landed" || bad "too few parts: $(nparts)"
chain_equals_source && ok "the chain equals the 48 MiB+ source" || bad "over-cap chain differs"
for f in $(python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID"); do
  [ "$(stat -c %s "$KB_SESSIONS_DIR/$f")" -le 60000000 ] || bad "part $f is huge"
done
check "--allow-oversized is never passed" "0" "$(calls 'allow-oversized')"

echo "== g8: growth that makes a new cut, interrupted: the chain never repeats a turn =="
setup_rig g8
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
stop
g8_n="$(nparts)"
gen 120 1000
: >"$MOCK_KB_LOG"
MOCK_FAIL_CAPTURE_FROM=2 stop
python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/g8mid.jsonl" 2>/dev/null
check "interrupted after the old tail was frozen: no duplicated turn" "0" "$(python3 -I "$TOOL" dups "$rig/g8mid.jsonl")"
cmp -s <(head -c "$(stat -c %s "$rig/g8mid.jsonl")" "$tr") "$rig/g8mid.jsonl" \
  && ok "the interim chain is a byte prefix of the source (a shorter conversation, never a repeat)" \
  || bad "interim chain is not a prefix of the source"
stop
chain_equals_source && ok "the next pass completes the grown chain" || bad "grown chain incomplete"
[ "$(nparts)" -gt "$g8_n" ] && ok "and it has more parts than before" || bad "no new part"

echo "== g9: needed parts but no budget to land any: handed over as a timeout, not an error =="
setup_rig g9
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000 KB_CAPTURE_SEG_FREEZE_PER_PASS=0
stop
check "nothing landed" "0" "$(calls 'sessions capture')"
check "recorded as failed" "failed" "$(mval state)"
check "reason is timeout (the Stop handed over), not error" "timeout" "$(mval reason)"

echo "== g10: the agents of a workflow count in the last part of the chain only =="
setup_rig g10
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
wf="$rig/$SID/subagents/workflows/wf_1"
mkdir -p "$wf"
wf_agent() { # <id>
  printf '{"sessionId":"%s","agentId":"%s","type":"assistant","timestamp":"2026-01-01T00:00:00Z","message":{"id":"%s","role":"assistant","model":"m","content":[],"usage":{"input_tokens":7,"output_tokens":0}}}\n' \
    "$SID" "$1" "$1" >"$wf/agent-$1.jsonl"
}
# The parts that hold the block, one per line.
wf_parts() {
  local f
  for f in $(python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID"); do
    grep -q 'id="kb-session-workflow-agents"' "$KB_SESSIONS_DIR/$f" && printf '%s\n' "$f"
  done
}
last_part() { python3 -I "$TOOL" parts "$KB_SESSIONS_DIR" "$SID" | tail -n 1; }
wf_agent a1
stop
g10_n="$(nparts)"
[ "$g10_n" -ge 3 ] && ok "segmented into $g10_n parts" || bad "expected >= 3 parts, got $g10_n"
check "the last part has them, and no other" "$(last_part)" "$(wf_parts)"
gen 120 1000
wf_agent a2
stop
[ "$(nparts)" -gt "$g10_n" ] && ok "the chain grew" || bad "no new part"
check "after growth it is the new last part, and no other" "$(last_part)" "$(wf_parts)"
grep -q '"totals":{"agents":2,"tokens":14,' "$KB_SESSIONS_DIR/$(last_part)" \
  && ok "it counts both agents once" || bad "the last part does not count both agents once"
chain_equals_source && ok "the chain is still the source bytes" || bad "chain differs from the source"

echo "== g11: checkpoint and table lost, then planned again =="
setup_rig g11
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
stop
g11_n="$(nparts)"
[ "$g11_n" -ge 4 ] && ok "segmented into $g11_n parts" || bad "expected >= 4 parts, got $g11_n"
rm -rf "$KB_CAPTURE_LOCKS"
: >"$MOCK_KB_LOG"
stop
check "the same cuts: no part is dropped" "0" "$(calls 'drop-part')"
chain_equals_source && ok "and the chain equals the source" || bad "chain differs after a lost checkpoint"
# Other cuts: every size in turn, smaller parts and larger ones, each interrupted
# after its first landing.
for seg in 45000 100000; do
  rm -rf "$KB_CAPTURE_LOCKS"
  export KB_CAPTURE_SEGMENT_BYTES="$seg"
  : >"$MOCK_KB_LOG"
  MOCK_FAIL_CAPTURE_FROM=2 stop
  [ "$(calls 'drop-part')" -ge 1 ] && ok "$seg: parts that start elsewhere are dropped" || bad "$seg: nothing dropped"
  python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/g11.jsonl"
  check "$seg: interrupted, no duplicated turn" "0" "$(python3 -I "$TOOL" dups "$rig/g11.jsonl")"
  stop
  chain_equals_source && ok "$seg: the next pass completes the chain, nothing left over" || bad "$seg: chain differs"
done
[ "$(nparts)" -lt "$g11_n" ] && ok "larger parts: fewer files ($(nparts))" || bad "old parts left behind: $(nparts)"

echo "== g12: a rewind behind a closed part, interrupted =="
setup_rig g12
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
stop
first="$(mtimes | head -n 1)"
# The conversation goes on from the answer of turn 20 (record 80): the prompts
# behind it leave the chain, so the parts cut at them are planned again.
python3 -I - "$tr" <<'PY'
import json, sys
p = sys.argv[1]
rows = [json.loads(l) for l in open(p)]
tail = [json.loads(json.dumps(r).replace("u-0", "v-0").replace("tool-", "again-")) for r in rows[100:200]]
tail[1]["parentUuid"] = "u-000080"
with open(p, "a") as f:
    for r in tail:
        f.write(json.dumps(r) + "\n")
PY
: >"$MOCK_KB_LOG"
MOCK_FAIL_CAPTURE_FROM=2 stop
[ "$(calls 'drop-part')" -ge 1 ] && ok "the parts the rewind moved are dropped first" || bad "nothing dropped"
python3 -I "$TOOL" chain "$KB_SESSIONS_DIR" "$SID" "$rig/g12.jsonl"
check "interrupted: no duplicated turn" "0" "$(python3 -I "$TOOL" dups "$rig/g12.jsonl")"
stop
chain_equals_source && ok "the next pass completes the chain" || bad "chain differs after a rewind"
check "the part before the rewind is untouched" "$first" "$(mtimes | head -n 1)"

echo "== g13: parallel tool calls: only one of three results is on the chain =="
setup_rig g13
python3 -I "$TOOL" gen-parallel "$tr" 1300 5000
size="$(stat -c %s "$tr")"
[ "$size" -gt 50331648 ] && ok "fixture is over the cap ($size bytes)" || bad "fixture is not over the cap ($size)"
stop
check "marker is ok, not refused" "ok" "$(mval state)"
[ "$(nparts)" -ge 3 ] && ok "$(nparts) parts landed" || bad "too few parts: $(nparts)"
chain_equals_source && ok "the chain equals the source" || bad "chain differs"

echo "== g14: rewritten to a transcript with no cut in it: one part =="
setup_rig g14
gen 60 1000
export KB_CAPTURE_SEGMENT_BYTES=60000
stop
g14_n="$(nparts)"
[ "$g14_n" -ge 3 ] && ok "segmented into $g14_n parts" || bad "expected >= 3 parts, got $g14_n"
gen 1 13000000
: >"$MOCK_KB_LOG"
stop
check "over the cap in one part: refused" "refused" "$(mval state)"
check "and the parts it had are kept" "$g14_n" "$(nparts)"
check "none was dropped" "0" "$(calls 'drop-part')"
gen 1 20000
MOCK_DROP_TIMEOUT=1 stop
check "no time to drop: a timeout, not an error" "timeout" "$(mval reason)"
check "and nothing was landed beside the old parts" "0" "$(calls 'sessions capture')"
rm -rf "$KB_CAPTURE_LOCKS"
stop
check "table lost: one capture, no old part beside it" "1" "$(nparts)"
chain_equals_source && ok "and it is the source" || bad "capture differs from the source"

echo "== g7: nothing of the transcript reaches a marker, a beat or stderr =="
setup_rig g7
gen 60 1000 "$SENTINEL"
export KB_CAPTURE_SEGMENT_BYTES=60000
stop
gen 61 1000 "$SENTINEL"
MOCK_FAIL_CAPTURE_FROM=1 stop
leaks="$(grep -lF "$SENTINEL" "$marker" "$MOCK_BEAT_LOG" "$errlog" 2>/dev/null | wc -l | tr -d ' ')"
check "sentinel absent from marker, beats and hook stderr" "0" "$leaks"
check "sentinel absent from the kb call log (argv)" "0" "$(grep -cF "$SENTINEL" "$MOCK_KB_LOG" || true)"
grep -rqF "$SENTINEL" "$KB_SESSIONS_DIR" && ok "the capture itself still carries it (the corpus is the record)" || bad "sentinel missing from the capture"

echo
echo "passed: $PASS  failed: $FAIL"
[ "$FAIL" -eq 0 ]
