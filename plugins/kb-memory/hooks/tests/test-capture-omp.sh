#!/usr/bin/env bash
# test-capture-omp.sh — self-contained test matrix for kb-capture-omp.sh:
# the Oh My Pi session JSONL → Claude-shaped session-capture adapter. Runs
# the REAL script in CLI (backfill) mode against checked-in synthesized
# fixtures (tests/fixtures/omp-session-*.jsonl) shaped like live omp v3
# session files, with a fake `kb` on PATH whose `sessions capture` FAILS —
# forcing the bash-fallback write path so the test is hermetic (same trick
# as the other capture adapter tests). A title-slot line is prepended at runtime (the
# fixed-width 256-byte first line omp writes) to prove it is dropped.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-capture-omp.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
CAPTURE="$HOOKS_DIR/kb-capture-omp.sh"
FIXTURE="$SCRIPT_DIR/fixtures/omp-session-commit.jsonl"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-capture-omp-test.XXXXXX")"
cleanup() { rm -rf "$TMPROOT"; }
trap cleanup EXIT
# AH1: sandbox HOME/XDG/KB_* before anything can reach a kb (see lib-sandbox.sh).
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

mkdir -p "$TMPROOT/bin"
cp "$SCRIPT_DIR/fixtures/fake-capture-kb.sh" "$TMPROOT/bin/kb"
chmod +x "$TMPROOT/bin/kb"
export HOOKS_DIR
# OK4 — saved before the fake-kb override below, so the subagent-sidecar
# block near the end can shell out to the REAL installed kb binary (the
# Rust sidecar digest walk is not exercised by the bash-fallback path the
# rest of this file deliberately forces).
REAL_PATH="$PATH"
export PATH="$TMPROOT/bin:$PATH"

export KB_SESSIONS_DIR="$TMPROOT/sessions"
mkdir -p "$KB_SESSIONS_DIR"

SID="fx01a034-0000-0000-0000-000000000001"
SAFE_SID="fx01a034-0000-0000-0000-000000000001"

# Real on-disk shape: fixed-width title slot first, then the fixture body.
SESSION="$TMPROOT/session.jsonl"
{
  title='{"type":"title","v":1,"title":"t"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$FIXTURE"
} >"$SESSION"

echo "== kb-capture-omp.sh test matrix =="
echo "tmp root: $TMPROOT"
echo

"$CAPTURE" "$SESSION" >/dev/null 2>&1

out="$(find "$KB_SESSIONS_DIR" -name "session-*-$SAFE_SID.html" | head -1)"
if [ -n "$out" ]; then
  ok "CLI mode wrote exactly the fallback HTML for the header session id"
else
  bad "CLI mode wrote no capture file"
  echo "passed=$PASS failed=$FAIL"; exit 1
fi


first="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$out")"
if printf '%s' "$first" | jq -e '.type == "adapter-meta" and .harness == "omp" and .adapter == "kb-capture-omp/1"' >/dev/null 2>&1; then
  ok "first translated line is the omp adapter-meta"
else
  bad "first line is not the omp adapter-meta: $first"
fi

if printf '%s' "$first" | jq -e '.session_file != "" and .cwd == "/tmp/kb-omp-fixture"' >/dev/null 2>&1; then
  ok "adapter-meta records source path and header cwd"
else
  bad "adapter-meta missing session_file/cwd"
fi

body="$(sed -n '/<pre>/,/<\/pre>/p' "$out" | sed '1d;$s|</pre>$||')"

# WAYS-LEFT: the branch that was left (b1) is kept in its place and marked with
# the row it parted from; no line of the live chain carries a mark.
left_line="$(printf '%s\n' "$body" | grep 'ABANDONED BRANCH LINE')"
if [ "$(printf '%s\n' "$body" | grep -c '"leftBehind":')" = 1 ] \
  && printf '%s' "$left_line" | jq -e '.type == "user" or .type == "assistant"' >/dev/null 2>&1 \
  && printf '%s' "$left_line" | jq -e --arg p "$(jq -r 'select(.type == "message") | select(tostring | contains("ABANDONED BRANCH LINE")) | .parentId' "$SESSION" 2>/dev/null)" \
    '.leftBehind.after | startswith($p)' >/dev/null 2>&1; then
  ok "the message of the left branch is kept and names the row where it parted"
else
  bad "left branch wrong: $left_line"
fi
if printf '%s\n' "$body" | grep -q '"type":"title"'; then
  bad "fixed-width title slot leaked into the capture"
else
  ok "title-slot line dropped"
fi

# Bash tool call canonicalization + command preserved for commit detection.
if printf '%s\n' "$body" | grep -q '"type":"tool_use","id":"fc_1","name":"Bash","input":{"command":"git add widget.py'; then
  ok "bash toolCall → tool_use name=Bash with command intact"
else
  bad "bash tool_use translation wrong"
fi

# Write/Edit path aliasing — the key parse_session_activity reads.
# (arguments keys keep their original order; only presence is asserted.)
if printf '%s\n' "$body" | grep -q '"name":"Edit"' && \
   printf '%s\n' "$body" | grep -q '"file_path":"/tmp/widget.py"'; then
  ok "edit arguments.path aliased as file_path"
else
  bad "file_path aliasing missing"
fi

# toolResult → user tool_result with is_error passthrough.
n_results="$(printf '%s\n' "$body" | grep -c '"type":"tool_result"' || true)"
if [ "$n_results" = "2" ]; then
  ok "both toolResults translated ($n_results)"
else
  bad "expected 2 tool_result lines, got $n_results"
fi

# Per-assistant usage lines (input+cacheRead+cacheWrite summed).
if printf '%s\n' "$body" | grep -q '"usage":{"input_tokens":1000,"output_tokens":20}'; then
  ok "assistant usage sums input+cacheRead+cacheWrite"
else
  bad "usage translation wrong"
fi

# Trailing edited-set snapshot from Write/Edit paths.
last="$(printf '%s\n' "$body" | tail -1)"
if printf '%s' "$last" | jq -e '.type == "file-history-snapshot" and .snapshot.trackedFileBackups["/tmp/widget.py"] == {}' >/dev/null 2>&1; then
  ok "trailing file-history-snapshot lists the edited file"
else
  bad "file-history-snapshot wrong: $last"
fi

# Re-capture overwrites in place — still exactly one file.
"$CAPTURE" "$SESSION" >/dev/null 2>&1
n="$(find "$KB_SESSIONS_DIR" -name "session-*-$SAFE_SID.html" | wc -l | tr -d ' ')"
if [ "$n" = "1" ]; then
  ok "re-capture overwrites the same per-session file"
else
  bad "re-capture created a duplicate ($n files)"
fi

# Hook mode: stdin {session_file, session_id, cwd}.
rm -f "$KB_SESSIONS_DIR"/session-*-$SAFE_SID.html
printf '{"session_file":"%s","session_id":"hooksid1","cwd":"/tmp/kb-omp-fixture"}\n' "$SESSION" \
  | "$CAPTURE" >/dev/null 2>&1
out2="$(find "$KB_SESSIONS_DIR" -name "session-*-hooksid1.html" | head -1)"
if [ -n "$out2" ] && grep -q '"sessionId":"hooksid1"' "$out2"; then
  ok "hook mode reads stdin payload and honors explicit session_id"
else
  bad "hook mode produced no capture for stdin payload"
fi

# Malformed tail line must not kill the capture (lenient pre-clean).
rm -f "$KB_SESSIONS_DIR"/session-*.html
cp "$FIXTURE" "$TMPROOT/torn.jsonl"
printf '{"type":"message","id":"torn","parentId":"a5","timestamp":"2026-08-24T10:0' >>"$TMPROOT/torn.jsonl"
"$CAPTURE" "$TMPROOT/torn.jsonl" >/dev/null 2>&1
n="$(find "$KB_SESSIONS_DIR" -name "session-*-$SAFE_SID.html" | wc -l | tr -d ' ')"
if [ "$n" = "1" ]; then
  ok "torn trailing line tolerated (lenient parse)"
else
  bad "torn trailing line killed the capture"
fi

echo
echo "== OK4: intent join / compaction / recall ledger / session-exit =="

OK4_FIXTURE="$SCRIPT_DIR/fixtures/omp-session-ok4.jsonl"
rm -f "$KB_SESSIONS_DIR"/session-*.html
OK4_SESSION="$TMPROOT/ok4.jsonl"
{
  title='{"type":"title","v":1,"title":"OK4 test title"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$OK4_FIXTURE"
} >"$OK4_SESSION"
"$CAPTURE" "$OK4_SESSION" >/dev/null 2>&1
ok4_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-ok4sess1.html' | head -1)"
ok4_body="$(sed -n '/<pre>/,/<\/pre>/p' "$ok4_out" 2>/dev/null | sed '1d;$s|</pre>$||')"

if [ -n "$ok4_out" ]; then
  ok "OK4 fixture captured"
else
  bad "OK4 fixture produced no capture file"
fi

ok4_first="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$ok4_out" 2>/dev/null)"
if printf '%s' "$ok4_first" | grep -q '"aiTitle":"OK4 test title"'; then
  ok "title-slot value threaded through as adapter-meta.aiTitle"
else
  bad "aiTitle not threaded from title-slot"
fi

if printf '%s\n' "$ok4_body" | grep -q '\[intent\] Investigating the flaky test\\n'; then
  ok "tool_execution_start intent joined onto the matching toolResult"
else
  bad "intent join missing or misplaced"
fi

# 2100 chars is under the 16384-char result cap: nothing is cut.
if printf '%s\n' "$ok4_body" | jq -e 'select(.type == "user") | .message.content[]? | objects | select(.type == "tool_result" and .tool_use_id == "fc_9") | .content[0].text == ("[intent] Investigating the flaky test\n" + ([range(0; 2100) | "x"] | join("")))' >/dev/null 2>&1; then
  ok "a 2100-char toolResult text is stored whole beneath the prepended intent"
else
  bad "toolResult text cut or changed beneath the intent prepend"
fi

if printf '%s\n' "$ok4_body" | grep -q '\[compaction\] flaky test + widget refactor'; then
  ok "compaction entry emitted as a synthetic assistant message"
else
  bad "compaction not translated"
fi
if printf '%s\n' "$ok4_body" | grep -q 'files read: /tmp/widget.py, /tmp/util.py' \
  && printf '%s\n' "$ok4_body" | grep -q 'files modified: /tmp/widget.py'; then
  ok "compaction message carries details.readFiles/modifiedFiles"
else
  bad "compaction file lists missing"
fi

if printf '%s\n' "$ok4_body" | grep -q '"type":"attachment"' \
  && printf '%s\n' "$ok4_body" | grep -q '"type":"hook_additional_context"' \
  && printf '%s\n' "$ok4_body" | grep -q '"hookEvent":"UserPromptSubmit"' \
  && printf '%s\n' "$ok4_body" | grep -q '&lt;!--kb-recall/1 kb=memory id=aaaaaaaaaaaa--&gt;'; then
  ok "kb.recall synthesized as a Claude-shaped hook_additional_context attachment"
else
  bad "recall-ledger attachment shape wrong"
fi

if printf '%s\n' "$ok4_body" | grep -q '\[session-exit\] kind=signal; pending tool calls: 1'; then
  ok "non-normal session_exit (with a pending call) emits a trailing synthetic message"
else
  bad "session_exit(signal) not emitted"
fi

# A clean/normal session_exit must emit nothing (no noise).
rm -f "$KB_SESSIONS_DIR"/session-*.html
NORMAL_FIXTURE="$SCRIPT_DIR/fixtures/omp-session-exit-normal.jsonl"
"$CAPTURE" "$NORMAL_FIXTURE" >/dev/null 2>&1
normal_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-ok4normal1.html' | head -1)"
if [ -n "$normal_out" ] && ! grep -q '\[session-exit\]' "$normal_out"; then
  ok "clean session_exit (kind=normal, nothing pending) emits no noise"
else
  bad "clean session_exit unexpectedly emitted a marker"
fi

echo
echo "== OK4: subagent sidecar staging (real kb sessions capture engine) =="
# AH1 drain path: a capture that lands here makes hook_adapter_land run
# `kb sessions capture --replay-spool` against the DEFAULT spool, landing (and
# deleting) every parked item into $REAL_KB_SESSIONS_DIR, which the EXIT trap
# then removes with TMPROOT. The kb_test_sandbox call near the top of this file
# is what keeps that default spool inside TMPROOT; it must stay above every
# real-kb line.
# The sidecar digest walk is Rust-only (sessions_capture.rs) — the bash
# fallback the rest of this file forces never sees it, by design (see the
# header comment) — so this block shells out to the REAL installed kb.
# `command -v kb` here would find the stand-in installed above, so look for the
# real one on the pre-override PATH or in KB_BIN_DIR (what CI sets).
if PATH="$REAL_PATH" command -v kb >/dev/null 2>&1 \
  || [ -n "${KB_BIN_DIR:-}" ] && [ -x "${KB_BIN_DIR:-}/kb" ]; then
  OK4_SUB_ROOT="$TMPROOT/subagents-e2e"
  mkdir -p "$OK4_SUB_ROOT/parent-session"
  cp "$SCRIPT_DIR/fixtures/omp-subagent.jsonl" \
    "$OK4_SUB_ROOT/parent-session/CliSurface.jsonl"
  cp "$SCRIPT_DIR/fixtures/omp-subagent.jsonl" \
    "$OK4_SUB_ROOT/parent-session/Web UI & Tests.jsonl"
  PARENT_SESSION="$OK4_SUB_ROOT/parent-session.jsonl"
  jq -nc '{type:"session",version:3,id:"parentsid1",timestamp:"2026-08-24T11:00:00.000Z",cwd:"/tmp/kb-omp-fixture"}' \
    >"$PARENT_SESSION"
  jq -nc '{type:"message",id:"p1",parentId:null,timestamp:"2026-08-24T11:00:01.000Z",message:{role:"user",content:[{type:"text",text:"delegate work"}]}}' \
    >>"$PARENT_SESSION"
  jq -nc '{type:"message",id:"p2",parentId:"p1",timestamp:"2026-08-24T11:00:02.000Z",message:{role:"assistant",model:"openrouter/stealth/ox-alpha",content:[{type:"text",text:"delegated"}]}}' \
    >>"$PARENT_SESSION"

  REAL_KB_SESSIONS_DIR="$TMPROOT/subagents-e2e-out"
  mkdir -p "$REAL_KB_SESSIONS_DIR"
  (
    PATH="$REAL_PATH"
    KB_SESSIONS_DIR="$REAL_KB_SESSIONS_DIR"
    export PATH KB_SESSIONS_DIR
    "$CAPTURE" "$PARENT_SESSION" >/dev/null 2>&1
  )
  sub_out="$(find "$REAL_KB_SESSIONS_DIR" -name 'session-*-parentsid1.html' | head -1)"

  if [ -n "$sub_out" ] && grep -q 'id="kb-session-subagents"' "$sub_out"; then
    ok "subagent sidecar dir staged + digested via the real kb sessions capture engine"
  else
    bad "subagent digest block missing from real-engine capture"
  fi
  if [ -n "$sub_out" ] && grep -q '"agent_id":"CliSurface"' "$sub_out" \
    && grep -q '"agent_id":"Web-UI---Tests"' "$sub_out"; then
    ok "both subagents captured; the space/ampersand name sanitized filesystem-safe"
  else
    bad "subagent name sanitization or multi-subagent count wrong"
  fi
else
  echo "skip - no real kb on PATH or in KB_BIN_DIR, cannot exercise the real capture engine" >&2
fi


echo
echo "== N10: sidecar agent names (collision-only disambiguator) + spooled sidecars =="
N10_ROOT="$TMPROOT/n10"
mkdir -p "$N10_ROOT/parent-session" "$N10_ROOT/bin" "$N10_ROOT/rec" "$N10_ROOT/spool"
cp "$SCRIPT_DIR/fixtures/omp-subagent.jsonl" "$N10_ROOT/parent-session/Web UI & Tests.jsonl"
cp "$SCRIPT_DIR/fixtures/omp-subagent.jsonl" "$N10_ROOT/parent-session/Web-UI---Tests.jsonl"
cp "$SCRIPT_DIR/fixtures/omp-subagent.jsonl" "$N10_ROOT/parent-session/Plain.jsonl"
N10_SESSION="$N10_ROOT/parent-session.jsonl"
jq -nc '{type:"session",version:3,id:"n10sid1",timestamp:"2026-08-24T11:00:00.000Z",cwd:"/tmp/kb-omp-fixture"}' >"$N10_SESSION"
jq -nc '{type:"message",id:"p1",parentId:null,timestamp:"2026-08-24T11:00:01.000Z",message:{role:"user",content:[{type:"text",text:"delegate"}]}}' >>"$N10_SESSION"
# A kb that records the staged scratch tree it was handed (or fails, per env).
cat >"$N10_ROOT/bin/kb" <<'KB'
#!/usr/bin/env bash
[ "${N10_KB_FAIL:-}" = 1 ] && exit 1
while [ $# -gt 0 ]; do
  [ "$1" = --transcript ] && { t="$2"; break; }
  shift
done
[ -n "${t:-}" ] && cp -R "$(dirname "$t")/." "$N10_REC/"
exit 0
KB
chmod +x "$N10_ROOT/bin/kb"
export N10_REC="$N10_ROOT/rec"
(
  export PATH="$N10_ROOT/bin:$PATH" KB_SESSIONS_DIR="$N10_ROOT/out" KB_CAPTURE_SPOOL="$N10_ROOT/spool"
  mkdir -p "$KB_SESSIONS_DIR"
  "$CAPTURE" "$N10_SESSION" >/dev/null 2>&1
)
agents="$(ls "$N10_ROOT/rec/n10sid1/subagents" 2>/dev/null | grep '^agent-.*\.jsonl$' | sort)"
[ "$(printf '%s\n' "$agents" | wc -l | tr -d ' ')" = 3 ] \
  && ok "three agents with colliding safe names stay three distinct files" \
  || bad "agent files collided or went missing: $agents"
printf '%s\n' "$agents" | grep -qx 'agent-Plain.jsonl' \
  && ok "a non-colliding agent keeps its readable name" || bad "readable name changed: $agents"
printf '%s\n' "$agents" | grep -qx 'agent-Web-UI---Tests.jsonl' \
  && ok "the first of two colliding ids keeps the readable name" || bad "first colliding id lost its readable name: $agents"
printf '%s\n' "$agents" | grep -qE '^agent-Web-UI---Tests-[0-9a-f]{8}\.jsonl$' \
  && ok "the second colliding id gets a short-hash disambiguator" || bad "second colliding id not disambiguated: $agents"

# Failed capture: the translated sidecars ride into the spool next to the main item.
(
  export PATH="$N10_ROOT/bin:$PATH" KB_SESSIONS_DIR="$N10_ROOT/out2" KB_CAPTURE_SPOOL="$N10_ROOT/spool" N10_KB_FAIL=1
  mkdir -p "$KB_SESSIONS_DIR"
  "$CAPTURE" "$N10_SESSION" >/dev/null 2>&1
)
if [ -s "$N10_ROOT/spool/n10sid1.jsonl" ] && ls "$N10_ROOT/spool/n10sid1/subagents"/agent-*.jsonl >/dev/null 2>&1; then
  ok "failed capture spools the main transcript AND its translated sidecars"
else
  bad "spool lacks main transcript or sidecars: $(find "$N10_ROOT/spool" | tr '\n' ' ')"
fi

echo
echo "== A1: adapter-meta job_ulid from KB_JOB_ULID =="
job1_out="$TMPROOT/sessions-job1"
job2_out="$TMPROOT/sessions-job2"
job3_out="$TMPROOT/sessions-job3"
mkdir -p "$job1_out" "$job2_out" "$job3_out"
KB_SESSIONS_DIR="$job1_out" KB_JOB_ULID=01FIXTUREJOBULID0000000A "$CAPTURE" "$SESSION" >/dev/null 2>&1
KB_SESSIONS_DIR="$job2_out" env -u KB_JOB_ULID "$CAPTURE" "$SESSION" >/dev/null 2>&1
KB_SESSIONS_DIR="$job3_out" KB_JOB_ULID='a b;rm' "$CAPTURE" "$SESSION" >/dev/null 2>&1
job1_first="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$job1_out" -name "session-*-$SAFE_SID.html" | head -1)" 2>/dev/null)"
job2_first="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$job2_out" -name "session-*-$SAFE_SID.html" | head -1)" 2>/dev/null)"
job3_first="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$job3_out" -name "session-*-$SAFE_SID.html" | head -1)" 2>/dev/null)"
if printf '%s' "$job1_first" | jq -e '.job_ulid == "01FIXTUREJOBULID0000000A"' >/dev/null 2>&1; then
  ok "valid KB_JOB_ULID stamps adapter-meta job_ulid"
else
  bad "valid KB_JOB_ULID did not stamp job_ulid: $job1_first"
fi
if printf '%s' "$job2_first" | jq -e 'has("job_ulid") == false' >/dev/null 2>&1; then
  ok "unset KB_JOB_ULID omits job_ulid"
else
  bad "unset KB_JOB_ULID still carries job_ulid: $job2_first"
fi
if printf '%s' "$job3_first" | jq -e 'has("job_ulid") == false' >/dev/null 2>&1; then
  ok "invalid KB_JOB_ULID omits job_ulid"
else
  bad "invalid KB_JOB_ULID still carries job_ulid: $job3_first"
fi
echo
echo "== A1b: adapter-meta one_shot from the session's kb.run entries =="
# marks of the runs in order, then what adapter-meta must say
for case in ":null" "true:true" "true true:true" "false:false" "true false:false"; do
  marks="${case%:*}"
  want="${case#*:}"
  n=$((${n:-0} + 1))
  out_dir="$TMPROOT/sessions-oneshot$n"
  marked="$TMPROOT/oneshot$n.jsonl"
  mkdir -p "$out_dir"
  cp "$SESSION" "$marked"
  for mark in $marks; do
    last="$(jq -rs '[.[] | select(.type != "title") | .id] | last' "$marked")"
    jq -cn --arg p "$last" --argjson m "$mark" --arg id "run$RANDOM" \
      '{type:"custom", customType:"kb.run", data:{v:1, oneShot:$m}, id:$id, parentId:$p}' >>"$marked"
  done
  KB_SESSIONS_DIR="$out_dir" "$CAPTURE" "$marked" >/dev/null 2>&1
  meta="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$out_dir" -name "session-*-$SAFE_SID.html" | head -1)" 2>/dev/null)"
  if printf '%s' "$meta" | jq -e ".one_shot == $want" >/dev/null 2>&1; then
    ok "runs marked '$marks' give one_shot=$want"
  else
    bad "runs marked '$marks' should give one_shot=$want: $meta"
  fi
done
echo
echo "== A2: session lineage from the shared fixture =="
# Generate a synthetic tree from session_lineage_cases.json; each file's
# header carries id/parentSession so cap_lineage folds the same (parent,
# root) the Rust fold_lineage expects.
LIN_FIXTURE="$HOOKS_DIR/../../../crates/kb-core/tests/fixtures/session_lineage_cases.json"
LIN_ROOT="$TMPROOT/lintree"
mkdir -p "$LIN_ROOT"
LIN_CASES_FILE="$TMPROOT/lin-cases.txt"
# Each case gets its OWN tree (case-<i>/bucket/<rel>) so the sibling of one
# nested case can never satisfy the no-sibling case in the same dir.
if [ -f "$LIN_FIXTURE" ]; then
  python3 -I - "$LIN_FIXTURE" "$LIN_ROOT" >"$LIN_CASES_FILE" <<'PYEOF'
import json, sys, os
cases = json.load(open(sys.argv[1]))
root = sys.argv[2]
msg = {"type": "message", "id": "m1", "parentId": None, "timestamp": "2026-09-01T10:00:01.000Z", "message": {"role": "user", "content": [{"type": "text", "text": "hi"}]}}
for i, c in enumerate(cases):
    base = os.path.join(root, "case-%d" % i, "bucket")
    sf = c["session_file"]
    rel = sf.split("/bucket/")[-1] if "/bucket/" in sf else sf
    target = os.path.join(base, rel)
    os.makedirs(os.path.dirname(target), exist_ok=True)
    hdr = {"type": "session", "id": c["header_id"], "timestamp": "2026-09-01T10:00:00.000Z", "cwd": "/tmp/kb-omp-fixture"}
    ps = c.get("parent_session_file")
    if ps:
        # point the header parentSession at the mapped parent path
        prel = ps.split("/bucket/")[-1] if "/bucket/" in ps else ps
        hdr["parentSession"] = os.path.join(base, prel)
    with open(target, "w") as f:
        f.write(json.dumps(hdr) + "\n")
        f.write(json.dumps(msg) + "\n")
    # materialize the referenced parent file in this tree so the Oct
    # parent-header resolution path is exercised (skip when the case
    # expects an unreadable parent or is its own parent).
    if ps and c.get("parent_header_id") and ps.split("/")[-1] != rel:
        ppath = os.path.join(base, prel)
        if not os.path.exists(ppath):
            phdr = {"type": "session", "id": c["parent_header_id"], "timestamp": "2026-09-01T10:00:00.000Z", "cwd": "/tmp/kb-omp-fixture"}
            os.makedirs(os.path.dirname(ppath), exist_ok=True)
            with open(ppath, "w") as f:
                f.write(json.dumps(phdr) + "\n")
                f.write(json.dumps(msg) + "\n")
    with open(target, "w") as f:
        f.write(json.dumps(hdr) + "\n")
        f.write(json.dumps(msg) + "\n")
    # sibling <dir>/<Name>.jsonl for nested cases with a sibling header:
    # the parent session file lives around the <Name> dir (brief step 4).
    if c.get("parent_header_id") and not c.get("parent_session_file"):
        parts = rel.split("/")
        if len(parts) >= 3:
            name = parts[-2]
            sib = os.path.join(base, parts[0], name + ".jsonl")
            if not os.path.exists(sib):
                shdr = {"type": "session", "id": c["parent_header_id"], "timestamp": "2026-09-01T10:00:00.000Z", "cwd": "/tmp/kb-omp-fixture"}
                with open(sib, "w") as f:
                    f.write(json.dumps(shdr) + "\n")
                    f.write(json.dumps(msg) + "\n")
    # one 4-line record per case: path, header id, expect parent, expect root
    print(target)
    print(c["header_id"])
    print(c["expect"]["parent"] or "")
    print(c["expect"]["root"] or "")
PYEOF
fi
# Extract cap_is_plain_token + cap_lineage WITHOUT running the script's
# main block: kb-capture-omp.sh has no source guard (sourcing runs the
# capture and exits 0), so slice the two functions into a lib and source
# only that. The awk stops at the closing `}` of cap_lineage (verified:
# no other line matches `^}$` inside it).
LIN_LIB="$TMPROOT/caplineage-lib.sh"
awk '/^cap_is_plain_token\(\)/ {f=1} f {print} /^cap_lineage\(\)/ {g=1} g && /^\}$/ {exit}' "$CAPTURE" >"$LIN_LIB"
# Directly assert cap_lineage output per shared case (4 lines per case:
# path, header id, expect parent, expect root). Line-oriented reads keep
# the unsafe-root-id "bad id!" dir (a space in the path) in one piece.
if [ -s "$LIN_CASES_FILE" ]; then
while IFS= read -r LIN_F && IFS= read -r LIN_ID && IFS= read -r LIN_P && IFS= read -r LIN_R; do
  LIN_OUT="$(bash -c '. "$1"; cap_lineage "$2"' _ "$LIN_LIB" "$LIN_F" 2>/dev/null || true)"
  LIN_OK=1
  if [ -n "$LIN_P" ]; then
    printf '%s' "$LIN_OUT" | jq -e --arg v "$LIN_P" '.parentSessionId == $v' >/dev/null 2>&1 || LIN_OK=0
  else
    printf '%s' "$LIN_OUT" | jq -e 'has("parentSessionId") == false' >/dev/null 2>&1 || LIN_OK=0
  fi
  if [ -n "$LIN_R" ]; then
    printf '%s' "$LIN_OUT" | jq -e --arg v "$LIN_R" '.rootSessionId == $v' >/dev/null 2>&1 || LIN_OK=0
  else
    printf '%s' "$LIN_OUT" | jq -e 'has("rootSessionId") == false' >/dev/null 2>&1 || LIN_OK=0
  fi
  if [ "$LIN_OK" = "1" ]; then
    ok "cap_lineage $LIN_ID -> parent=${LIN_P:-none} root=${LIN_R:-none}"
  else
    bad "cap_lineage $LIN_ID: got $LIN_OUT want parent=${LIN_P:-none} root=${LIN_R:-none}"
  fi
done <"$LIN_CASES_FILE"
else
  bad "shared lineage fixture missing at $LIN_FIXTURE"
fi

echo
echo "== A2: where omp made a session out of another one =="
# The cases the Rust reader (kb_core::sessions::links::omp_origin) is held to.
WAY_FIXTURE="$HOOKS_DIR/../../../crates/kb-core/tests/fixtures/session_link_cases.json"
WAY_ROOT="$TMPROOT/ways"
WAY_LIB="$TMPROOT/caporigin-lib.sh"
mkdir -p "$WAY_ROOT"
{
  printf 'capt() { "$@"; }\n'
  awk '/^CAP_ORIGIN=/ {f=1} f {print} /^cap_origin\(\)/ {g=1} g && /^\}$/ {exit}' "$CAPTURE"
} >"$WAY_LIB"
WAY_N="$(jq '.omp | length' "$WAY_FIXTURE" 2>/dev/null || echo 0)"
[ "$WAY_N" -gt 0 ] || bad "shared link fixture missing at $WAY_FIXTURE"
# The same two messages in every file; only one case names one of them.
WAY_ROWS='{"type":"message","id":"aaaa0001","parentId":null,"timestamp":"2026-09-01T10:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}
{"type":"message","id":"bbbb0002","parentId":"aaaa0001","timestamp":"2026-09-01T10:00:02.000Z","message":{"role":"assistant","content":[{"type":"text","text":"ho"}]}}'
WAY_I=0
while [ "$WAY_I" -lt "$WAY_N" ]; do
  WAY_CASE="$(jq -c --argjson i "$WAY_I" '.omp[$i]' "$WAY_FIXTURE")"
  WAY_NAME="$(jq -r '.name' <<<"$WAY_CASE")"
  { jq -c '{type: "session", timestamp: "2026-09-01T10:00:00.000Z", cwd: "/tmp/kb-omp-fixture"} + .header' <<<"$WAY_CASE"
    printf '%s\n' "$WAY_ROWS"; } >"$WAY_ROOT/$WAY_NAME.jsonl"
  # A place is said only with the time of its row, so only where it is there.
  WAY_WANT="$(jq -c '.expect | if . == null then {} else
    {originKind: .kind, originSessionId: .session_id}
    + (if .at_id == "bbbb0002" then {originAt: "bbbb0002@2026-09-01T10:00:02.000Z"} else {} end) end' <<<"$WAY_CASE")"
  WAY_OUT="$(bash -c '. "$1"; cap_origin "$2"' _ "$WAY_LIB" "$WAY_ROOT/$WAY_NAME.jsonl" 2>/dev/null || true)"
  if [ "$WAY_OUT" = "$WAY_WANT" ]; then ok "origin: $WAY_NAME"; else bad "origin $WAY_NAME: got $WAY_OUT want $WAY_WANT"; fi
  WAY_I=$((WAY_I + 1))
done
# And it reaches the capture, beside what was there.
WAY_OUTDIR="$TMPROOT/sessions-ways"
mkdir -p "$WAY_OUTDIR"
KB_SESSIONS_DIR="$WAY_OUTDIR" "$CAPTURE" "$WAY_ROOT/rewind-says-where.jsonl" >/dev/null 2>&1
WAY_FIRST="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$WAY_OUTDIR" -name "session-*.html" | head -1)" 2>/dev/null)"
if printf '%s' "$WAY_FIRST" | jq -e '.type == "adapter-meta" and .originKind == "way" and .originAt == "bbbb0002@2026-09-01T10:00:02.000Z" and has("rootSessionId") == false' >/dev/null 2>&1; then
  ok "the capture says where the session came from"
else
  bad "the capture does not say where the session came from: $WAY_FIRST"
fi

echo
echo "== A2: cap_lineage splits ancestor dirs literally (no glob expansion) =="
# A stem-shaped dir whose prefix carries a glob char is not a <ts> stem
# (its prefix is not timestamp-shaped). With pathname expansion on, the
# `202?-...` word would expand to the sibling `2022-...` stem and
# misattribute the root. With `set -f` the split is literal: {}.
GLOB_ROOT="$TMPROOT/globlineage"
mkdir -p "$GLOB_ROOT/202?-09-01T10-00-00-000Z_roootG"
mkdir -p "$GLOB_ROOT/2022-09-01T10-00-00-000Z_roootG"
printf '%s\n%s\n' '{"type":"session","id":"childG001","timestamp":"2026-09-01T10:00:00.000Z","cwd":"/tmp/kb-omp-fixture"}' '{"type":"message","id":"m1","timestamp":"2026-09-01T10:00:01.000Z","message":{"role":"user","content":[{"type":"text","text":"hi"}]}}' > "$GLOB_ROOT/202?-09-01T10-00-00-000Z_roootG/childG001.jsonl"
GLOB_OUT="$(cd "$GLOB_ROOT" && bash -c '. "$1"; cap_lineage "$2"' _ "$LIN_LIB" "$GLOB_ROOT/202?-09-01T10-00-00-000Z_roootG/childG001.jsonl" 2>/dev/null || true)"
if printf '%s' "$GLOB_OUT" | jq -e 'keys == []' >/dev/null 2>&1; then
  ok "cap_lineage splits glob-char dirs literally (no root from '?')"
else
  bad "cap_lineage glob-expanded an ancestor dir: $GLOB_OUT (want {})"
fi
# Static wiring pin: --argjson lineage reaches exactly the main transcript
# and both segment (P1/PN) translations; the sidecar call takes none.
LIN_NARG="$(grep -c -- '--argjson lineage' "$CAPTURE")"
if [ "$LIN_NARG" = "3" ]; then
  ok "lineage argjson on the main + both segment translations only (3 sites)"
else
  bad "lineage argjson site count is $LIN_NARG, want 3 (main + P1 + PN)"
fi
# A top-level capture still lands and carries neither lineage key.
LIN_OUTDIR="$TMPROOT/sessions-lineage"
mkdir -p "$LIN_OUTDIR"
KB_SESSIONS_DIR="$LIN_OUTDIR" "$CAPTURE" "$LIN_ROOT/case-0/bucket/2026-09-01T10-00-00-000Z_root0001.jsonl" >/dev/null 2>&1
LIN_FIRST="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$LIN_OUTDIR" -name "session-*-root0001.html" | head -1)" 2>/dev/null)"
if printf '%s' "$LIN_FIRST" | jq -e 'has("parentSessionId") == false and has("rootSessionId") == false' >/dev/null 2>&1; then
  ok "top-level capture carries neither lineage key"
else
  bad "top-level capture lineage keys wrong: $LIN_FIRST"
fi
# A child capture carries both.
LIN_OUTDIR2="$TMPROOT/sessions-lineage2"
mkdir -p "$LIN_OUTDIR2"
KB_SESSIONS_DIR="$LIN_OUTDIR2" "$CAPTURE" "$LIN_ROOT/case-1/bucket/2026-09-01T10-00-00-000Z_root0001/child0001.jsonl" >/dev/null 2>&1
LIN_FIRST2="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$(find "$LIN_OUTDIR2" -name "session-*-child0001.html" | head -1)" 2>/dev/null)"
if printf '%s' "$LIN_FIRST2" | jq -e '.parentSessionId == "root0001" and .rootSessionId == "root0001"' >/dev/null 2>&1; then
  ok "child capture stamps parent/root lineage"
else
  bad "child capture lineage wrong: $LIN_FIRST2"
fi
# Sidecar translations still succeed alongside lineage capture: a failing
# kb parks the translated main transcript (carrying lineage) AND the
# staged sidecar (translated with no lineage arg) in the spool.
LIN_SPOOLD="$TMPROOT/linspool"
LIN_BIN="$TMPROOT/linbin"
mkdir -p "$LIN_SPOOLD" "$LIN_BIN"
mkdir -p "$LIN_ROOT/case-1/bucket/2026-09-01T10-00-00-000Z_root0001/child0001"
jq -nc '{type:"session",version:3,id:"side0001",timestamp:"2026-09-01T10:00:00.000Z",cwd:"/tmp/kb-omp-fixture"}' >"$LIN_ROOT/case-1/bucket/2026-09-01T10-00-00-000Z_root0001/child0001/Worker.jsonl"
jq -nc '{type:"message",id:"sm1",parentId:null,timestamp:"2026-09-01T10:00:01.000Z",message:{role:"user",content:[{type:"text",text:"side work"}]}}' >>"$LIN_ROOT/case-1/bucket/2026-09-01T10-00-00-000Z_root0001/child0001/Worker.jsonl"
cat >"$LIN_BIN/kb" <<'KB'
#!/usr/bin/env bash
[ "${LIN_KB_FAIL:-}" = 1 ] && exit 1
exit 0
KB
chmod +x "$LIN_BIN/kb"
LIN_SIDE_OUT="$TMPROOT/linside-out"
mkdir -p "$LIN_SIDE_OUT"
(
  export PATH="$LIN_BIN:$PATH" KB_SESSIONS_DIR="$LIN_SIDE_OUT" KB_CAPTURE_SPOOL="$LIN_SPOOLD" LIN_KB_FAIL=1
  "$CAPTURE" "$LIN_ROOT/case-1/bucket/2026-09-01T10-00-00-000Z_root0001/child0001.jsonl" >/dev/null 2>&1
)
LIN_SPOOL_MAIN="$(head -1 "$LIN_SPOOLD/child0001.jsonl" 2>/dev/null)"
if printf '%s' "$LIN_SPOOL_MAIN" | jq -e '.parentSessionId == "root0001" and .rootSessionId == "root0001"' >/dev/null 2>&1 \
  && [ -s "$LIN_SPOOLD/child0001.jsonl" ] && ls "$LIN_SPOOLD/child0001/subagents"/agent-*.jsonl >/dev/null 2>&1; then
  ok "sidecar translation succeeds with lineage (spooled main carries it, sidecar staged)"
else
  bad "sidecar/lineage spool wrong: main=$LIN_SPOOL_MAIN spool=$(find "$LIN_SPOOLD" 2>/dev/null | tr '\n' ' ')"
fi
# Segmented capture stamps lineage on EVERY part: force a small segment
# target with the real kb so the child file lands as several parts.
if PATH="$REAL_PATH" command -v kb >/dev/null 2>&1 \
  || [ -n "${KB_BIN_DIR:-}" ] && [ -x "${KB_BIN_DIR:-}/kb" ]; then
  LIN_SEG_ROOT="$TMPROOT/linseg"
  mkdir -p "$LIN_SEG_ROOT/bucket/2026-09-01T10-00-00-000Z_root0001"
  LIN_SEG_FILE="$LIN_SEG_ROOT/bucket/2026-09-01T10-00-00-000Z_root0001/segchild.jsonl"
  {
    jq -nc '{type:"session",version:3,id:"segchild",timestamp:"2026-09-01T10:00:00.000Z",cwd:"/tmp/kb-omp-fixture"}'
    jq -nc '{type:"message",id:"m1",parentId:null,timestamp:"2026-09-01T10:00:01.000Z",message:{role:"user",content:[{type:"text",text:"turn one message body"}]}}'
    jq -nc '{type:"message",id:"m2",parentId:"m1",timestamp:"2026-09-01T10:00:02.000Z",message:{role:"assistant",model:"m",content:[{type:"text",text:"turn one answer body"}]}}'
    jq -nc '{type:"message",id:"m3",parentId:"m2",timestamp:"2026-09-01T10:00:03.000Z",message:{role:"user",content:[{type:"text",text:"turn two message body"}]}}'
    jq -nc '{type:"message",id:"m4",parentId:"m3",timestamp:"2026-09-01T10:00:04.000Z",message:{role:"assistant",model:"m",content:[{type:"text",text:"turn two answer body"}]}}'
    jq -nc '{type:"message",id:"m5",parentId:"m4",timestamp:"2026-09-01T10:00:05.000Z",message:{role:"user",content:[{type:"text",text:"turn three message body"}]}}'
    jq -nc '{type:"message",id:"m6",parentId:"m5",timestamp:"2026-09-01T10:00:06.000Z",message:{role:"assistant",model:"m",content:[{type:"text",text:"turn three answer body"}]}}'
  } >"$LIN_SEG_FILE"
  LIN_SEG_OUT="$TMPROOT/linseg-out"
  mkdir -p "$LIN_SEG_OUT"
  (
    PATH="$REAL_PATH"
    KB_SESSIONS_DIR="$LIN_SEG_OUT"
    KB_CAPTURE_SEGMENTS=1
    KB_CAPTURE_SEGMENT_BYTES=300
    export PATH KB_SESSIONS_DIR KB_CAPTURE_SEGMENTS KB_CAPTURE_SEGMENT_BYTES
    "$CAPTURE" "$LIN_SEG_FILE" >/dev/null 2>&1
  )
  LIN_SEG_FILES="$(find "$LIN_SEG_OUT" -name 'session-*-segchild*.html' 2>/dev/null)"
  LIN_SEG_N="$(printf '%s\n' "$LIN_SEG_FILES" | grep -c . || true)"
  LIN_SEG_OK=1
  [ "$LIN_SEG_N" -ge 2 ] || LIN_SEG_OK=0
  for part in $LIN_SEG_FILES; do
    part_first="$(awk '/<pre>/{sub(/.*<pre>/,""); print; exit}' "$part" 2>/dev/null)"
    printf '%s' "$part_first" | jq -e '.parentSessionId == "root0001" and .rootSessionId == "root0001"' >/dev/null 2>&1 || LIN_SEG_OK=0
  done
  if [ "$LIN_SEG_OK" = "1" ]; then
    ok "segmented capture stamps parent/root lineage on every part ($LIN_SEG_N parts)"
  else
    bad "segmented lineage wrong or too few parts: n=$LIN_SEG_N files=$LIN_SEG_FILES"
  fi
else
  echo "skip - no real kb on PATH or in KB_BIN_DIR, cannot exercise the segmented lineage run" >&2
fi

echo
echo "== T20: omp images: user + toolResult images become blob_ref blocks =="
IMG_SESSION="$TMPROOT/images.jsonl"
{
  title='{"type":"title","v":1,"title":"images test"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$SCRIPT_DIR/fixtures/omp-session-images.jsonl"
} >"$IMG_SESSION"
IMG_OUTDIR="$TMPROOT/sessions-images"
mkdir -p "$IMG_OUTDIR"
KB_SESSIONS_DIR="$IMG_OUTDIR" "$CAPTURE" "$IMG_SESSION" >/dev/null 2>&1
img_out="$(find "$IMG_OUTDIR" -name 'session-*-imgsess1.html' | head -1)"
img_body="$(sed -n '/<pre>/,/<\/pre>/p' "$img_out" 2>/dev/null | sed '1d;$s|</pre>$||')"
if [ -n "$img_out" ]; then
  ok "images fixture captured"
else
  bad "images fixture produced no capture file"
fi
if printf '%s\n' "$img_body" | jq -e 'select(.type == "user" and (.message.content | map(select(.type == "image")) | length) == 1) | .message.content[1] | select(.source.type == "blob_ref" and .source.media_type == "image/png")' >/dev/null 2>&1; then
  ok "user message carries a blob_ref image block"
else
  bad "user image blob_ref missing: $img_body"
fi
if printf '%s\n' "$img_body" | jq -e 'select(.message.content | map(select(.type == "tool_result")) | length == 1) | .message.content[0].content | map(select(.type == "image")) | length == 1' >/dev/null 2>&1; then
  ok "tool_result keeps its text entry plus an image block"
else
  bad "tool_result image missing: $img_body"
fi
img_sha="$(printf '%s\n' "$img_body" | jq -r 'select(.type == "user") | .message.content[1].source.sha256 // empty' | head -1)"
if [ "$img_sha" = "abababababababababababababababababababababababababababababababab" ]; then
  ok "user image carries the invented blob sha"
else
  bad "user image sha wrong: $img_sha"
fi
if printf '%s\n' "$img_body" | jq -e '[.. | objects | select(.type == "image")] | map(select(has("data"))) | length == 0' >/dev/null 2>&1; then
  ok "no image block in the capture keeps a data key"
else
  bad "an image block kept its data key"
fi
img_user_text="$(printf '%s\n' "$img_body" | jq -r 'select(.type == "user") | .message.content[0].text // empty' | head -1)"
if [ "$img_user_text" = "look at this screenshot" ]; then
  ok "user text entry body preserved alongside the image block"
else
  bad "user text body wrong: $img_user_text"
fi
img_tool_text="$(printf '%s\n' "$img_body" | jq -r 'select(.message.content | map(select(.type == "tool_result")) | length == 1) | .message.content[0].content[0].text // empty' | head -1)"
if [ "$img_tool_text" = "opened the picture" ]; then
  ok "tool_result text entry body preserved alongside the image block"
else
  bad "tool_result text body wrong: $img_tool_text"
fi
img_tool_sha="$(printf '%s\n' "$img_body" | jq -r 'select(.message.content | map(select(.type == "tool_result")) | length == 1) | .message.content[0].content[1].source.sha256 // empty' | head -1)"
if [ "$img_tool_sha" = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd" ]; then
  ok "tool_result image carries the invented blob sha"
else
  bad "tool_result image sha wrong: $img_tool_sha"
fi

echo
echo "== T20: omp images: a 3000-char result keeps intent + whole text beside the image =="
LONG_SESSION="$TMPROOT/long-images.jsonl"
{
  title='{"type":"title","v":1,"title":"long images test"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$SCRIPT_DIR/fixtures/omp-session-images-long.jsonl"
} >"$LONG_SESSION"
LONG_OUTDIR="$TMPROOT/sessions-long-images"
mkdir -p "$LONG_OUTDIR"
KB_SESSIONS_DIR="$LONG_OUTDIR" "$CAPTURE" "$LONG_SESSION" >/dev/null 2>&1
long_out="$(find "$LONG_OUTDIR" -name 'session-*-imgsess2.html' | head -1)"
long_body="$(sed -n '/<pre>/,/<\/pre>/p' "$long_out" 2>/dev/null | sed '1d;$s|</pre>$||')"
if [ -n "$long_out" ]; then
  ok "long images fixture captured"
else
  bad "long images fixture produced no capture file"
fi
if printf '%s\n' "$long_body" | jq -e 'select(.message.content | map(select(.type == "tool_result")) | length == 1) | .message.content[0].content[0].text | startswith("[intent] Checking the picture ladder\n")' >/dev/null 2>&1; then
  ok "tool_result text keeps the intent prefix beside the image"
else
  bad "intent prefix missing beside image"
fi
# The image part has no text, so the join ends with one newline; 3001 chars is
# under the 16384-char result cap and nothing is cut. A result cut at the cap
# beside an image is RESULTCAP's rc_long, below.
if printf '%s\n' "$long_body" | jq -e 'select(.message.content | map(select(.type == "tool_result")) | length == 1) | .message.content[0].content[0].text == ("[intent] Checking the picture ladder\n" + ([range(0; 3000) | "y"] | join("")) + "\n")' >/dev/null 2>&1; then
  ok "a 3000-char tool_result text is stored whole beside the image"
else
  bad "tool_result text cut or changed beside the image"
fi
if printf '%s\n' "$long_body" | jq -e 'select(.message.content | map(select(.type == "tool_result")) | length == 1) | .message.content[0].content | map(select(.type == "image")) | length == 1' >/dev/null 2>&1; then
  ok "long tool_result still keeps its image block"
else
  bad "image missing on long tool_result"
fi

echo
echo "== STATSX3: harness_usage (cache, cost, duration, context) =="

SX_SESSION="$TMPROOT/statsx.jsonl"
{
  title='{"type":"title","v":1,"title":"statsx"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$SCRIPT_DIR/fixtures/statsx-omp-session.jsonl"
} >"$SX_SESSION"
rm -f "$KB_SESSIONS_DIR"/session-*.html
"$CAPTURE" "$SX_SESSION" >/dev/null 2>&1
sx_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-statsx01.html' | head -1)"
sx_body="$(sed -n '/<pre>/,/<\/pre>/p' "$sx_out" 2>/dev/null | sed '1d;$s|</pre>$||')"
if [ -n "$sx_out" ]; then ok "statsx fixture captured"; else bad "statsx fixture produced no capture"; fi
sx_line() { printf '%s\n' "$sx_body" | jq -c "select(.type == \"assistant\" and (.message.content[0].text == \"$1\"))" 2>/dev/null; }
sxq() { sx_line "$1" | jq -r "$2" 2>/dev/null; }

if [ "$(sxq ok '.message.harness_usage.response_id')" = "R1" ] \
  && [ "$(sxq ok '.message.harness_usage.schema')" = "omp-usage/1" ] \
  && [ "$(sxq ok '.message.harness_usage | [.cache_read, .cache_write, .cost.total, .duration_ms, .ttft_ms, .completed_at, .stop_reason, .context.prompt_tokens, .context.compaction_epoch, .input, .output] | map(tostring) | join(",")')" = "900,40,0.0123,4200,310,1793527320000,toolUse,1040,2,100,50" ]; then
  ok "R1 line carries cache, cost, duration, ttft, completion, stop reason, context (raw input, cache not folded)"
else
  bad "R1 harness_usage wrong: $(sx_line ok)"
fi
if [ "$(sxq ok '.message.harness_usage.provider // "none"')" = "prov-x" ] \
  && [ "$(sxq junk '.message.harness_usage | has("provider")')" = "false" ]; then
  ok "the provider rides harness_usage; one that is no text is omitted"
else
  bad "provider wrong: $(sx_line ok) / $(sx_line junk)"
fi
if sx_line ok | grep -q '"usage":{"input_tokens":1040,"output_tokens":50}'; then
  ok "R1 legacy usage unchanged (input folds cacheRead+cacheWrite)"
else
  bad "R1 legacy usage changed"
fi
if [ -n "$(sx_line dup)" ] && [ "$(sxq dup '.message.harness_usage // "none"')" = "none" ] \
  && sx_line dup | grep -q '"usage":{"input_tokens":1040,"output_tokens":50}'; then
  ok "duplicate responseId: no harness_usage, legacy usage kept"
else
  bad "duplicate responseId not deduped: $(sx_line dup)"
fi
sx_dedup="$(printf '%s\n' "$sx_body" | jq -s '[.[] | .message.harness_usage?.output // empty] | add')"
sx_naive="$(printf '%s\n' "$sx_body" | jq -s '[.[] | select(.type == "assistant" and (has("leftBehind") | not)) | .message.usage.output_tokens // 0] | add')"
# deduped = R1 50 + R5(R6) 7 = 57 ; naive legacy sum over the live lines = 50+50+5+0+7 = 112
if [ "$sx_dedup" = "57" ] && [ "$sx_naive" = "112" ] && [ "$sx_dedup" != "$sx_naive" ]; then
  ok "sum of harness_usage.output is the deduped total (57), a naive per-line sum differs (112)"
else
  bad "dedupe sums wrong: dedup=$sx_dedup naive=$sx_naive"
fi
want_r3='{"sessionId":"statsx01","timestamp":"2026-11-01T10:04:00.000Z","cwd":"/tmp/statsx-fixture","type":"assistant","message":{"role":"assistant","model":"synthetic/model-x","content":[{"type":"text","text":"plain"}],"usage":{"input_tokens":10,"output_tokens":5}}}'
if [ "$(sx_line plain | jq -c .)" = "$want_r3" ] && ! printf '%s' "$(sx_line plain)" | grep -q harness_usage; then
  ok "response without responseId or new data is byte-identical to the pre-STATSX3 line"
else
  bad "plain line changed: $(sx_line plain)"
fi
if [ "$(sxq junk '.message.harness_usage | [has("input"), has("output"), has("cost"), has("duration_ms"), has("ttft_ms"), has("context"), .cache_read, .cache_write] | map(tostring) | join(",")')" = "true,false,false,false,false,false,0,0" ] \
  && [ "$(sxq junk '.message.harness_usage.response_id')" = "R4" ]; then
  ok "junk numerics / non-object cost and context translate and are omitted"
else
  bad "junk line wrong: $(sx_line junk)"
fi
if [ "$(sxq 'live R6' '.message.harness_usage.response_id')" = "R6" ] \
  && sx_line abandoned | jq -e 'has("leftBehind") and (.message | has("harness_usage") | not)' >/dev/null 2>&1; then
  ok "abandoned-branch duplicate responseId does not suppress the live entry"
else
  bad "leaf-chain-only dedupe broken: $(sx_line 'live R6')"
fi

# zero-cache, no cost, no responseId (omp-subagent.jsonl shape): no harness_usage
rm -f "$KB_SESSIONS_DIR"/session-*.html
SX_SUB="$TMPROOT/statsx-sub.jsonl"
{
  title='{"type":"title","v":1,"title":"sub"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$SCRIPT_DIR/fixtures/omp-subagent.jsonl"
} >"$SX_SUB"
"$CAPTURE" "$SX_SUB" >/dev/null 2>&1
sub_out="$(find "$KB_SESSIONS_DIR" -name 'session-*.html' | head -1)"
sub_body="$(sed -n '/<pre>/,/<\/pre>/p' "$sub_out" 2>/dev/null | sed '1d;$s|</pre>$||')"
if [ -n "$sub_out" ] && printf '%s\n' "$sub_body" | grep -q '"usage"' \
  && ! printf '%s\n' "$sub_body" | grep -q harness_usage; then
  ok "zero-cache usage without cost/responseId emits no harness_usage"
else
  bad "subagent-shaped capture gained harness_usage or failed"
fi

echo
echo "== OMP-CAP-A: ask -> AskUserQuestion =="

rm -f "$KB_SESSIONS_DIR"/session-*.html
AK_SESSION="$TMPROOT/ask.jsonl"
{
  title='{"type":"title","v":1,"title":"ask"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$SCRIPT_DIR/fixtures/omp-session-ask.jsonl"
} >"$AK_SESSION"
"$CAPTURE" "$AK_SESSION" >/dev/null 2>&1
ak_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-fx0a5c01-*.html' | head -1)"
# the capture HTML-escapes the <pre> body; undo it (amp last) to read the JSONL
ak_body="$(sed -n '/<pre>/,/<\/pre>/p' "$ak_out" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g')"
if [ -n "$ak_out" ]; then ok "ask fixture captured"; else bad "ask fixture produced no capture"; fi
# the tool_use for a call id / the event carrying the result for a call id
ak_use() { printf '%s\n' "$ak_body" | jq -c --arg id "$1" 'select(.type == "assistant") | .message.content[]? | select(.type == "tool_use" and .id == $id)' 2>/dev/null; }
ak_res() { printf '%s\n' "$ak_body" | jq -c --arg id "$1" 'select(.type == "user" and ([.message.content[]? | select(.type == "tool_result" and .tool_use_id == $id)] | length) > 0)' 2>/dev/null; }
aku() { ak_use "$1" | jq -r "$2" 2>/dev/null; }
akr() { ak_res "$1" | jq -c "$2" 2>/dev/null; }

if [ "$(aku ask_a '.name')" = "AskUserQuestion" ] \
  && [ "$(aku ask_a '.input | tojson')" = '{"questions":[{"question":"Pick a store","header":"Store","options":[{"label":"sqlite","description":"file"},{"label":"redis","description":"memory"}],"multiSelect":false}]}' ]; then
  ok "(a) questions-shape call becomes AskUserQuestion input; omp multi -> multiSelect; id and i not copied"
else
  bad "(a) call wrong: $(ak_use ask_a)"
fi
if [ "$(akr ask_a '.toolUseResult')" = '{"questions":[{"question":"Pick a store"}],"answers":{"Pick a store":["sqlite"]}}' ] \
  && [ "$(akr ask_a '.message.content[0].type')" = '"tool_result"' ]; then
  ok "(a) answered ask: event-level toolUseResult keyed by question, tool_result block kept"
else
  bad "(a) result wrong: $(ak_res ask_a)"
fi
if [ "$(akr ask_b '.toolUseResult.answers["Which cache"]')" = '["lru","use redis, typed by operator"]' ] \
  && [ "$(aku ask_b '.input.questions[0].multiSelect')" = "true" ]; then
  ok "(b) options + customInput: custom text appended LAST"
else
  bad "(b) wrong: $(ak_res ask_b)"
fi
if [ "$(akr ask_c '.toolUseResult.answers["Name the module"]')" = '["widgets"]' ]; then
  ok "(c) customInput only (single details shape) kept as the answer"
else
  bad "(c) wrong: $(ak_res ask_c)"
fi
if [ "$(aku ask_d '.input | tojson')" = '{"questions":[{"question":"Pick a region & zone"},{"question":"Retention <days> \"max\" it'"'"'s"}]}' ]; then
  ok "(d) html shape: one question per legend, tags stripped, entities decoded, newlines trimmed"
else
  bad "(d) html call wrong: $(ak_use ask_d)"
fi
if [ "$(akr ask_d '.toolUseResult.answers')" = '{"Pick a region & zone":"eu","days":"30"}' ] \
  && ! ak_res ask_d | grep -q 'drop me'; then
  ok "(d) details.answers keyed by question (name fallback, number stringified); note not copied"
else
  bad "(d) html result wrong: $(ak_res ask_d)"
fi
if [ "$(aku ask_e '.name')" = "AskUserQuestion" ] \
  && [ "$(aku ask_e '.input | tojson')" = '{"questions":[{"question":"Choose a color"}]}' ] \
  && [ -z "$(ak_res ask_e)" ]; then
  ok "(e) unanswered html ask: tool_use only, no result event (pending ask)"
else
  bad "(e) wrong: $(ak_use ask_e) / $(ak_res ask_e)"
fi
if [ "$(akr ask_f '.message.content[0].is_error')" = "true" ] \
  && [ "$(akr ask_f 'has("toolUseResult")')" = "false" ]; then
  ok "(f) error ask result: no toolUseResult"
else
  bad "(f) error ask wrong: $(ak_res ask_f)"
fi
if [ "$(aku ask_g '.input | has("i")')" = "false" ] \
  && [ "$(aku ask_g '.input.questions | length')" = "8" ] \
  && [ "$(aku ask_g '.input.questions[0].options | length')" = "12" ] \
  && [ "$(aku ask_g '.input.questions[0].question | length')" = "300" ] \
  && [ "$(akr ask_g '.toolUseResult.questions[0].question | length')" = "300" ]; then
  ok "(g) arguments.i dropped; caps 8 questions / 12 options / 300 chars hold"
else
  bad "(g) caps wrong: $(ak_use ask_g | cut -c1-300)"
fi
if [ "$(aku bash_1 '.name')" = "Bash" ] && [ "$(akr bash_1 'has("toolUseResult")')" = "false" ]; then
  ok "non-ask tool whose details carry answers gets no toolUseResult"
else
  bad "non-ask tool got a toolUseResult: $(ak_res bash_1)"
fi
ak_inputs="$(printf '%s\n' "$ak_body" | jq -c 'select(.type == "assistant") | .message.content[]? | select(.name == "AskUserQuestion") | .input')"
if ! printf '%s' "$ak_inputs" | grep -qE '<form|<fieldset|<input|"i":'; then
  ok "no html and no intent key in any translated ask input"
else
  bad "ask input leaked html or intent: $ak_inputs"
fi
# a non-object arguments value and an html with no legend both degrade to no questions
AK_ODD="$TMPROOT/ask-odd.jsonl"
{
  title='{"type":"title","v":1,"title":"odd"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  printf '%s\n' '{"type":"session","version":3,"id":"fx0a5c02-0000-0000-0000-000000000002","timestamp":"2026-12-01T10:00:00.000Z","cwd":"/work/demo","title":"odd"}'
  printf '%s\n' '{"type":"message","id":"o1","parentId":null,"timestamp":"2026-12-01T10:00:01.000Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"odd_1","name":"ask","arguments":"just text"},{"type":"toolCall","id":"odd_2","name":"ask","arguments":{"html":"<p>no legend here</p>"}}]}}'
} >"$AK_ODD"
rm -f "$KB_SESSIONS_DIR"/session-*.html
"$CAPTURE" "$AK_ODD" >/dev/null 2>&1
odd_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-fx0a5c02-*.html' | head -1)"
odd_body="$(sed -n '/<pre>/,/<\/pre>/p' "$odd_out" 2>/dev/null | sed '1d;$s|</pre>$||')"
if [ "$(printf '%s\n' "$odd_body" | jq -c 'select(.type == "assistant") | .message.content[] | .input' | tr '\n' ' ')" = '{"questions":[]} {"questions":[]} ' ]; then
  ok "non-object arguments and a legend-less html both give an empty questions list"
else
  bad "odd ask shapes wrong: $odd_body"
fi
# caps on the html/legend and result paths, case-insensitive toolName, entry-level details, boolean answers
AK_CAP="$TMPROOT/ask-caps.jsonl"
{
  title='{"type":"title","v":1,"title":"caps"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  printf '%s\n' '{"type":"session","version":3,"id":"fx0a5c03-0000-0000-0000-000000000003","timestamp":"2026-12-01T10:00:00.000Z","cwd":"/work/demo","title":"caps"}'
  jq -nc --arg long "$(printf 'L%.0s' $(seq 1 400))" '
    ([range(2;11) | "<fieldset><legend>Legend \(.)</legend></fieldset>"] | join("")) as $rest |
    {type:"message",id:"c1",parentId:null,timestamp:"2026-12-01T10:00:01.000Z",message:{role:"assistant",content:[
      {type:"toolCall",id:"cap_1",name:"ask",arguments:{html:("<legend></legend><legend> </legend><fieldset><legend>" + $long + "</legend></fieldset>" + $rest)}},
      {type:"toolCall",id:"cap_2",name:"ask",arguments:{questions:[{question:"q1"}]}},
      {type:"toolCall",id:"cap_3",name:"ask",arguments:{questions:[{question:"q2"}]}},
      {type:"toolCall",id:"cap_4",name:"ask",arguments:{questions:[{question:"flag"}]}}]}}'
  jq -nc --arg long "$(printf 'A%.0s' $(seq 1 2500))" '
    {type:"message",id:"c2",parentId:"c1",timestamp:"2026-12-01T10:00:02.000Z",message:{role:"toolResult",toolCallId:"cap_2",toolName:"Ask",content:[{type:"text",text:"ok"}],details:{answers:[{question:"q1",selectedOptions:["x"],customInput:$long}]}}}'
  jq -nc '
    {type:"message",id:"c3",parentId:"c2",timestamp:"2026-12-01T10:00:03.000Z",details:{question:"q2",answer:"yes"},message:{role:"toolResult",toolCallId:"cap_3",toolName:"ask",content:[{type:"text",text:"ok"}]}}'
  jq -nc '
    {type:"message",id:"c4",parentId:"c3",timestamp:"2026-12-01T10:00:04.000Z",message:{role:"toolResult",toolCallId:"cap_4",toolName:"ask",content:[{type:"text",text:"ok"}],details:{question:"flag",answer:false}}}'
} >"$AK_CAP"
rm -f "$KB_SESSIONS_DIR"/session-*.html
"$CAPTURE" "$AK_CAP" >/dev/null 2>&1
cap_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-fx0a5c03-*.html' | head -1)"
ak_body="$(sed -n '/<pre>/,/<\/pre>/p' "$cap_out" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g')"
if [ "$(aku cap_1 '.input.questions | length')" = "8" ] \
  && [ "$(aku cap_1 '.input.questions[0].question | length')" = "300" ] \
  && [ "$(aku cap_1 '.input.questions[1].question')" = "Legend 2" ] \
  && [ "$(aku cap_1 '.input.questions[7].question')" = "Legend 8" ]; then
  ok "html path: 400-char legend capped at 300, 8 legends max, empty legends do not use cap slots"
else
  bad "html legend caps wrong: $(ak_use cap_1 | cut -c1-300)"
fi
if [ "$(akr cap_2 '.toolUseResult.answers.q1 | length')" = "2" ] \
  && [ "$(akr cap_2 '.toolUseResult.answers.q1[1] | length')" = "2000" ] \
  && [ "$(akr cap_2 '.toolUseResult.answers.q1[0]')" = '"x"' ]; then
  ok "result path: toolName Ask matches case-insensitively; 2500-char customInput capped at 2000, appended last"
else
  bad "result cap wrong: $(ak_res cap_2 | cut -c1-300)"
fi
if [ "$(akr cap_3 '.toolUseResult.answers')" = '{"q2":"yes"}' ]; then
  ok "result path: entry-level details fallback yields toolUseResult"
else
  bad "entry-level details wrong: $(ak_res cap_3)"
fi
if [ "$(akr cap_4 '.toolUseResult.answers')" = '{"flag":"false"}' ]; then
  ok "boolean false answer is stringified, not dropped"
else
  bad "false answer wrong: $(ak_res cap_4)"
fi
# a fixture without any ask never grows a toolUseResult (byte-identity of the older fixtures is a PR check)
rm -f "$KB_SESSIONS_DIR"/session-*.html
"$CAPTURE" "$SESSION" >/dev/null 2>&1
plain_out="$(find "$KB_SESSIONS_DIR" -name "session-*-$SAFE_SID.html" | head -1)"
if [ -n "$plain_out" ] && ! grep -q 'toolUseResult\|AskUserQuestion' "$plain_out"; then
  ok "a session without ask carries no toolUseResult"
else
  bad "ask-free session gained ask output"
fi

echo
echo "== OMP-CAP-B: harness_exit for failed bash =="

rm -f "$KB_SESSIONS_DIR"/session-*.html
EX_SESSION="$TMPROOT/exit.jsonl"
{
  title='{"type":"title","v":1,"title":"exit"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$SCRIPT_DIR/fixtures/omp-session-exit.jsonl"
} >"$EX_SESSION"
"$CAPTURE" "$EX_SESSION" >/dev/null 2>&1
ex_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-fx0a5c04-*.html' | head -1)"
ex_body="$(sed -n '/<pre>/,/<\/pre>/p' "$ex_out" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g')"
if [ -n "$ex_out" ]; then ok "exit fixture captured"; else bad "exit fixture produced no capture"; fi
# the harness_exit of the tool_result block for a call id: a number, or "absent"
exv() { printf '%s\n' "$ex_body" | jq -r --arg id "$1" 'select(.type == "user") | .message.content[]? | select(.type == "tool_result" and .tool_use_id == $id) | if has("harness_exit") then (.harness_exit | tojson) else "absent" end' 2>/dev/null; }
if [ "$(exv b1)" = "2" ]; then ok "failed bash (exitCode 2) carries harness_exit 2"; else bad "b1 wrong: $(exv b1)"; fi
for c in b2 b3 b4 b5; do
  if [ "$(exv $c)" = "absent" ]; then ok "$c: no harness_exit (success / no code / async / non-bash)"; else bad "$c gained harness_exit: $(exv $c)"; fi
done
for c in b6 b7 b8 b9 b11 b13 b14 b15; do
  if [ "$(exv $c)" = "absent" ]; then ok "$c: out-of-range, non-integer, async or non-number code yields no key"; else bad "$c gained harness_exit: $(exv $c)"; fi
done
if [ "$(exv b10)" = "1" ] && [ "$(exv b12)" = "4" ] && [ "$(exv b16)" = "255" ]; then
  ok "isError:false with code 1, entry-level details fallback, and 255 (Bash case-insensitive) carry the key"
else
  bad "b10/b12/b16 wrong: $(exv b10) $(exv b12) $(exv b16)"
fi
if [ "$(printf '%s\n' "$ex_body" | jq -c 'select(.type == "user") | .message.content[]? | select(.tool_use_id == "b1") | keys_unsorted')" = '["type","tool_use_id","is_error","content","harness_exit"]' ]; then
  ok "harness_exit is the last key of the block; content unchanged"
else
  bad "key order wrong"
fi

echo
echo "== TOOLVIEW: edit diff and todo state ride toolUseResult =="

rm -f "$KB_SESSIONS_DIR"/session-*.html
# Named without the omp- prefix on purpose: omp-*.jsonl fixtures are globbed by
# the Rust chain tests and need an omp-chain-goldens.json entry.
TV_FIXTURE="$SCRIPT_DIR/fixtures/toolview-omp-session.jsonl"
TV_SESSION="$TMPROOT/toolview.jsonl"
{
  title='{"type":"title","v":1,"title":"toolview"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$TV_FIXTURE"
} >"$TV_SESSION"
"$CAPTURE" "$TV_SESSION" >/dev/null 2>&1
tv_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-fx0a5c05-*.html' | head -1)"
# the capture HTML-escapes the <pre> body; undo it (amp last) to read the JSONL
tv_body="$(sed -n '/<pre>/,/<\/pre>/p' "$tv_out" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g')"
if [ -n "$tv_out" ]; then ok "toolview fixture captured"; else bad "toolview fixture produced no capture"; fi
# the event carrying the result for a call id
tv_res() { printf '%s\n' "$tv_body" | jq -c --arg id "$1" 'select(.type == "user" and ([.message.content[]? | select(.type == "tool_result" and .tool_use_id == $id)] | length) > 0)' 2>/dev/null; }
tvr() { tv_res "$1" | jq -c "$2" 2>/dev/null; }

tv_want_diff="$(jq -c 'select(.type == "message" and .message.toolCallId == "ed_1") | .message.details.diff' "$TV_FIXTURE")"
if [ -n "$tv_want_diff" ] && [ "$(tvr ed_1 '.toolUseResult.ompDiff')" = "$tv_want_diff" ] \
  && [ "$(tvr ed_1 '.toolUseResult.filePath')" = '"/work/demo/src/counter.rs"' ] \
  && [ "$(tvr ed_1 '.toolUseResult | keys_unsorted')" = '["filePath","ompDiff"]' ]; then
  ok "edit result: toolUseResult carries the numbered diff verbatim and details.path as filePath, nothing else"
else
  bad "edit result wrong: $(tv_res ed_1)"
fi
if [ "$(tvr ed_1 'keys_unsorted')" = '["sessionId","timestamp","cwd","type","message","toolUseResult"]' ] \
  && [ "$(tvr ed_1 '.message.content[0]')" = '{"type":"tool_result","tool_use_id":"ed_1","is_error":false,"content":[{"type":"text","text":"Edited src/counter.rs"}]}' ]; then
  ok "edit result: toolUseResult is an event-level sibling of message; the tool_result block is unchanged"
else
  bad "edit result event shape wrong: $(tv_res ed_1)"
fi
if [ "$(tvr td_1 '.toolUseResult')" = '{"ompTodos":[{"phase":"Rename","content":"Rename the counter","status":"completed"},{"phase":"Rename","content":"Update the callers","status":"in_progress"},{"phase":"Verify","content":"Run the unit tests","status":"pending"}]}' ]; then
  ok "todo result: ompTodos flattens phases in order with phase, content and status"
else
  bad "todo result wrong: $(tv_res td_1)"
fi
if [ "$(tvr ed_2 '.message.content[0].is_error')" = "true" ] && [ "$(tvr ed_2 'has("toolUseResult")')" = "false" ] \
  && [ "$(tvr td_2 '.message.content[0].is_error')" = "true" ] && [ "$(tvr td_2 'has("toolUseResult")')" = "false" ]; then
  ok "error edit and error todo results: no toolUseResult"
else
  bad "error result gained a toolUseResult: $(tv_res ed_2) / $(tv_res td_2)"
fi
want_sh='{"sessionId":"fx0a5c05-0000-0000-0000-000000000005","timestamp":"2026-12-02T10:01:05.000Z","cwd":"/work/demo","type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"sh_1","is_error":true,"content":[{"type":"text","text":"check failed"}],"harness_exit":3}]}}'
if [ "$(tv_res sh_1)" = "$want_sh" ]; then
  ok "bash result whose details carry diff and phases: no toolUseResult, line byte-identical (harness_exit kept)"
else
  bad "bash result changed: $(tv_res sh_1)"
fi
if [ "$(tvr ask_1 '.toolUseResult')" = '{"questions":[{"question":"Keep the old name as an alias"}],"answers":{"Keep the old name as an alias":["no"]}}' ]; then
  ok "ask result whose details carry diff and phases: the ask rule wins"
else
  bad "ask result wrong: $(tv_res ask_1)"
fi
if [ "$(tvr ed_3 '.toolUseResult')" = '{"ompDiff":"+1|pub mod counter;"}' ]; then
  ok "toolName Edit matches case-insensitively; entry-level details fallback; no details.path means no filePath key"
else
  bad "entry-level edit details wrong: $(tv_res ed_3)"
fi
if [ "$(tvr td_3 '.toolUseResult')" = '{"ompTodos":[{"phase":"","content":"Only task","status":"pending"},{"phase":"","content":"No status","status":""}]}' ]; then
  ok "todo junk: non-object phases/tasks and non-string content skipped, non-string name and missing status become empty"
else
  bad "todo junk wrong: $(tv_res td_3)"
fi
want_ed4='{"sessionId":"fx0a5c05-0000-0000-0000-000000000005","timestamp":"2026-12-02T10:01:11.000Z","cwd":"/work/demo","type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"ed_4","is_error":false,"content":[{"type":"text","text":"Edited src/odd.rs"}]}]}}'
if [ "$(tv_res ed_4)" = "$want_ed4" ] && [ "$(tvr td_4 'has("toolUseResult")')" = "false" ]; then
  ok "non-string details.diff and non-array details.phases: no toolUseResult, line byte-identical"
else
  bad "malformed details gained a toolUseResult: $(tv_res ed_4) / $(tv_res td_4)"
fi

# caps: 16384 chars of diff, 100 todo entries, 200 chars of content and phase,
# 32 chars of status; the 16384-char result text cap is untouched
TV_GEN_DIFF='[range(0; 2000) | "+\(. + 1)|line"] | join("\n")'
TV_CAP="$TMPROOT/toolview-caps.jsonl"
{
  title='{"type":"title","v":1,"title":"toolview caps"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  printf '%s\n' '{"type":"session","version":3,"id":"fx0a5c06-0000-0000-0000-000000000006","timestamp":"2026-12-02T11:00:00.000Z","cwd":"/work/demo","title":"caps"}'
  printf '%s\n' '{"type":"message","id":"k1","parentId":null,"timestamp":"2026-12-02T11:00:01.000Z","message":{"role":"assistant","content":[{"type":"toolCall","id":"big_ed","name":"edit","arguments":{"path":"/work/demo/big.txt"}},{"type":"toolCall","id":"big_td","name":"todo","arguments":{"op":"replace"}},{"type":"toolCall","id":"long_td","name":"todo","arguments":{"op":"replace"}}]}}'
  jq -nc "($TV_GEN_DIFF) as \$d |"'
    {type:"message",id:"k2",parentId:"k1",timestamp:"2026-12-02T11:00:02.000Z",message:{role:"toolResult",toolCallId:"big_ed",toolName:"edit",content:[{type:"text",text:([range(0; 20000) | "z"] | join(""))}],details:{diff:$d,path:"/work/demo/big.txt",firstChangedLine:1,op:"replace"},isError:false}}'
  jq -nc '
    ([range(0; 250) | "c"] | join("")) as $pad |
    {type:"message",id:"k3",parentId:"k2",timestamp:"2026-12-02T11:00:03.000Z",message:{role:"toolResult",toolCallId:"big_td",toolName:"todo",content:[{type:"text",text:"150 tasks"}],details:{op:"replace",storage:"session",phases:[range(1; 4) as $p | {name:"P\($p)",tasks:[range(1; 51) as $t | {content:("p\($p)-t\($t) " + $pad),status:"pending"}]}]},isError:false}}'
  jq -nc '
    {type:"message",id:"k4",parentId:"k3",timestamp:"2026-12-02T11:00:04.000Z",message:{role:"toolResult",toolCallId:"long_td",toolName:"todo",content:[{type:"text",text:"1 task"}],details:{op:"replace",storage:"session",phases:[{name:([range(0; 250) | "n"] | join("")),tasks:[{content:"short",status:([range(0; 40) | "s"] | join(""))}]}]},isError:false}}'
} >"$TV_CAP"
rm -f "$KB_SESSIONS_DIR"/session-*.html
"$CAPTURE" "$TV_CAP" >/dev/null 2>&1
tvc_out="$(find "$KB_SESSIONS_DIR" -name 'session-*-fx0a5c06-*.html' | head -1)"
tv_body="$(sed -n '/<pre>/,/<\/pre>/p' "$tvc_out" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g')"
tv_want_cut="$(jq -nc "($TV_GEN_DIFF) | .[0:16384]")"
if [ "$(jq -n "($TV_GEN_DIFF) | length > 16384")" = "true" ] \
  && [ "$(tvr big_ed '.toolUseResult.ompDiff | length')" = "16384" ] \
  && [ "$(tvr big_ed '.toolUseResult.ompDiff')" = "$tv_want_cut" ]; then
  ok "edit diff longer than 16384 chars is cut to exactly its first 16384"
else
  bad "diff cap wrong: length $(tvr big_ed '.toolUseResult.ompDiff | length')"
fi
if [ "$(tvr big_ed '.message.content[0].content[0].text | length')" = "16384" ]; then
  ok "edit result text still capped at 16384 chars beside the diff"
else
  bad "result text cap changed: $(tvr big_ed '.message.content[0].content[0].text | length')"
fi
if [ "$(tvr big_td '.toolUseResult.ompTodos | length')" = "100" ] \
  && [ "$(tvr big_td '.toolUseResult.ompTodos | [.[0].phase, .[49].phase, .[50].phase, .[99].phase] | join(",")')" = '"P1,P1,P2,P2"' ] \
  && [ "$(tvr big_td '.toolUseResult.ompTodos | [.[] | .content | length] | unique')" = "[200]" ] \
  && [ "$(tvr big_td '.toolUseResult.ompTodos | [(.[0].content | startswith("p1-t1 c")), (.[99].content | startswith("p2-t50 c"))]')" = "[true,true]" ]; then
  ok "todo caps: first 100 entries in order, content cut to 200 chars"
else
  bad "todo caps wrong: $(tv_res big_td | cut -c1-300)"
fi
if [ "$(tvr long_td '.toolUseResult.ompTodos | [length, (.[0].phase | length), (.[0].status | length), .[0].content]')" = '[1,200,32,"short"]' ]; then
  ok "todo phase name cut to 200 chars and status to 32"
else
  bad "todo phase/status caps wrong: $(tv_res long_td | cut -c1-300)"
fi

echo
echo "== OMPTAIL: stable line ids (uuid = entry id + session id tail) =="

# Named without the omp- prefix on purpose (see TOOLVIEW above). Entry ids:
# 8 lowercase hex, plus one non-hex, one 7 chars, one 9 chars, one uppercase.
LI_FIXTURE="$SCRIPT_DIR/fixtures/lineid-omp-session.jsonl"
LI_SID="0a1b2c3d-1111-4222-8333-444455556666"
LI_TAIL="-1111-4222-8333-444455556666"
li_capture() { # <session header id> -> the unescaped <pre> body on stdout
  local s="$TMPROOT/lineid.jsonl" o
  {
    title='{"type":"title","v":1,"title":"line ids"}'
    pad_len=$((256 - ${#title} - 1))
    printf '%s%*s\n' "$title" "$pad_len" ''
    sed "1s/$LI_SID/$1/" "$LI_FIXTURE"
  } >"$s"
  rm -f "$KB_SESSIONS_DIR"/session-*.html
  "$CAPTURE" "$s" >/dev/null 2>&1
  o="$(find "$KB_SESSIONS_DIR" -name 'session-*.html' | head -1)"
  sed -n '/<pre>/,/<\/pre>/p' "$o" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g'
}
# the uuid (or null) of every user/assistant line, in order
li_uuids() { jq -c -s '[.[] | select(.type == "user" or .type == "assistant") | .uuid // null]' 2>/dev/null; }
li_body="$(li_capture "$LI_SID")"
li_want="[\"0000aa02$LI_TAIL\",\"0000aa03$LI_TAIL\",\"0000aa05$LI_TAIL\",\"0000aa06$LI_TAIL\",null,null,null,null,\"0000aa0d$LI_TAIL\",null]"
if [ "$(printf '%s\n' "$li_body" | li_uuids)" = "$li_want" ]; then
  ok "user, assistant, tool-result and compaction lines carry uuid = entry id + session id tail; non-hex, 7-char, 9-char and uppercase ids and the [session-exit] line carry none"
else
  bad "line uuids wrong: $(printf '%s\n' "$li_body" | li_uuids)"
fi
if [ "$(printf '%s\n' "$li_body" | jq -c 'select((.type == "user" or .type == "assistant") and has("uuid")) | keys_unsorted | last' | sort -u)" = '"uuid"' ] \
  && [ "$(printf '%s\n' "$li_body" | jq -c 'select(.uuid == "0000aa05'"$LI_TAIL"'") | keys_unsorted')" = '["sessionId","timestamp","cwd","type","message","toolUseResult","uuid"]' ]; then
  ok "uuid is the last key of every line that carries one, after toolUseResult"
else
  bad "uuid is not the last key: $(printf '%s\n' "$li_body" | jq -c 'select(has("uuid")) | keys_unsorted' | sort -u | tr '\n' ' ')"
fi
li_want_user='{"sessionId":"'"$LI_SID"'","timestamp":"2026-12-03T09:00:03.000Z","cwd":"/work/demo","type":"user","message":{"role":"user","content":[{"type":"text","text":"rename the counter"}]},"uuid":"0000aa02'"$LI_TAIL"'"}'
li_want_nohex='{"sessionId":"'"$LI_SID"'","timestamp":"2026-12-03T09:00:08.000Z","cwd":"/work/demo","type":"user","message":{"role":"user","content":[{"type":"text","text":"now run the tests"}]}}'
if printf '%s\n' "$li_body" | grep -qxF "$li_want_user" && printf '%s\n' "$li_body" | grep -qxF "$li_want_nohex"; then
  ok "a line with a uuid and a line without one are byte-exact"
else
  bad "line bytes wrong: $(printf '%s\n' "$li_body" | jq -c 'select(.type == "user" and (.message.content[0].type == "text"))' | tr '\n' ' ')"
fi
if [ "$(printf '%s\n' "$li_body" | jq -c 'select(.type == "attachment") | [.uuid, (keys_unsorted | index("uuid"))]')" = '["0000aa01",6]' ]; then
  ok "the recall attachment keeps its own uuid (the bare entry id) in place"
else
  bad "recall attachment uuid changed: $(printf '%s\n' "$li_body" | jq -c 'select(.type == "attachment") | del(.attachment)')"
fi
# a session id that is not a lowercase dashed UUID: no line gains a uuid
li_bad=""
for li_sid in "0A1B2C3D-1111-4222-8333-444455556666" "0a1b2c3d111142228333444455556666" \
  "fx1b2c3d-1111-4222-8333-444455556666" "0a1b2c3d-1111-4222-8333-4444555566667" "0a1b2c3d-1111-4222-8333-44445555666"; do
  li_alt="$(li_capture "$li_sid")"
  if [ "$(printf '%s\n' "$li_alt" | li_uuids)" != '[null,null,null,null,null,null,null,null,null,null]' ] \
    || [ "$(printf '%s\n' "$li_alt" | jq -r 'select(.type == "attachment") | .uuid')" != "0000aa01" ] \
    || [ "$(printf '%s\n' "$li_alt" | jq -r '.sessionId' | sort -u)" != "$li_sid" ]; then
    li_bad="$li_bad $li_sid"
  fi
done
if [ -z "$li_bad" ]; then
  ok "an uppercase, undashed, non-hex, too-long or too-short session id yields no uuid; the attachment keeps its own"
else
  bad "a non-UUID session id still minted uuids:$li_bad"
fi

# A sidecar goes through the same program: its uuids use ITS OWN header id.
LI_ROOT="$TMPROOT/lineid-sidecar"
LI_SUB_SID="9f8e7d6c-aaaa-4bbb-8ccc-ddddeeeeffff"
mkdir -p "$LI_ROOT/parent/" "$LI_ROOT/rec"
cp "$LI_FIXTURE" "$LI_ROOT/parent.jsonl"
sed "1s/$LI_SID/$LI_SUB_SID/" "$LI_FIXTURE" >"$LI_ROOT/parent/Helper.jsonl"
(
  export PATH="$N10_ROOT/bin:$PATH" KB_SESSIONS_DIR="$LI_ROOT/out" KB_CAPTURE_SPOOL="$LI_ROOT/spool" N10_REC="$LI_ROOT/rec"
  mkdir -p "$KB_SESSIONS_DIR"
  "$CAPTURE" "$LI_ROOT/parent.jsonl" >/dev/null 2>&1
)
li_sub="$LI_ROOT/rec/$LI_SID/subagents/agent-Helper.jsonl"
if [ "$(li_uuids <"$LI_ROOT/rec/transcript.jsonl")" = "$li_want" ] \
  && [ "$(li_uuids <"$li_sub")" = "$(printf '%s' "$li_want" | sed "s/$LI_TAIL/${LI_SUB_SID#????????}/g")" ]; then
  ok "a subagent sidecar's lines carry uuids built from its own session id, the parent's from the parent's"
else
  bad "sidecar uuids wrong: main=$(li_uuids <"$LI_ROOT/rec/transcript.jsonl" 2>/dev/null) sidecar=$(li_uuids <"$li_sub" 2>/dev/null)"
fi

echo
echo "== RESULTCAP: a tool result keeps its first 16384 characters =="

# Named without the omp- prefix on purpose (see TOOLVIEW above). Written by
# fixtures/gen-resultcap-omp.py, whose header says what each result holds. The
# same file is in the Rust twin's parity test (omp_tail_parity.rs).
RC_FIXTURE="$SCRIPT_DIR/fixtures/resultcap-omp-session.jsonl"
RC_SESSION="$TMPROOT/resultcap.jsonl"
{
  title='{"type":"title","v":1,"title":"result cap"}'
  pad_len=$((256 - ${#title} - 1))
  printf '%s%*s\n' "$title" "$pad_len" ''
  cat "$RC_FIXTURE"
} >"$RC_SESSION"
rm -f "$KB_SESSIONS_DIR"/session-*.html
"$CAPTURE" "$RC_SESSION" >/dev/null 2>&1
rc_out="$(find "$KB_SESSIONS_DIR" -name 'session-*.html' | head -1)"
rc_body="$(sed -n '/<pre>/,/<\/pre>/p' "$rc_out" 2>/dev/null | sed '1d;$s|</pre>$||' | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g')"
if [ -n "$rc_out" ]; then ok "result cap fixture captured"; else bad "result cap fixture produced no capture"; fi
# the tool_result block of a call id, then a jq test over it
rc_is() { printf '%s\n' "$rc_body" | jq -e --arg id "$1" 'select(.type == "user") | .message.content[]? | objects | select(.type == "tool_result" and .tool_use_id == $id) | '"$2" >/dev/null 2>&1; }
rc_len() { printf '%s\n' "$rc_body" | jq -c --arg id "$1" 'select(.type == "user") | .message.content[]? | objects | select(.type == "tool_result" and .tool_use_id == $id) | .content[0].text | length' 2>/dev/null; }

if rc_is rc_whole '.content[0].text == ([range(0; 1000) | "0123456789"] | join(""))'; then
  ok "a 10000-char result is stored whole"
else
  bad "10000-char result changed: length $(rc_len rc_whole)"
fi
if rc_is rc_edge '.content[0].text == (([range(0; 8192) | "a"] | join("")) + "\n" + ([range(0; 8190) | "b"] | join("")) + "Z")' \
  && [ "$(rc_len rc_edge)" = "16384" ]; then
  ok "two parts that join to exactly 16384 chars are stored whole"
else
  bad "16384-char result changed: length $(rc_len rc_edge)"
fi
# \ud800\udf48 is one 4-byte character, \u00e9 a 2-byte one: the 16384 kept
# characters are 16388 bytes and 16385 UTF-16 units, so only a code point
# count ends on \u00e9. The intent is cut to 500 on its own and put in front
# afterwards.
if rc_is rc_over '.content[0].text == ("[intent] " + ([range(0; 500) | "w"] | join("")) + "\n\ud800\udf48" + ([range(0; 16382) | "c"] | join("")) + "\u00e9")' \
  && [ "$(rc_len rc_over)" = "16894" ]; then
  ok "a 16385-char result loses only its last character, counted in code points, beneath a 500-char intent"
else
  bad "16385-char result cut wrong: length $(rc_len rc_over)"
fi
if rc_is rc_long '.content[0].text == (([range(0; 1638) | "0123456789"] | join("")) + "0123")' \
  && rc_is rc_long '.content | map(select(.type == "image")) | length == 1'; then
  ok "a 20000-char result is cut to its first 16384 chars and keeps its image block"
else
  bad "20000-char result cut wrong: length $(rc_len rc_long)"
fi
if rc_is rc_error '.is_error == true and .harness_exit == 2 and .content[0].text == ([range(0; 16384) | "e"] | join(""))'; then
  ok "a failed bash result is cut at 16384 chars too and keeps is_error and harness_exit"
else
  bad "failed result cut wrong: length $(rc_len rc_error)"
fi

echo
echo "== WAYS-LEFT: messages of a branch that was left =="
# m <id> <parent|null> <user|assistant> <text> : one omp message row
wl_m() {
  local p="\"$2\""; [ "$2" = null ] && p=null
  printf '{"type":"message","id":"%s","parentId":%s,"timestamp":"2026-12-28T10:00:00.000Z","message":{"role":"%s","content":[{"type":"text","text":"%s"}]%s}}\n' "$1" "$p" "$3" "$4" "${5:-}"
}
WL_SID=0abc0001-1111-4222-8333-444444444444
WL_T="-1111-4222-8333-444444444444"
wl_head() { printf '{"type":"session","version":3,"id":"%s","timestamp":"2026-12-28T10:00:00.000Z","cwd":"/tmp/wl"}\n' "$WL_SID"; }
# the capture of the session file on stdin, line by line
wl_body() {
  rm -f "$KB_SESSIONS_DIR"/session-*.html
  cat >"$TMPROOT/wl.jsonl"
  "$CAPTURE" "$TMPROOT/wl.jsonl" >/dev/null 2>&1
  sed -n '/<pre>/,/<\/pre>/p' "$(find "$KB_SESSIONS_DIR" -name 'session-*.html' | head -1)" | sed '1s/.*<pre>//;$s|</pre>.*$||'
}
wl_live_a() { wl_m 0a000001 null user one; wl_m 0a000002 0a000001 assistant "answer one"; }
wl_left() {
  wl_m 0b000001 0a000002 user "left ask"
  wl_m 0b000002 0b000001 assistant "left answer" ',"responseId":"r-left","usage":{"input":3,"output":4}'
  printf '{"type":"custom","customType":"kb.recall","id":"0b000003","parentId":"0b000002","timestamp":"2026-12-28T10:00:00.000Z","data":{"markers":[{"kb":"k","id":"aaaaaaaaaaaa"}]}}\n'
  wl_m 0b000004 0b000003 user "left last"
}
wl_live_b() { wl_m 0c000001 0a000002 user two; wl_m 0c000002 0c000001 assistant "answer two"; }
{ wl_head; wl_live_a; wl_live_b; } | wl_body >"$TMPROOT/wl.plain"
{ wl_head; wl_live_a; wl_left; wl_live_b; } | wl_body >"$TMPROOT/wl.forked"
if [ "$(grep -c "\"uuid\":" "$TMPROOT/wl.plain")" = 4 ] && grep -v '"leftBehind":' "$TMPROOT/wl.forked" | cmp -s - "$TMPROOT/wl.plain"; then
  ok "the lines of the live chain are byte for byte those of the session without the left branch"
else
  bad "live lines changed: $(grep -v '"leftBehind":' "$TMPROOT/wl.forked" | diff - "$TMPROOT/wl.plain" | head -5)"
fi
if [ "$(jq -r '.uuid // .type' "$TMPROOT/wl.forked" | tr '\n' ' ')" = "adapter-meta 0a000001$WL_T 0a000002$WL_T 0b000001$WL_T 0b000002$WL_T 0b000004$WL_T 0c000001$WL_T 0c000002$WL_T " ] \
  && [ "$(jq -r 'select(has("leftBehind")) | .leftBehind.after' "$TMPROOT/wl.forked" | sort -u)" = "0a000002$WL_T" ]; then
  ok "left messages stand where the file has them, with the same kind of uuid and the row where they parted; a left recall record is no line"
else
  bad "left lines wrong: $(jq -c '[.uuid, .leftBehind]' "$TMPROOT/wl.forked" | tr '\n' ' ')"
fi
if [ "$(jq -r 'select(.message.harness_usage.response_id == "r-left") | .message.usage.output_tokens' "$TMPROOT/wl.forked")" = 4 ]; then
  ok "the usage of a left answer is kept"
else
  bad "usage of the left answer is missing"
fi
# A branch_summary is the text of its place, not a message.
{
  wl_head; wl_live_a; wl_left
  printf '{"type":"branch_summary","id":"0d000001","parentId":"0a000002","timestamp":"2026-12-28T10:00:00.000Z","fromId":"0b000004","summary":"tried the other way"}\n'
  wl_m 0d000002 0d000001 user two
} | wl_body >"$TMPROOT/wl.sum"
if [ "$(jq -c 'select(.subtype == "branch_summary") | [.type, .content, has("message")]' "$TMPROOT/wl.sum")" = '["system","tried the other way",false]' ]; then
  ok "a branch_summary becomes the text of that place, not a message"
else
  bad "branch_summary wrong: $(grep branch_summary "$TMPROOT/wl.sum")"
fi
# /clear still hides everything before it, left branches too; one after it is kept.
{
  wl_head; wl_live_a; wl_left; wl_live_b
  printf '{"type":"reset_boundary","id":"0e000001","parentId":"0c000002","timestamp":"2026-12-28T10:00:00.000Z"}\n'
  wl_m 0e000002 0e000001 user "after clear"; wl_m 0e000003 0e000002 user "left after clear"; wl_m 0e000004 0e000002 user "end"
} | wl_body >"$TMPROOT/wl.clear"
if [ "$(jq -r 'select(.message) | .message.content[0].text + (if has("leftBehind") then " (left)" else "" end)' "$TMPROOT/wl.clear" | tr '\n' ',')" = "after clear,left after clear (left),end," ]; then
  ok "/clear cuts the left branches before it as well"
else
  bad "/clear: $(jq -r '.message.content[0].text // empty' "$TMPROOT/wl.clear" | tr '\n' ',')"
fi
# A chain with a missing parent says nothing about the rows beside it.
{ wl_head; wl_m 0a000001 null user one; wl_m 0c000001 0a00ffff user two; } | wl_body >"$TMPROOT/wl.broken"
if ! grep -q leftBehind "$TMPROOT/wl.broken" && [ "$(jq -r '.message.content[0].text // empty' "$TMPROOT/wl.broken")" = two ]; then
  ok "no message is called left behind when the chain cannot be followed to its start"
else
  bad "broken chain: $(cat "$TMPROOT/wl.broken")"
fi
# omp writes a late record that names the row it is really at.
{ wl_head; wl_live_a; wl_live_b; printf '{"type":"model_usage","id":"0f000001","parentId":"0a000001","activeLeafId":"0c000002","timestamp":"2026-12-28T10:00:00.000Z"}\n'; } | wl_body >"$TMPROOT/wl.late"
if cmp -s "$TMPROOT/wl.late" "$TMPROOT/wl.plain"; then
  ok "a late record that names the current row leaves the conversation as it is"
else
  bad "late record: $(jq -c '[.uuid, .leftBehind]' "$TMPROOT/wl.late" | tr '\n' ' ')"
fi

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
