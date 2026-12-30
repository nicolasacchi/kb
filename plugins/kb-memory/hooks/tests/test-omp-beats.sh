#!/usr/bin/env bash
# test-omp-beats.sh - kb-omp.ts's live-session beats (OL PRES4): what the
# extension hands the beat scripts for tool_call (tool name + the call's `path`
# only, never an edit body), tool_approval_requested (blocked) and
# tool_approval_resolved (unblocked).
#
# Driven WITHOUT omp (the fake `pi` of test-omp-slate.sh); the beat scripts are
# stubs that append their argv and stdin to a log, so nothing reaches a daemon.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-beats.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
OMP_TS="$HOOKS_DIR/kb-omp.ts"

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

echo "== kb-omp.ts live-session beats (PRES4) =="

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  echo "passed=0 failed=0 skipped=1"
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-beats-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT

mkdir -p "$TMPROOT/hooks" "$TMPROOT/repo" "$TMPROOT/bin" "$TMPROOT/code-hooks"
export KB_BEAT_CALLS="$TMPROOT/calls.log"
export KB_CAPTURE_CALLS="$TMPROOT/capture.log"
export KB_PUSH_CALLS="$TMPROOT/push.log"
export KB_INJECT_CALLS="$TMPROOT/inject.log"
export KB_BEAT_PPID_LOG="$TMPROOT/ppid.log"
export KB_BEAT_AT_LOG="$TMPROOT/at.log"
: >"$KB_BEAT_AT_LOG"
: >"$KB_BEAT_PPID_LOG"
: >"$KB_BEAT_CALLS"
: >"$KB_CAPTURE_CALLS"
: >"$KB_PUSH_CALLS"
: >"$KB_INJECT_CALLS"
# Says what the test put into its file, once that file is there.
export KB_NUDGE_SAYS="$TMPROOT/nudge-says"
: >"$KB_NUDGE_SAYS"
# With the flag file the stub hands over to the real script.
export KB_NUDGE_REAL="$HOOKS_DIR/kb-distill-nudge-omp.sh"
export KB_NUDGE_DIR="$TMPROOT/nudge"
mkdir -p "$KB_NUDGE_DIR/sessions" "$KB_NUDGE_DIR/cache/kb"
cat >"$TMPROOT/hooks/kb-distill-nudge-omp.sh" <<'STUB'
#!/usr/bin/env bash
if [ -e "$KB_NUDGE_DIR/real" ]; then
  KB_SESSIONS_DIR="$KB_NUDGE_DIR/sessions" XDG_CACHE_HOME="$KB_NUDGE_DIR/cache" \
    KB_KEEP_EVERY_HOURS=20 exec bash "$KB_NUDGE_REAL"
fi
cat >/dev/null 2>&1
for ((i = 0; i < 200; i++)); do
  [ -e "$KB_NUDGE_SAYS" ] && break
  sleep 0.05
done
cat "$KB_NUDGE_SAYS"
exit 0
STUB
chmod +x "$TMPROOT/hooks/kb-distill-nudge-omp.sh"
for h in kb-recall.sh kb-wake.sh; do
  cat >"$TMPROOT/hooks/$h" <<'STUB'
#!/usr/bin/env bash
body="$(cat | tr -d '\n')"
printf 'CALL %s %s %s\n' "$(basename "$0")" "$*${KB_GROUP_HINT:+ hint=$KB_GROUP_HINT}" "$body" >>"$KB_INJECT_CALLS"
exit 0
STUB
  chmod +x "$TMPROOT/hooks/$h"
done
cat >"$TMPROOT/hooks/kb-capture-omp.sh" <<'STUB'
#!/usr/bin/env bash
body="$(cat | tr -d '\n')"
printf 'CALL kb-capture-omp.sh %s\n' "$body" >>"$KB_CAPTURE_CALLS"
exit 0
STUB
chmod +x "$TMPROOT/hooks/kb-capture-omp.sh"
for h in kb-beat.sh kb-beat-throttle.sh kb-beat-pretool.sh; do
  cat >"$TMPROOT/hooks/$h" <<'STUB'
#!/usr/bin/env bash
# one atomic append: two stubs run concurrently and piecewise writes interleave
body="$(cat | tr -d '\n')"
# A slow start, for the order of what comes after it.
[ -n "${KB_STUB_SLOW:-}" ] && [ "${2:-}" = "${KB_STUB_SLOW% *}" ] && sleep "${KB_STUB_SLOW#* }"
[ "${2:-}" = start ] && [ -n "${KB_STUB_START_SLEEP:-}" ] && sleep "$KB_STUB_START_SLEEP"
printf 'CALL %s %s %s\n' "$(basename "$0")" "$*" "$body" >>"$KB_BEAT_CALLS"
printf 'PPID=%s TERM=%s\n' "$PPID" "${KB_TERM_ID:-}" >>"$KB_BEAT_PPID_LOG"
printf '%s %s\n' "$*" "${KB_BEAT_AT_MS:-none}" >>"$KB_BEAT_AT_LOG"
exit "${KB_STUB_RC:-0}"
STUB
  chmod +x "$TMPROOT/hooks/$h"
done
cat >"$TMPROOT/code-hooks/kb-code-why.sh" <<'STUB'
#!/usr/bin/env bash
cat >/dev/null 2>&1 || true
printf '%s' '{"hookSpecificOutput":{"additionalContext":"SENTINEL-PROVENANCE-BLOCK"}}'
exit 0
STUB
cat >"$TMPROOT/code-hooks/kb-code-annotations.sh" <<'STUB'
#!/usr/bin/env bash
cat >/dev/null 2>&1 || true
printf '%s' '{"hookSpecificOutput":{"additionalContext":"SENTINEL-OPERATOR-FLAG-BLOCK"}}'
exit 0
STUB
chmod +x "$TMPROOT/code-hooks/kb-code-why.sh" "$TMPROOT/code-hooks/kb-code-annotations.sh"
# a fake kb so the slate lane cannot reach a real one; it logs every spawn so
# the startPush guard is pinned (a sub must never get a watch child)
cat >"$TMPROOT/bin/kb" <<'STUB'
#!/usr/bin/env bash
printf 'SPAWN kb %s\n' "$*" >>"$KB_PUSH_CALLS"
# What a `kb` that knows KB_SLATE_WATCH_RUNS says of the daemon: the test writes it.
if [ "${1:-} ${2:-}" = "slate watch" ] && [ "${KB_WATCH_DIES:-}" = "1" ]; then
  printf '{"daemon_run":"run-%s"}\n' "$$"
  exit 1
fi
if [ "${1:-} ${2:-}" = "slate watch" ] && [ -n "${KB_WATCH_LINES:-}" ] && [ "${KB_SLATE_WATCH_RUNS:-}" = "1" ]; then
  exec tail -n +1 -f "$KB_WATCH_LINES"
fi
exit 1
STUB
chmod +x "$TMPROOT/bin/kb"
export KB_GIT_CALLS="$TMPROOT/git.log"
: >"$KB_GIT_CALLS"
cat >"$TMPROOT/bin/git" <<'STUB'
#!/usr/bin/env bash
printf 'GIT %s\n' "$*" >>"$KB_GIT_CALLS"
printf 'synthetic-branch\n'
exit 0
STUB
chmod +x "$TMPROOT/bin/git"

export KB_HOOKS_TEST=1 # without it the extension ignores KB_HOOKS_DIR
export KB_HOOKS_DIR="$TMPROOT/hooks"
export KB_CODE_HOOKS_DIR="$TMPROOT/code-hooks"
export KB_CODE_HOOKS_DIR_TEST=1
export KB_TEST_CWD="$TMPROOT/repo"
export KB_TEST_LINK_CASES="$HOOKS_DIR/../../../crates/kb-core/tests/fixtures/session_link_cases.json"
export KB_CODE_OMP_TS="$(cd "$SCRIPT_DIR/../../../kb-code/hooks" && pwd)/kb-code-omp.ts"
export KB_CODE_ANN_TS="$(cd "$SCRIPT_DIR/../../../kb-code/hooks" && pwd)/kb-code-annotations-omp.ts"

cat >"$TMPROOT/omp-beats.test.ts" <<'TS'
import { expect, setDefaultTimeout, test } from "bun:test";
import { readFileSync, rmSync, writeFileSync } from "node:fs";

// Several tests wait eight times for the log to settle: close to the default 5 s on an idle machine.
setDefaultTimeout(30_000);

const M: any = await import(process.env.KB_OMP_TS!);
const CALLS = process.env.KB_BEAT_CALLS!;
const NUDGE = process.env.KB_NUDGE_SAYS!;
const CAPTURE_CALLS = process.env.KB_CAPTURE_CALLS!;
const PUSH_CALLS = process.env.KB_PUSH_CALLS!;
const INJECT_CALLS = process.env.KB_INJECT_CALLS!;
const SID = "omp-beats-session";
const ctx: any = {
  cwd: process.env.KB_TEST_CWD!,
  hasUI: false,
  sessionManager: { getSessionId: () => SID, getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
};
const mainCtx: any = {
  cwd: process.env.KB_TEST_CWD!,
  hasUI: false,
  agent: { kind: "main", id: "m", name: "main", depth: 0 },
  sessionManager: { getSessionId: () => "omp-main-1", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
};
const subCtx: any = {
  cwd: process.env.KB_TEST_CWD!,
  hasUI: false,
  agent: { kind: "sub", id: "s", name: "explore", depth: 1, parentId: "m" },
  sessionManager: { getSessionId: () => "omp-sub-1", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
};

// What the extension registered and sent, for the tests that ask.
// `agent: true` is one more agent of the same omp; without it, a new omp.
type PiSeen = { commands?: Map<string, any>; user?: string[]; agent?: boolean };
function makePi(seen: PiSeen = {}) {
  if (!seen.agent && M.ompProcess) M.ompProcess.main = null;
  const chain: any = {};
  chain.optional = () => chain;
  chain.describe = () => chain;
  chain.nullable = () => chain;
  const z: any = {
    object: (o: any) => ({ ...chain, shape: o }),
    string: () => chain, number: () => chain, boolean: () => chain, array: () => chain,
  };
  const handlers = new Map<string, any>();
  M.default({
    zod: z,
    on: (e: string, h: any) => handlers.set(e, h),
    registerTool: () => {},
    registerCommand: (name: string, options: any) => seen.commands?.set(name, options),
    registerFlag: () => {},
    getFlag: () => undefined,
    appendEntry: () => {},
    sendMessage: () => {},
    sendUserMessage: (text: any) => seen.user?.push(String(text)),
  });
  return handlers;
}

async function stableRead(path: string): Promise<string> {
  const started = Date.now();
  let last = readFileSync(path, "utf8");
  let stableSince = started;
  for (;;) {
    const cur = readFileSync(path, "utf8");
    if (cur !== last) {
      last = cur;
      stableSince = Date.now();
    }
    if (Date.now() - stableSince >= 300 && Date.now() - started >= 600) return last;
    if (Date.now() - started > 5000) return last;
    await Bun.sleep(50);
  }
}
function logLines(text: string): string[] {
  return text.split("\n").filter((l) => l.startsWith("CALL "));
}
async function calls(): Promise<string[]> {
  return logLines(await stableRead(CALLS));
}
function payload(line: string): any {
  return JSON.parse(line.slice(line.indexOf("{")));
}

test("tool_call hands the throttle the tool name and the path, never the edit body", async () => {
  const h = makePi();
  await h.get("tool_call")(
    { type: "tool_call", toolName: "edit", input: { path: "src/a.rs", old_string: "SECRET-OLD", new_string: "SECRET-NEW" } },
    ctx,
  );
  const lines = (await calls()).filter((l) => l.includes("kb-beat-throttle.sh omp"));
  expect(lines.length).toBe(1);
  const p = payload(lines[0]);
  expect(p.tool_name).toBe("edit");
  expect(p.tool_input).toEqual({ path: "src/a.rs" });
  expect(p.session_id).toBe(SID);
  expect(lines[0]).not.toContain("SECRET");
});

test("tool_call without a string path sends the tool name and no tool_input", async () => {
  const h = makePi();
  await h.get("tool_call")({ type: "tool_call", toolName: "edit", input: { input: "*** patch text ***" } }, ctx);
  const line = (await calls()).filter((l) => l.includes("kb-beat-throttle.sh omp")).pop()!;
  const p = payload(line);
  expect(p.tool_name).toBe("edit");
  expect("tool_input" in p).toBe(false);
  expect(line).not.toContain("patch text");
});

test("an approval request is a blocked beat, its resolution an unblocked beat", async () => {
  const h = makePi();
  await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "needs approval" }, ctx);
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolName: "bash", approved: true }, ctx);
  const lines = await calls();
  const blocked = lines.filter((l) => l.includes("kb-beat.sh omp blocked"));
  const unblocked = lines.filter((l) => l.includes("kb-beat.sh omp unblocked"));
  expect(blocked.length).toBe(1);
  expect(payload(blocked[0]).message).toBe("bash: needs approval");
  expect(unblocked.length).toBe(1);
});

test("a subagent never takes the process identity", async () => {
  delete process.env.KB_SESSION_ID;
  const h = makePi();
  await h.get("session_start")({}, mainCtx);
  await h.get("session_start")({}, subCtx);
  await h.get("before_agent_start")({ prompt: "x" }, subCtx);
  await h.get("tool_call")({ type: "tool_call", toolName: "edit", input: { path: "a.rs" } }, subCtx);
  expect(process.env.KB_SESSION_ID).toBe("omp-main-1");
  expect(process.env.KB_HARNESS).toBe("omp");
});

test("a bash child after a subagent ran sees the main sid", async () => {
  delete process.env.KB_SESSION_ID;
  const h = makePi();
  await h.get("session_start")({}, mainCtx);
  await h.get("session_start")({}, subCtx);
  const r = Bun.spawnSync(["bash", "-c", 'printf %s "$KB_SESSION_ID"'], { env: process.env });
  expect(r.stdout.toString()).toBe("omp-main-1");
});

test("beat is not called for kind sub", async () => {
  await Bun.sleep(600); // let the previous test's fire-and-forget main beat land BEFORE truncating
  writeFileSync(CALLS, "");
  writeFileSync(INJECT_CALLS, "");
  const h = makePi();
  await h.get("session_start")({}, subCtx);
  await h.get("before_agent_start")({ prompt: "x" }, subCtx);
  await h.get("tool_call")({ type: "tool_call", toolName: "edit", input: { path: "a.rs" } }, subCtx);
  await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "needs approval" }, subCtx);
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolName: "bash", approved: true }, subCtx);
  await h.get("session_stop")({ session_file: "" }, subCtx);
  await h.get("session_shutdown")({}, subCtx);
  const subLines = await calls();
  expect(subLines.filter((l) => l.includes("kb-beat.sh") || l.includes("kb-beat-throttle.sh")).length).toBe(0);
  const subInject = logLines(await stableRead(INJECT_CALLS));
  expect(subInject.filter((l) => l.includes("kb-wake.sh") || l.includes("kb-recall.sh")).length).toBe(0);
  // Positive control: the same events for the main agent do beat.
  await h.get("session_start")({}, mainCtx);
  await h.get("before_agent_start")({ prompt: "x" }, mainCtx);
  await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "needs approval" }, mainCtx);
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolName: "bash", approved: true }, mainCtx);
  await h.get("session_stop")({ session_file: "" }, mainCtx);
  await h.get("session_shutdown")({}, mainCtx);
  const mainLines = await calls();
  expect(mainLines.filter((l) => l.includes("kb-beat.sh omp start")).length).toBe(1);
  expect(mainLines.filter((l) => l.includes("kb-beat.sh omp prompt")).length).toBe(1);
  expect(mainLines.filter((l) => l.includes("kb-beat.sh omp blocked")).length).toBe(1);
  expect(mainLines.filter((l) => l.includes("kb-beat.sh omp unblocked")).length).toBe(1);
  expect(mainLines.filter((l) => l.includes("kb-beat.sh omp turn_end")).length).toBe(1);
  expect(mainLines.filter((l) => l.includes("kb-beat.sh omp end")).length).toBe(1);
  const mainInject = logLines(await stableRead(INJECT_CALLS));
  expect(mainInject.filter((l) => l.includes("kb-wake.sh")).length).toBeGreaterThanOrEqual(1);
  expect(mainInject.filter((l) => l.includes("kb-recall.sh")).length).toBeGreaterThanOrEqual(1);
});

test("turn_end is sent only on session_stop, never on an earlier per-turn event", async () => {
  // docs/live-sessions.md leans on this: a turn_end beat on ANY earlier event
  // would show "waiting on you" while the turn is still going on.
  await Bun.sleep(600); // let earlier fire-and-forget beats land BEFORE truncating
  writeFileSync(CALLS, "");
  const h = makePi();
  const names = [...h.keys()];
  // Guard against the loop below silently covering nothing.
  expect(names).toContain("session_stop");
  expect(names).toContain("before_agent_start");
  expect(names).toContain("tool_call");
  const evt: any = {
    type: "x",
    prompt: "x",
    toolName: "edit",
    reason: "needs approval",
    input: { path: "a.rs" },
    session_file: "",
  };
  for (const name of names) {
    if (name === "session_stop") continue;
    try {
      await h.get(name)(evt, mainCtx);
    } catch {}
  }
  const early = await calls();
  // Positive control: the loop did beat (start/prompt/blocked/...), so a zero
  // turn_end count is not a vacuous result of nothing running.
  expect(early.filter((l) => l.includes("kb-beat.sh omp")).length).toBeGreaterThanOrEqual(3);
  expect(early.filter((l) => l.includes("turn_end")).length).toBe(0);
  await h.get("session_stop")({ session_file: "" }, mainCtx);
  const all = await calls();
  expect(all.filter((l) => l.includes("kb-beat.sh omp turn_end")).length).toBe(1);
});

// ---- the distill nudge may ask for one more turn: that one ends the work ----
const nudgeCtx = (sid: string): any => ({
  ...mainCtx,
  sessionManager: { ...mainCtx.sessionManager, getSessionId: () => sid, getSessionFile: () => `${process.env.KB_TEST_CWD!}/${sid}.jsonl` },
});
const turnEnds = async () => (await calls()).filter((l) => l.includes("kb-beat.sh omp turn_end")).length;

test("a stop that goes on tells no turn_end; the stop after it does", async () => {
  await Bun.sleep(600); // let earlier fire-and-forget beats land BEFORE truncating
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = nudgeCtx("omp-nudge-1");
  writeFileSync(NUDGE, "distill this session\n");
  try {
    const first = await h.get("session_stop")({ session_file: "" }, c);
    expect(first.continue).toBe(true);
    expect(await turnEnds()).toBe(0);
    // The script decides: nothing to say, no extra turn.
    writeFileSync(NUDGE, "");
    expect(await h.get("session_stop")({ session_file: "" }, c)).toBeUndefined();
    expect(await turnEnds()).toBe(1);
    writeFileSync(NUDGE, "distill this session\n");
    // omp drops the continuation of an aborted stop, so nothing else tells the end.
    const signal = AbortSignal.abort();
    expect(await h.get("session_stop")({ session_file: "", signal }, nudgeCtx("omp-nudge-2"))).toBeUndefined();
    expect(await turnEnds()).toBe(2);
  } finally {
    writeFileSync(NUDGE, "");
  }
});

test("a prompt that comes while the nudge runs is not followed by the end of the turn before it", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = nudgeCtx("omp-nudge-3");
  rmSync(NUDGE);
  try {
    const stopping = h.get("session_stop")({ session_file: "" }, c);
    await h.get("before_agent_start")({ prompt: "and now this" }, c);
    writeFileSync(NUDGE, "");
    await stopping;
    expect((await calls()).filter((l) => l.includes("kb-beat.sh omp prompt")).length).toBe(1);
    expect(await turnEnds()).toBe(0);
    await h.get("session_stop")({ session_file: "" }, c);
    expect(await turnEnds()).toBe(1);
  } finally {
    writeFileSync(NUDGE, "");
  }
});

test("startPush does not spawn a slate watch for kind sub", async () => {
  writeFileSync(PUSH_CALLS, "");
  const pushMainCtx: any = {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind: "main", id: "m", name: "main", depth: 0 },
    sessionManager: { getSessionId: () => "omp-main-push", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
  };
  const pushSubCtx: any = {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind: "sub", id: "s", name: "explore", depth: 1, parentId: "m" },
    sessionManager: { getSessionId: () => "omp-sub-push", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
  };
  const h = makePi();
  await h.get("session_start")({}, pushSubCtx);
  await h.get("before_agent_start")({ prompt: "x" }, pushSubCtx);
  let lines = (await stableRead(PUSH_CALLS)).split("\n").filter((l) => l.startsWith("SPAWN "));
  expect(lines.filter((l) => l.includes("omp-sub-push")).length).toBe(0);
  // Positive control: the main agent gets exactly one watch child.
  await h.get("session_start")({}, pushMainCtx);
  await h.get("before_agent_start")({ prompt: "x" }, pushMainCtx);
  lines = (await stableRead(PUSH_CALLS)).split("\n").filter((l) => l.startsWith("SPAWN "));
  expect(lines.filter((l) => l.includes("slate watch") && l.includes("omp-main-push")).length).toBe(1);
});

// ---- a daemon that restarted hears again how the session stands ----
test("what a session says again: its last state, with its own time", () => {
  const ask = { message: "ask", tool_name: "ask" };
  let last = M.nextLastBeat(undefined, "start", 100);
  expect(last).toEqual({ event: "prompt", at: 100, extra: {} });
  last = M.nextLastBeat(last, "tool", 130);
  expect(last).toEqual({ event: "prompt", at: 130, extra: {} });
  // Another tool of the same call goes on while the question is open.
  last = M.nextLastBeat(last, "blocked", 140, ask);
  last = M.nextLastBeat(last, "tool", 150);
  expect(M.resendPayload(last)).toEqual({ ...ask, resent_event: "blocked", resent_at: 140 });
  last = M.nextLastBeat(last, "unblocked", 160);
  expect(last).toEqual({ event: "prompt", at: 160, extra: {} });
  last = M.nextLastBeat(last, "turn_end", 200, { background_agents: 2, background_known: true });
  expect(M.resendPayload(last)).toEqual({
    background_agents: 2, background_known: true, resent_event: "turn_end", resent_at: 200,
  });
  expect(M.nextLastBeat(last, "end", 210)).toBeUndefined();
  // Why a turn failed is not said again, and then its count is not to be trusted.
  const failed = M.nextLastBeat(last, "turn_end", 220, { background_known: true, kb_failed: { why: "limit" } });
  expect(M.resendPayload(failed)).toEqual({ resent_event: "turn_end", resent_at: 220 });
});

test("only a run that has not heard the last beat is told again", () => {
  const last = { event: "turn_end", at: 1_800_000_000, extra: {} };
  const earlier = "2027-01-15T07:00:00.5+00:00";
  const later = "2027-01-15T09:00:00.5+00:00";
  expect(M.runMissedBeat("", earlier, last)).toBe(false); // the one it was sent to
  expect(M.runMissedBeat("", later, last)).toBe(true); // it restarted before the first connect
  expect(M.runMissedBeat(earlier, earlier, last)).toBe(false); // the stream only broke
  expect(M.runMissedBeat(earlier, later, last)).toBe(true);
  expect(M.runMissedBeat(earlier, later, undefined)).toBe(false);
  expect(M.slateWatchRun(JSON.stringify({ daemon_run: earlier }))).toBe(earlier);
  expect(M.slateWatchRun('{"seq":4,"kind":"now"}')).toBe("");
  expect(M.slateWatchRun('{"daemon_run"')).toBe("");
});

test("a new daemon run hears the last state again; a subagent, a broken stream and an ended session say nothing", async () => {
  await Bun.sleep(600); // let earlier fire-and-forget beats land BEFORE truncating
  writeFileSync(CALLS, "");
  const lines = `${process.env.KB_TEST_CWD!}/watch-lines`;
  const say = (run: string) => writeFileSync(lines, JSON.stringify({ daemon_run: run }) + "\n", { flag: "a" });
  writeFileSync(lines, "");
  process.env.KB_WATCH_LINES = lines;
  process.env.KB_BEAT_RESEND_AGAIN_SECS = "2";
  // Only this test's sessions: those of earlier tests still have a watch child, which reads the same lines.
  const resends = async () =>
    (await calls()).filter((l) => l.includes("kb-beat.sh omp resend") && l.includes("omp-resend-"));
  const session = (sid: string, kind: string): any => ({
    ...mainCtx,
    agent: { ...mainCtx.agent, kind },
    sessionManager: { ...mainCtx.sessionManager, getSessionId: () => sid },
  });
  const h = makePi();
  const c = session("omp-resend-1", "main");
  try {
    say("2020-01-01T00:00:00+00:00");
    await h.get("session_start")({}, c);
    await h.get("before_agent_start")({ prompt: "x" }, c);
    await h.get("session_stop")({ session_file: "" }, c);
    const ended = Math.floor(Date.now() / 1000);
    await h.get("session_start")({}, session("omp-resend-sub", "sub"));
    await h.get("before_agent_start")({ prompt: "x" }, session("omp-resend-sub", "sub"));
    await Bun.sleep(1_500);
    expect((await resends()).length).toBe(0);
    say("2020-01-01T00:00:00+00:00"); // the same run, after a broken stream
    await Bun.sleep(500);
    expect((await resends()).length).toBe(0);

    say("2020-01-02T00:00:00+00:00");
    await Bun.sleep(3_500);
    const sent = (await resends()).map(payload);
    expect(sent.length).toBe(2); // at once, and once more for a daemon that was busy
    for (const p of sent) {
      expect(p.session_id).toBe("omp-resend-1");
      expect(p.resent_event).toBe("turn_end");
      // The time of the turn's end, not of the resend.
      expect(p.resent_at).toBeLessThanOrEqual(ended);
      expect(p.resent_at).toBeGreaterThan(ended - 10);
    }

    // Two questions, the newer one answered: the older one still waits.
    writeFileSync(CALLS, "");
    writeFileSync(process.env.KB_BEAT_AT_LOG!, "");
    await h.get("tool_approval_requested")(apprReq("old"), c);
    await h.get("tool_call")(askEvt("new"), c);
    await h.get("tool_result")(askRes("new"), c);
    await Bun.sleep(500);
    const asked = readFileSync(process.env.KB_BEAT_AT_LOG!, "utf8").split("\n").find((l) => l.startsWith("omp blocked "))!.split(" ")[2];
    say("2020-01-02T12:00:00+00:00");
    await Bun.sleep(3_500);
    const again = (await resends()).map(payload);
    expect(again.length).toBe(2);
    for (const p of again) {
      expect([p.resent_event, p.kb_call, p.tool_name]).toEqual(["blocked", "approval:old", "bash"]);
      expect(p.resent_at).toBe(Math.floor(Number(asked) / 1000));
    }
    expect(readFileSync(process.env.KB_BEAT_AT_LOG!, "utf8")).toContain(`omp resend ${asked}`);

    await h.get("session_shutdown")({}, c);
    say("2020-01-03T00:00:00+00:00");
    await Bun.sleep(1_000);
    expect((await resends()).length).toBe(2);
  } finally {
    delete process.env.KB_WATCH_LINES;
    delete process.env.KB_BEAT_RESEND_AGAIN_SECS;
  }
});

test("the watch child is not given up over many restarts of the daemon, only over 20 of its own", async () => {
  const count = (sid: string) =>
    readFileSync(PUSH_CALLS, "utf8").split("\n").filter((l) => l.includes("slate watch") && l.includes(sid)).length;
  const session = (sid: string): any => ({
    ...mainCtx,
    sessionManager: { ...mainCtx.sessionManager, getSessionId: () => sid },
  });
  const real = globalThis.setTimeout;
  // The backoff is 5 to 60 s; nothing else that is this long matters here.
  (globalThis as any).setTimeout = (f: any, ms?: number, ...a: any[]) => real(f, (ms ?? 0) >= 5_000 ? 5 : ms, ...a);
  const until = async (ok: () => boolean) => {
    for (let i = 0; i < 200 && !ok(); i++) await Bun.sleep(50);
  };
  const h = makePi();
  try {
    process.env.KB_WATCH_DIES = "1";
    await h.get("session_start")({}, session("omp-many-runs"));
    await until(() => count("omp-many-runs") > 25);
    expect(count("omp-many-runs")).toBeGreaterThan(25);
    await h.get("session_shutdown")({}, session("omp-many-runs"));
    // Without a daemon it never says a run.
    delete process.env.KB_WATCH_DIES;
    await h.get("session_start")({}, session("omp-no-daemon"));
    await until(() => count("omp-no-daemon") >= 21);
    await Bun.sleep(500);
    expect(count("omp-no-daemon")).toBe(21);
  } finally {
    globalThis.setTimeout = real;
    delete process.env.KB_WATCH_DIES;
    await h.get("session_shutdown")({}, session("omp-no-daemon"));
    await Bun.sleep(600); // its last beat is not of the next test
  }
});

test("advisor tool_call on the main session does not beat", async () => {
  writeFileSync(CALLS, "");
  const advisorCtx: any = {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind: "sub", id: "advisor", name: "advisor", depth: 0 },
    sessionManager: { getSessionId: () => "omp-main-1", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
  };
  const h = makePi();
  await h.get("tool_call")({ type: "tool_call", toolName: "edit", input: { path: "a.rs" } }, advisorCtx);
  const lines = await calls();
  expect(lines.filter((l) => l.includes("kb-beat-throttle.sh")).length).toBe(0);
});

test("a sub still captures", async () => {
  writeFileSync(CAPTURE_CALLS, "");
  const subFileCtx: any = {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind: "sub", id: "s", name: "explore", depth: 1, parentId: "m" },
    sessionManager: { getSessionId: () => "omp-sub-1", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "/tmp/sub.jsonl" },
  };
  const h = makePi();
  await h.get("session_shutdown")({}, subFileCtx);
  const lines = logLines(await stableRead(CAPTURE_CALLS));
  expect(lines.length).toBe(1);
});

test("no ctx.agent counts as main", async () => {
  delete process.env.KB_SESSION_ID;
  delete process.env.KB_HARNESS;
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("session_start")({}, ctx);
  expect(process.env.KB_SESSION_ID).toBe(SID);
  expect(process.env.KB_HARNESS).toBe("omp");
  const lines = await calls();
  expect(lines.filter((l) => l.includes("kb-beat.sh omp start")).length).toBe(1);
});

test("the kb-code omp twins only publish identity for the main agent", async () => {
  const codeOmp: any = await import(process.env.KB_CODE_OMP_TS!);
  const codeAnn: any = await import(process.env.KB_CODE_ANN_TS!);
  function makeToolPi() {
    const handlers = new Map<string, any>();
    return { handlers, pi: { on: (e: string, h: any) => handlers.set(e, h) } };
  }
  const sub: any = { cwd: process.env.KB_TEST_CWD!, agent: { kind: "sub", id: "s", name: "explore", depth: 1, parentId: "m" }, sessionManager: { getSessionId: () => "omp-sub-9" } };
  const main: any = { cwd: process.env.KB_TEST_CWD!, agent: { kind: "main", id: "m", name: "main", depth: 0 }, sessionManager: { getSessionId: () => "omp-main-9" } };
  const evt: any = { toolName: "edit", isError: false, input: { path: "a.rs" }, content: [] };
  for (const [mod, label, sentinel, marker] of [[codeOmp, "kb-code-omp", "SENTINEL-PROVENANCE-BLOCK", "[kb-code provenance]"], [codeAnn, "kb-code-annotations", "SENTINEL-OPERATOR-FLAG-BLOCK", "[kb-code flags]"]] as const) {
    delete process.env.KB_SESSION_ID;
    const t1 = makeToolPi();
    mod.default(t1.pi);
    const subRes = await t1.handlers.get("tool_result")(evt, sub);
    expect(process.env.KB_SESSION_ID).toBeUndefined();
    expect(subRes).not.toBeUndefined();
    expect(JSON.stringify(subRes)).toContain(marker);
    expect(JSON.stringify(subRes)).toContain(sentinel);
    const t2 = makeToolPi();
    mod.default(t2.pi);
    const mainRes = await t2.handlers.get("tool_result")(evt, main);
    expect(process.env.KB_SESSION_ID).toBe("omp-main-9");
    expect(JSON.stringify(mainRes)).toContain(marker);
    expect(JSON.stringify(mainRes)).toContain(sentinel);
  }
});

test("omp_beat_ppid_is_the_host_process_pid", async () => {
  const PPID_LOG = process.env.KB_BEAT_PPID_LOG!;
  const prev = process.env.KB_TERM_ID;
  process.env.KB_TERM_ID = "t13a";
  try {
    writeFileSync(PPID_LOG, "");
    const h = makePi();
    await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "needs approval" }, ctx);
    await Bun.sleep(600); // matches the existing 600 ms fire-and-forget wait
    const text = readFileSync(PPID_LOG, "utf8");
    const lines = text.split("\n").filter((l) => l.startsWith("PPID="));
    expect(lines.length).toBeGreaterThanOrEqual(1);
    // EVERY beat line, not just the last: an earlier beat with a wrong
    // PPID must fail (asserting only the tail would let it pass silently).
    for (const line of lines) {
      const m = line.match(/^PPID=(\d+) TERM=(.*)$/);
      expect(m![1]).toBe(String(process.pid));
      expect(m![2]).toBe("t13a");
    }
  } finally {
    if (prev === undefined) delete process.env.KB_TERM_ID;
    else process.env.KB_TERM_ID = prev;
  }
});
// ---- CONVLIVE: mid-turn live capture (KB_CAPTURE_LIVE) ----
function liveCtx(sid: string, kind: string = "main"): any {
  return {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind, id: "x", name: "n", depth: kind === "sub" ? 1 : 0 },
    sessionManager: { getSessionId: () => sid, getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "/tmp/live-" + sid + ".jsonl" },
  };
}
async function captureCount(settleMs = 700): Promise<number> {
  await Bun.sleep(settleMs); // fire-and-forget stub; a negative needs a settle window
  return logLines(readFileSync(CAPTURE_CALLS, "utf8")).length;
}
async function withEnv(env: Record<string, string | undefined>, fn: () => Promise<void>) {
  const prev: Record<string, string | undefined> = {};
  for (const k of Object.keys(env)) {
    prev[k] = process.env[k];
    if (env[k] === undefined) delete process.env[k];
    else process.env[k] = env[k];
  }
  try {
    await fn();
  } finally {
    for (const k of Object.keys(prev)) {
      if (prev[k] === undefined) delete process.env[k];
      else process.env[k] = prev[k];
    }
  }
}
const toolEvt: any = { type: "tool_call", toolName: "edit", input: { path: "a.rs" } };
const apprEvt: any = { type: "tool_approval_requested", toolName: "bash", reason: "needs approval" };

test("shouldLiveCapture: first fires, interval gates a throttled fire, debounce gates a blocked fire", () => {
  expect(M.shouldLiveCapture(undefined, 1000, 240000, false, 20000)).toBe(true);
  expect(M.shouldLiveCapture(1000, 2000, 240000, false, 20000)).toBe(false);
  expect(M.shouldLiveCapture(1000, 241000, 240000, false, 20000)).toBe(true);
  expect(M.shouldLiveCapture(1000, 2000, 240000, true, 20000)).toBe(false);
  expect(M.shouldLiveCapture(1000, 21000, 240000, true, 20000)).toBe(true);
});

test("live capture on: the first tool_call captures, a second inside the interval does not", async () => {
  await withEnv({ KB_CAPTURE_LIVE: "1", KB_CAPTURE_MIN_INTERVAL_SECS: "3600" }, async () => {
    await Bun.sleep(600);
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-a");
    await h.get("tool_call")(toolEvt, c);
    await h.get("tool_call")(toolEvt, c);
    expect(await captureCount()).toBe(1);
  });
});

test("live capture on: interval env respected (0 captures every tool_call)", async () => {
  await withEnv({ KB_CAPTURE_LIVE: "yes", KB_CAPTURE_MIN_INTERVAL_SECS: "0" }, async () => {
    await Bun.sleep(600);
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-b");
    await h.get("tool_call")(toolEvt, c);
    await h.get("tool_call")(toolEvt, c);
    expect(await captureCount()).toBe(2);
  });
});

test("live capture on: an approval bypasses the interval, debounced by default", async () => {
  await withEnv({ KB_CAPTURE_LIVE: "1", KB_CAPTURE_MIN_INTERVAL_SECS: "3600", KB_CAPTURE_BLOCKED_DEBOUNCE_SECS: undefined }, async () => {
    await Bun.sleep(600);
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-c");
    await h.get("tool_call")(toolEvt, c); // 1
    await h.get("tool_approval_requested")(apprEvt, c); // inside the 20 s debounce: none
    expect(await captureCount()).toBe(1);
  });
  await withEnv({ KB_CAPTURE_LIVE: "1", KB_CAPTURE_MIN_INTERVAL_SECS: "3600", KB_CAPTURE_BLOCKED_DEBOUNCE_SECS: "0" }, async () => {
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-d");
    await h.get("tool_call")(toolEvt, c); // 1
    await h.get("tool_approval_requested")(apprEvt, c); // debounce 0: bypasses the hour interval
    await h.get("tool_approval_requested")(apprEvt, c); // debounce 0 again
    expect(await captureCount()).toBe(3);
  });
});

test("live capture off: no extra capture on tool_call or approval", async () => {
  await withEnv({ KB_CAPTURE_LIVE: undefined, KB_CAPTURE_MIN_INTERVAL_SECS: "0", KB_CAPTURE_BLOCKED_DEBOUNCE_SECS: "0" }, async () => {
    await Bun.sleep(600);
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-e");
    await h.get("tool_call")(toolEvt, c);
    await h.get("tool_approval_requested")(apprEvt, c);
    expect(await captureCount()).toBe(0);
  });
});

test("live capture on: a sub-session never captures mid-turn", async () => {
  await withEnv({ KB_CAPTURE_LIVE: "1", KB_CAPTURE_MIN_INTERVAL_SECS: "0", KB_CAPTURE_BLOCKED_DEBOUNCE_SECS: "0" }, async () => {
    await Bun.sleep(600);
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-f", "sub");
    await h.get("tool_call")(toolEvt, c);
    await h.get("tool_approval_requested")(apprEvt, c);
    expect(await captureCount()).toBe(0);
  });
});

test("live capture clock is cleared on shutdown (next tool_call fires again)", async () => {
  await withEnv({ KB_CAPTURE_LIVE: "1", KB_CAPTURE_MIN_INTERVAL_SECS: "3600" }, async () => {
    await Bun.sleep(600);
    writeFileSync(CAPTURE_CALLS, "");
    const h = makePi();
    const c = liveCtx("live-g");
    await h.get("tool_call")(toolEvt, c); // 1
    await h.get("session_shutdown")({}, c); // 2 (final capture) and clears the clock
    await h.get("tool_call")(toolEvt, c); // 3
    expect(await captureCount()).toBe(3);
  });
});
// ---- STATHOOK: the typed `status` beat ------------------------------------
function modelCtx(sid: string, extra: Record<string, unknown> = {}, kind = "main"): any {
  return {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind, id: "m", name: kind, depth: kind === "main" ? 0 : 1 },
    model: { id: "synthetic-model-1" },
    sessionManager: { getSessionId: () => sid, getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
    ...extra,
  };
}
async function statusLines(sid: string): Promise<any[]> {
  return (await calls())
    .filter((l) => l.includes("kb-beat.sh omp status"))
    .map(payload)
    .filter((p) => p.session_id === sid);
}

test("statusDecision: first send, floor, change, refresh, empty", () => {
  const a = { model: "m" };
  const b = { model: "m", context_pct: 5 };
  expect(M.statusDecision(undefined, a, undefined, 1000, 5000, 120000)).toBe(true);
  expect(M.statusDecision(a, {}, 0, 999999, 5000, 120000)).toBe(false);
  expect(M.statusDecision(a, b, 0, 4999, 5000, 120000)).toBe(false); // held by the floor
  expect(M.statusDecision(a, b, 0, 5000, 5000, 120000)).toBe(true); // changed past the floor
  expect(M.statusDecision(a, { ...a }, 0, 60000, 5000, 120000)).toBe(false); // unchanged
  expect(M.statusDecision(a, { ...a }, 0, 120000, 5000, 120000)).toBe(true); // refresh
});

test("contextPct accepts a number or {percent} in 0..100 and nothing else", () => {
  expect(M.contextPct(41.6)).toBe(42);
  expect(M.contextPct({ percent: 7 })).toBe(7);
  expect(M.contextPct({ tokens: 100, contextWindow: 1000, percent: 10 })).toBe(10);
  // unknown window: omp reports percent 0, which is no reading
  for (const bad of [{ tokens: 5, contextWindow: 0, percent: 0 }, { contextWindow: "x", percent: 3 }]) {
    expect(M.contextPct(bad)).toBeUndefined();
  }
  for (const bad of [undefined, null, "9", -1, 101, NaN, {}, { percent: "3" }]) {
    expect(M.contextPct(bad)).toBeUndefined();
  }
});

test("session_stop emits one omp status with the model; a sub emits none", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("session_stop")({ session_file: "" }, modelCtx("omp-stat-1"));
  await h.get("session_stop")({ session_file: "" }, modelCtx("omp-stat-sub", {}, "sub"));
  const own = await statusLines("omp-stat-1");
  expect(own.length).toBe(1);
  expect(own[0].status.model).toBe("synthetic-model-1");
  // A model that does not say who serves it names nobody.
  expect("provider" in own[0].status).toBe(false);
  await h.get("session_stop")({ session_file: "" }, modelCtx("omp-stat-2", { model: { id: "m", provider: "openai-codex" } }));
  expect((await statusLines("omp-stat-2"))[0].status.provider).toBe("openai-codex");
  expect("context_pct" in own[0].status).toBe(false);
  expect((await statusLines("omp-stat-sub")).length).toBe(0);
});

test("context probe: present is sent, throwing and absent are omitted", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("session_stop")({ session_file: "" }, modelCtx("omp-ctx-1", { getContextUsage: () => ({ percent: 33.2 }) }));
  await h.get("session_stop")({ session_file: "" }, modelCtx("omp-ctx-2", { getContextUsage: () => { throw new Error("boom"); } }));
  await h.get("session_stop")({ session_file: "" }, modelCtx("omp-ctx-3", { getContextUsage: () => "junk" }));
  expect((await statusLines("omp-ctx-1"))[0].status.context_pct).toBe(33);
  const two = await statusLines("omp-ctx-2");
  expect(two.length).toBe(1);
  expect("context_pct" in two[0].status).toBe(false);
  expect("context_pct" in (await statusLines("omp-ctx-3"))[0].status).toBe(false);
});

test("tool_call status beats are throttled per session", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  process.env.KB_STATUS_MIN_INTERVAL_SECS = "3600";
  try {
    const h = makePi();
    const c = modelCtx("omp-thr-1");
    for (let i = 0; i < 4; i++) await h.get("tool_call")({ type: "tool_call", toolName: "read", input: {} }, c);
    expect((await statusLines("omp-thr-1")).length).toBe(1);
  } finally {
    delete process.env.KB_STATUS_MIN_INTERVAL_SECS;
  }
});

test("status inside the floor spawns no git; past it exactly one (SRVMIN)", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const GIT = process.env.KB_GIT_CALLS!;
  const gitN = () => readFileSync(GIT, "utf8").split("\n").filter((l) => l.startsWith("GIT")).length;
  process.env.KB_STATUS_MIN_INTERVAL_SECS = "1";
  try {
    const h = makePi();
    const c = modelCtx("omp-floor-1");
    const evt = { type: "tool_call", toolName: "read", input: {} };
    writeFileSync(GIT, "");
    await h.get("tool_call")(evt, c);
    await Bun.sleep(400);
    expect(gitN()).toBe(1);
    for (let i = 0; i < 4; i++) await h.get("tool_call")(evt, c);
    await Bun.sleep(200);
    expect(gitN()).toBe(1); // inside the floor: no probe
    await Bun.sleep(1100);
    await h.get("tool_call")(evt, c);
    await Bun.sleep(400);
    expect(gitN()).toBe(2); // past the floor: exactly one more
  } finally {
    delete process.env.KB_STATUS_MIN_INTERVAL_SECS;
  }
});

/** Runs `fn` with a clock the test moves; the real one is restored after. */
async function withClock(fn: (advance: (secs: number) => void) => Promise<void>) {
  const real = Date.now;
  let ahead = 0;
  Date.now = () => real() + ahead;
  try {
    await fn((secs) => { ahead += secs * 1000; });
  } finally {
    Date.now = real;
  }
}

test("an unchanged status runs git once per floor, not once per tool call", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const GIT = process.env.KB_GIT_CALLS!;
  const gitN = () => readFileSync(GIT, "utf8").split("\n").filter((l) => l.startsWith("GIT")).length;
  const evt = { type: "tool_call", toolName: "read", input: {} };
  await withClock(async (advance) => {
    const h = makePi();
    const c = modelCtx("omp-unchanged-1");
    const step = async () => {
      await h.get("tool_call")(evt, c);
      await Bun.sleep(400); // the build is fire-and-forget: let its git answer
    };
    writeFileSync(GIT, "");
    await step(); // first: sent
    expect(gitN()).toBe(1);
    advance(6); // past the 5 s floor of the send: checked, nothing changed
    await step();
    expect(gitN()).toBe(2);
    advance(2); // past the floor of the send, inside the floor of the check
    await step();
    expect(gitN()).toBe(2);
    c.model = { id: "synthetic-model-2" };
    advance(4); // a real change waits for the floor of the last check at most
    await step();
    expect(gitN()).toBe(3);
  });
  const sent = await statusLines("omp-unchanged-1");
  expect(sent.map((p) => p.status.model)).toEqual(["synthetic-model-1", "synthetic-model-2"]);
});

// ---- the tool-beat scripts start only when they may have something to send ---
const toolCall = (toolName: string, path?: string): any => ({
  type: "tool_call", toolName, input: path === undefined ? {} : { path },
});
/** [heartbeat scripts, tool-start scripts] started so far for `sid`. */
async function spawned(sid: string): Promise<[number, number]> {
  const own = (await calls()).filter((l) => payload(l).session_id === sid);
  return [
    own.filter((l) => l.includes("kb-beat-throttle.sh omp")).length,
    own.filter((l) => l.includes("kb-beat-pretool.sh omp")).length,
  ];
}

test("a repeated tool starts no beat script; a new name, an edit and a write do", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = modelCtx("omp-quiet-1");
  for (let i = 0; i < 5; i++) await h.get("tool_call")(toolCall("read", "a.rs"), c);
  expect(await spawned("omp-quiet-1")).toEqual([1, 1]);
  await h.get("tool_call")(toolCall("bash"), c);
  expect(await spawned("omp-quiet-1")).toEqual([1, 2]);
  // Every edit reports its own file, also under a name already sent.
  await h.get("tool_call")(toolCall("edit", "a.rs"), c);
  await h.get("tool_call")(toolCall("edit", "b.rs"), c);
  await h.get("tool_call")(toolCall("write", "c.rs"), c);
  expect(await spawned("omp-quiet-1")).toEqual([4, 4]);
  const paths = (await calls())
    .filter((l) => l.includes("kb-beat-throttle.sh omp"))
    .map((l) => payload(l).tool_input?.path)
    .sort();
  expect(paths).toEqual(["a.rs", "a.rs", "b.rs", "c.rs"]);
});

test("KB_BEAT_PATHS=0 makes an edit an ordinary, throttled call", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  await withEnv({ KB_BEAT_PATHS: "0" }, async () => {
    const h = makePi();
    const c = modelCtx("omp-quiet-nopaths");
    for (let i = 0; i < 3; i++) await h.get("tool_call")(toolCall("edit", "a.rs"), c);
    expect(await spawned("omp-quiet-nopaths")).toEqual([1, 1]);
  });
});

test("the same tool beats again after 180 s, and per session", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  await withClock(async (advance) => {
    const h = makePi();
    const c = modelCtx("omp-quiet-2");
    await h.get("tool_call")(toolCall("bash"), c);
    expect(await spawned("omp-quiet-2")).toEqual([1, 1]);
    advance(150);
    await h.get("tool_call")(toolCall("bash"), c);
    expect(await spawned("omp-quiet-2")).toEqual([1, 1]);
    await h.get("tool_call")(toolCall("bash"), modelCtx("omp-quiet-3"));
    expect(await spawned("omp-quiet-3")).toEqual([1, 1]);
    advance(31);
    await h.get("tool_call")(toolCall("bash"), c);
    expect(await spawned("omp-quiet-2")).toEqual([2, 2]);
  });
});

test("session_shutdown forgets the last tool; a script that failed is started again", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = modelCtx("omp-quiet-4");
  await h.get("tool_call")(toolCall("bash"), c);
  await h.get("session_shutdown")({}, c);
  await h.get("tool_call")(toolCall("bash"), c);
  expect(await spawned("omp-quiet-4")).toEqual([2, 2]);
  await withEnv({ KB_STUB_RC: "1" }, async () => {
    const f = modelCtx("omp-quiet-5");
    await h.get("tool_call")(toolCall("bash"), f);
    expect(await spawned("omp-quiet-5")).toEqual([1, 1]);
    await h.get("tool_call")(toolCall("bash"), f);
    expect(await spawned("omp-quiet-5")).toEqual([2, 2]);
  });
});

// ---- OMP-HOOK-A: tool-start beat, final-answer line, blocked tool name -------

test("tool_call also runs the pretool beat with exactly four keys, never tool_input", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("tool_call")({ type: "tool_call", toolName: "bash", input: { path: "src/secret-path.rs", command: "SECRET-CMD" } }, mainCtx);
  const lines = (await calls()).filter((l) => l.includes("kb-beat-pretool.sh omp"));
  expect(lines.length).toBe(1);
  const p = payload(lines[0]);
  expect(Object.keys(p).sort()).toEqual(["cwd", "model", "session_id", "tool_name"]);
  expect(p.tool_name).toBe("bash");
  expect(p.session_id).toBe("omp-main-1");
  expect(lines[0]).not.toContain("SECRET");
  expect(lines[0]).not.toContain("secret-path");
});

test("the pretool beat is not sent for a subagent or an empty tool name", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("tool_call")({ type: "tool_call", toolName: "bash", input: {} }, subCtx);
  await h.get("tool_call")({ type: "tool_call", toolName: "", input: {} }, mainCtx);
  await h.get("tool_call")({ type: "tool_call", input: {} }, mainCtx);
  expect((await calls()).filter((l) => l.includes("kb-beat-pretool.sh")).length).toBe(0);
});

const AGENT_MSG: any = {
  role: "assistant",
  content: [
    { type: "thinking", thinking: "THINK-MARK private reasoning" },
    { type: "text", text: "A".repeat(150) },
    { type: "toolCall", id: "t1", name: "bash", arguments: { command: "TOOL-MARK" } },
    { type: "text", text: "B".repeat(150) },
  ],
};

async function turnEndPayload(sid: string, evt: any): Promise<any> {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c: any = {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind: "main", id: "m", name: "main", depth: 0 },
    sessionManager: { getSessionId: () => sid, getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
    getAsyncJobSnapshot: () => ({ running: [], recent: [], delivery: {} }),
  };
  await h.get("session_stop")({ session_file: "", ...evt }, c);
  const l = (await calls()).filter((x) => x.includes("kb-beat.sh omp turn_end"));
  expect(l.length).toBe(1);
  return payload(l[0]);
}

test("session_stop sends the first 240 chars of the TEXT blocks only", async () => {
  const p = await turnEndPayload("omp-ans-1", { last_assistant_message: AGENT_MSG });
  expect(typeof p.last_assistant_message).toBe("string");
  expect(p.last_assistant_message.length).toBe(240);
  expect(p.last_assistant_message.startsWith("A".repeat(150))).toBe(true);
  expect(p.last_assistant_message).not.toContain("THINK-MARK");
  expect(p.last_assistant_message).not.toContain("TOOL-MARK");
});

test("a bare-string last_assistant_message is accepted", async () => {
  const p = await turnEndPayload("omp-ans-2", { last_assistant_message: "  plain answer  " });
  expect(p.last_assistant_message).toBe("plain answer");
});

test("a thinking-only message and a missing message send no key", async () => {
  const p = await turnEndPayload("omp-ans-3", { last_assistant_message: { role: "assistant", content: [{ type: "thinking", thinking: "THINK-MARK" }] } });
  expect("last_assistant_message" in p).toBe(false);
  const q = await turnEndPayload("omp-ans-4", {});
  expect("last_assistant_message" in q).toBe(false);
});

test("KB_BEAT_CONTENT=0 sends no answer key", async () => {
  process.env.KB_BEAT_CONTENT = "0";
  try {
    const p = await turnEndPayload("omp-ans-5", { last_assistant_message: AGENT_MSG });
    expect("last_assistant_message" in p).toBe(false);
  } finally {
    delete process.env.KB_BEAT_CONTENT;
  }
});

// ---- a turn that ended in an error ----
const FAIL_NOW_MS = 1_800_000_000_000;
const inSecs = (secs: number) => FAIL_NOW_MS / 1000 + secs;
const errored = (errorMessage?: unknown): any => ({ role: "assistant", content: [], stopReason: "error", errorMessage });
const FAILURES: [string, Record<string, unknown>][] = [
  // a plan or rate limit
  [
    '429 {"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed your account\'s rate limit. Please try again later."},"request_id":"REQ"} retry-after-ms=316695000',
    { why: "limit", until: inSecs(316_695) },
  ],
  ["429 Rate limit exceeded: free-models-per-min.  retry-after-ms=56211", { why: "limit", until: inSecs(57) }],
  ["429 Provider returned error", { why: "limit" }],
  ["rate_limit_exceeded: Provider returned error", { why: "limit" }],
  ["Codex error event: The usage limit has been reached (code=usage_limit_reached)", { why: "limit" }],
  ["Retry budget exhausted after 10 retries: 429 Provider returned error", { why: "limit" }],
  ["Retry budget exhausted after 1 retry: 429 Provider returned error", { why: "limit" }],
  ["You have hit your ChatGPT usage limit (pro plan). Try again in ~158 min.", { why: "limit", until: inSecs(158 * 60) }],
  ["Please try again in 1h6m0.5s.", { why: "limit", until: inSecs(3_961) }],
  ["429 Too Many Requests retry-after: 30", { why: "limit", until: inSecs(30) }],
  // an outage or a broken connection
  ["OpenAI responses stream timed out while waiting for the first event", { why: "server" }],
  ["server_error: Upstream error from Nvidia: Service temporarily overloaded", { why: "server" }],
  ["Upstream error from Nvidia: Service temporarily overloaded (server_error)", { why: "server" }],
  ["server_error: JSON error injected into SSE stream", { why: "server" }],
  ["server_error: Provider returned an empty response", { why: "server" }],
  ["server_error: Upstream idle timeout exceeded", { why: "server" }],
  ["502 Provider returned error ERROR", { why: "server" }],
  ["Error Code unknown: Service temporarily unavailable.", { why: "server" }],
  ["Retry budget exhausted after 10 retries: server_error: JSON error injected into SSE stream", { why: "server" }],
  ["The socket connection was closed unexpectedly. For more information, pass `verbose: true`", { why: "server" }],
  ["529 Overloaded retry-after-ms=20000", { why: "server", until: inSecs(20) }],
  // trying again does not help
  ['403 {"type":"error","error":{"type":"permission_error","message":"Not allowed"}}', { why: "other" }],
  ["401 unauthorized", { why: "other" }],
  ["404 stealth/space-bunny-alpha is no longer available. Try another model.", { why: "other" }],
  ["404 Provider returned error", { why: "other" }],
  ["No API key for provider: anthropic", { why: "other" }],
  ["403 You have run out of credits or need a Grok subscription. Add credits to go on.", { why: "other" }],
  ["You have run out of credits. The usage limit is reached.", { why: "other" }],
  ["402 Payment required: usage limit reached, try again in 5 min", { why: "other" }],
  ["Thinking loop detected: the model repeated near-identical content (3 times). Treating as a stream stall and retrying.", { why: "other" }],
  ["something nobody has seen before", { why: "other" }],
  // the status decides, whatever the words say
  ["429 upstream server_error, overloaded", { why: "limit" }],
  ["503 rate limit service unavailable", { why: "server" }],
  ["403 rate limit", { why: "other" }],
  // no usable time: over already, too far away, a date, a clock time
  ["429 slow down retry-after-ms=0", { why: "limit" }],
  ["429 slow down retry-after-ms=691200000", { why: "limit", until: inSecs(691_200) }],
  ["429 slow down retry-after-ms=691200001", { why: "limit" }],
  ["429 slow down retry-after: 2027-01-16T10:00:00Z", { why: "limit" }],
  ["429 usage limit reached, resets 5pm", { why: "limit" }],
];

test("turnFailure: the kind of every known error, and its end when the error names it", () => {
  for (const [text, want] of FAILURES) {
    expect({ text, got: M.turnFailure(errored(text), FAIL_NOW_MS) }).toStrictEqual({ text, got: want });
  }
  expect(M.turnFailure(errored(), FAIL_NOW_MS)).toStrictEqual({ why: "other" });
  expect(M.turnFailure(errored({ status: 429 }), FAIL_NOW_MS)).toStrictEqual({ why: "other" });
});

test("turnFailure: a normal end, an interrupted turn and a missing message are no failure", () => {
  for (const stopReason of ["stop", "length", "toolUse", "aborted", undefined]) {
    expect(M.turnFailure({ ...errored("429 rate limit"), stopReason }, FAIL_NOW_MS)).toBeNull();
  }
  for (const msg of [undefined, null, "429 rate limit", 42]) expect(M.turnFailure(msg, FAIL_NOW_MS)).toBeNull();
});

test("a failed turn's end carries the kind and the time, never the error text", async () => {
  const before = Math.floor(Date.now() / 1000);
  const p = await turnEndPayload("omp-fail-1", {
    last_assistant_message: { ...errored("429 ERROR-MARK rate limit retry-after-ms=3600000"), content: [{ type: "text", text: "Half an answer." }] },
  });
  const after = Math.ceil(Date.now() / 1000);
  expect(Object.keys(p.kb_failed).sort()).toEqual(["until", "why"]);
  expect(p.kb_failed.why).toBe("limit");
  expect(p.kb_failed.until).toBeGreaterThanOrEqual(before + 3600);
  expect(p.kb_failed.until).toBeLessThanOrEqual(after + 3600);
  expect(p.last_assistant_message).toBe("Half an answer.");
  expect(readFileSync(CALLS, "utf8")).not.toContain("ERROR-MARK");
});

test("a normal and an interrupted end send the keys they always did", async () => {
  const content = [{ type: "text", text: "Done." }];
  for (const [sid, msg] of [
    ["omp-fail-2", { role: "assistant", content, stopReason: "stop" }],
    ["omp-fail-3", { role: "assistant", content, stopReason: "aborted", errorMessage: "429 rate limit" }],
  ] as [string, any][]) {
    const p = await turnEndPayload(sid, { last_assistant_message: msg });
    expect(Object.keys(p)).toEqual(["session_id", "cwd", "model", "last_assistant_message", "background_known"]);
  }
});

test("a failed turn is not continued by the nudge; the next good end still is", async () => {
  await Bun.sleep(600); // let earlier fire-and-forget beats land BEFORE truncating
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = nudgeCtx("omp-nudge-4");
  writeFileSync(NUDGE, "distill this session\n");
  try {
    const broken = { session_file: "", last_assistant_message: errored("502 Provider returned error") };
    expect(await h.get("session_stop")(broken, c)).toBeUndefined();
    expect(await turnEnds()).toBe(1);
    const next = await h.get("session_stop")({ session_file: "" }, c);
    expect(next.continue).toBe(true);
    expect(await turnEnds()).toBe(1);
  } finally {
    writeFileSync(NUDGE, "");
  }
});

test("reminders 21 hours apart give a turn each; an aborted, failed or subagent stop gives none", async () => {
  const dir = process.env.KB_NUDGE_DIR!;
  const file = `${dir}/keep.jsonl`;
  const commit = JSON.stringify({ type: "message", message: { role: "assistant", content: [{ type: "toolCall", id: "c", name: "bash", arguments: { command: "git commit -m x" } }] } }) + "\n";
  const sid = "omp-keep-1";
  const state = `${dir}/cache/kb/distill-keep-omp-${sid}`;
  const at = (hours: number) => writeFileSync(state, `${Math.floor(Date.now() / 1000) - hours * 3600} 1 1\n`);
  const c: any = { ...mainCtx, sessionManager: { ...mainCtx.sessionManager, getSessionId: () => sid, getSessionFile: () => file } };
  const sub: any = { ...subCtx, sessionManager: { ...subCtx.sessionManager, getSessionFile: () => file } };
  writeFileSync(file, commit);
  writeFileSync(`${dir}/real`, "");
  const h = makePi();
  const stop = (evt: any = {}, on: any = c) => h.get("session_stop")({ session_file: "", ...evt }, on);
  try {
    // None of these may use the reminder up.
    expect(await stop({ signal: AbortSignal.abort() })).toBeUndefined();
    expect(await stop({ last_assistant_message: { role: "assistant", content: [], stopReason: "aborted" } })).toBeUndefined();
    expect(await stop({ last_assistant_message: errored("502 Provider returned error") })).toBeUndefined();
    expect(await stop({}, sub)).toBeUndefined();
    const first = await stop();
    expect(first.continue).toBe(true);
    expect(first.additionalContext).toContain("commits were made since the last saved memory");
    expect(first.additionalContext.length).toBeLessThanOrEqual(400);
    expect(first.additionalContext).not.toMatch(/stop/i);
    expect(await stop()).toBeUndefined();
    at(21);
    expect((await stop()).continue).toBe(true);
    expect(await stop()).toBeUndefined();
  } finally {
    rmSync(`${dir}/real`);
  }
});

test("assistantText edge cases", () => {
  expect(M.assistantText("  hi ")).toBe("hi");
  expect(M.assistantText({ content: "  hi " })).toBe("hi");
  expect(M.assistantText(null)).toBe("");
  expect(M.assistantText(undefined)).toBe("");
  expect(M.assistantText(42)).toBe("");
  expect(M.assistantText({ content: 7 })).toBe("");
  expect(M.assistantText({ content: { type: "text", text: "x" } })).toBe("");
  expect(M.assistantText({ content: [{ type: "text", text: 5 }, null, "x", { type: "image", text: "no" }] })).toBe("");
  expect(M.assistantText({ content: [{ type: "text", text: "a" }, { type: "thinking", text: "no" }, { type: "text", text: "b" }] })).toBe("a\nb");
});

test("tool_approval_requested sends tool_name and a message capped at 120", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "R".repeat(150) }, mainCtx);
  const l = (await calls()).filter((x) => x.includes("kb-beat.sh omp blocked"));
  expect(l.length).toBe(1);
  const p = payload(l[0]);
  expect(p.tool_name).toBe("bash");
  expect(p.message.length).toBe(120);
  expect(p.message.startsWith("bash: RRR")).toBe(true);
});

test("approval handlers beat nothing for a subagent", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "x" }, subCtx);
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolName: "bash", approved: true }, subCtx);
  expect((await calls()).filter((l) => l.includes("kb-beat.sh omp blocked") || l.includes("kb-beat.sh omp unblocked")).length).toBe(0);
});

// ---- OMP-HOOK-B1: the ask form raises and clears the blocked beat ----
const askEvt = (id: string): any => ({
  type: "tool_call", toolName: "ask", toolCallId: id,
  input: { questions: [{ question: "ASK-MARKER" }] },
});
const askRes = (id: string): any => ({ type: "tool_result", toolName: "ask", toolCallId: id });
const apprReq = (id: string): any => ({ type: "tool_approval_requested", toolName: "bash", reason: "r", toolCallId: id });
const apprRes = (id: string): any => ({ type: "tool_approval_resolved", toolName: "bash", approved: true, toolCallId: id });
async function resetLog() {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
}
const blockedOf = (l: string[]) => l.filter((x) => x.includes("kb-beat.sh omp blocked"));
const unblockedOf = (l: string[]) => l.filter((x) => x.includes("kb-beat.sh omp unblocked"));

test("an ask call raises one blocked beat with its question, no throttle or pretool", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  const l = await calls();
  expect(blockedOf(l).length).toBe(1);
  const p = payload(blockedOf(l)[0]);
  expect(p.tool_name).toBe("ask");
  expect(p.message).toBe("ask: waiting for your answer");
  expect(l.filter((x) => x.includes("kb-beat-throttle.sh") || x.includes("kb-beat-pretool.sh")).length).toBe(0);
  expect(p.kb_request).toEqual({ kind: "question", tool: "ask", question: "ASK-MARKER" });
  expect(readFileSync(CAPTURE_CALLS, "utf8")).not.toContain("ASK-MARKER");
});

// ---- GLANCE2: the blocked beats carry the pending request ----
test("ask passes the first question and at most four option labels (strings or {label})", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_call")(
    {
      type: "tool_call", toolName: "ask", toolCallId: "g1",
      input: { questions: [{ question: "Q".repeat(400) + "\nsecond line", options: ["a", { label: "b" }, "c", { label: "d" }, "e", 7] }] },
    },
    mainCtx,
  );
  const p = payload(blockedOf(await calls())[0]);
  expect(p.kb_request.kind).toBe("question");
  expect(p.kb_request.question.length).toBe(240);
  expect(p.kb_request.options).toEqual(["a", "b", "c", "d"]);
});

test("ask with a missing or unknown input shape keeps the old message and sends kind + tool only", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_call")({ type: "tool_call", toolName: "ask", toolCallId: "g2" }, mainCtx);
  await h.get("tool_call")({ type: "tool_call", toolName: "ask", toolCallId: "g3", input: { questions: "nope" } }, mainCtx);
  const l = blockedOf(await calls());
  expect(l.length).toBe(2);
  for (const line of l) {
    const p = payload(line);
    expect(p.message).toBe("ask: waiting for your answer");
    expect(p.kb_request).toEqual({ kind: "question", tool: "ask" });
  }
});

test("tool approval carries a permission request with a one-line summary capped at 120", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_approval_requested")(
    { type: "tool_approval_requested", toolName: "bash", reason: "run this\nthen that " + "R".repeat(200), toolCallId: "g4" },
    mainCtx,
  );
  const p = payload(blockedOf(await calls())[0]);
  expect(p.kb_request.kind).toBe("permission");
  expect(p.kb_request.tool).toBe("bash");
  expect(p.kb_request.summary.length).toBe(120);
  expect(p.kb_request.summary.startsWith("run this then that RRR")).toBe(true);
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolCallId: "g4" }, mainCtx);
});

test("PERMCARD: an approval's summary is the first line of what it wants to do, as Claude's; else the reason", async () => {
  expect(M.approvalLine("bash", { command: "\n  cargo test\nrm -rf x" })).toBe("cargo test");
  expect(M.approvalLine("write", { path: "/w/a.rs", content: "SECRET" })).toBe("/w/a.rs");
  expect(M.approvalLine("fetch", { url: "https://example.com/a" })).toBe("https://example.com/a");
  for (const input of [undefined, null, "x", {}, { command: 3 }]) expect(M.approvalLine("bash", input)).toBe("");
  expect(M.approvalLine("mcp__s__go", { q: "SECRET" })).toBe("");
  const h = makePi();
  for (const [input, summary] of [[{ command: "ls -la\necho two" }, "ls -la"], [{}, "needs approval"]] as const) {
    await resetLog();
    await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "needs approval", input, toolCallId: "pc1" }, mainCtx);
    const p = payload(blockedOf(await calls())[0]);
    expect(p.kb_request).toEqual({ kind: "permission", tool: "bash", summary });
    expect(p.message).toBe("bash: needs approval");
    await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolCallId: "pc1" }, mainCtx);
  }
});

test("plan review carries the plan title as the question and never the plan text", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(
    { type: "plan_review_requested", reviewId: "r1", title: "Refactor the loader", planContent: "PLAN-BODY-MARKER", planFilePath: "/x/plan.md" },
    mainCtx,
  );
  const l = blockedOf(await calls());
  const p = payload(l[0]);
  expect(p.kb_request).toEqual({ kind: "plan", tool: "plan_review", question: "Refactor the loader" });
  expect(l[0]).not.toContain("PLAN-BODY-MARKER");
  await h.get("plan_review_resolved")({ type: "plan_review_resolved", reviewId: "r1" }, mainCtx);
});

test("KB_BEAT_CONTENT=0 sends kind + tool only for ask, approval and plan", async () => {
  await resetLog();
  process.env.KB_BEAT_CONTENT = "0";
  try {
    const h = makePi();
    await h.get("tool_call")(askEvt("g5"), mainCtx);
    await h.get("tool_approval_requested")(apprReq("g6"), mainCtx);
    await h.get("plan_review_requested")({ type: "plan_review_requested", reviewId: "r2", title: "T" }, mainCtx);
    const l = await calls();
    // the beat stubs run concurrently, so the log order is not the call order
    const reqs = blockedOf(l).map((x) => payload(x).kb_request).sort((a: any, b: any) => a.kind.localeCompare(b.kind));
    expect(reqs).toEqual([
      { kind: "permission", tool: "bash" },
      { kind: "plan", tool: "plan_review" },
      { kind: "question", tool: "ask" },
    ]);
    expect(readFileSync(CALLS, "utf8")).not.toContain("ASK-MARKER");
  } finally {
    delete process.env.KB_BEAT_CONTENT;
  }
});

test("a status beat carries the session title as a top-level field when omp exposes one", async () => {
  await resetLog();
  const h = makePi();
  const titled: any = {
    ...mainCtx,
    sessionManager: { ...mainCtx.sessionManager, getSessionName: () => "Synthetic omp title" },
  };
  await h.get("session_start")({ type: "session_start" }, titled);
  await Bun.sleep(500);
  const st = (await calls()).filter((x) => x.includes("kb-beat.sh omp status"));
  expect(st.length).toBeGreaterThan(0);
  const p = payload(st[st.length - 1]);
  expect(p.title).toBe("Synthetic omp title");
  expect("title" in p.status).toBe(false);
});

test("the matching tool_result clears the ask block once; others and repeats do nothing", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  expect(await h.get("tool_result")(askRes("other"), mainCtx)).toBeUndefined();
  expect(unblockedOf(await calls()).length).toBe(0);
  expect(await h.get("tool_result")(askRes("call-1"), mainCtx)).toBeUndefined();
  expect(unblockedOf(await calls()).length).toBe(1);
  expect(await h.get("tool_result")(askRes("call-1"), mainCtx)).toBeUndefined();
  expect(unblockedOf(await calls()).length).toBe(1);
  expect(await h.get("tool_result")({ type: "tool_result", toolName: "bash", toolCallId: "x" }, subCtx)).toBeUndefined();
});

// The names of the questions the unblocked beats end, in the order they were sent.
const endedOf = (l: string[]) =>
  unblockedOf(l).map(payload).map((p) => {
    expect(p.kb_scope).toBe("call");
    return p.kb_call;
  });

test("approval and ask overlap: each is told by name when it closes, either order", async () => {
  await resetLog();
  let h = makePi();
  await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
  expect(endedOf(await calls())).toEqual(["approval:a1"]);
  await h.get("tool_result")(askRes("call-1"), mainCtx);
  expect(endedOf(await calls())).toEqual(["approval:a1", "ask:call-1"]);
  expect(blockedOf(await calls()).map((x) => payload(x).kb_call)).toEqual(["approval:a1", "ask:call-1"]);

  await resetLog();
  h = makePi();
  await h.get("tool_approval_requested")(apprReq("a2"), mainCtx);
  await h.get("tool_call")(askEvt("call-2"), mainCtx);
  await h.get("tool_result")(askRes("call-2"), mainCtx);
  expect(endedOf(await calls())).toEqual(["ask:call-2"]);
  await h.get("tool_approval_resolved")(apprRes("a2"), mainCtx);
  expect(endedOf(await calls())).toEqual(["ask:call-2", "approval:a2"]);
});

test("KB_BEAT_ASK=0 takes today's path for ask; approvals still block", async () => {
  process.env.KB_BEAT_ASK = "0";
  try {
    await resetLog();
    const h = makePi();
    await h.get("tool_call")(askEvt("call-1"), mainCtx);
    await h.get("tool_result")(askRes("call-1"), mainCtx);
    const l = await calls();
    expect(blockedOf(l).length).toBe(0);
    expect(unblockedOf(l).length).toBe(0);
    expect(l.filter((x) => x.includes("kb-beat-throttle.sh omp")).length).toBe(1);
    await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
    await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
    const m = await calls();
    expect(blockedOf(m).length).toBe(1);
    expect(unblockedOf(m).length).toBe(1);
  } finally {
    delete process.env.KB_BEAT_ASK;
  }
});

test("a subagent ask logs nothing and leaves the main block open", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
  await h.get("tool_call")(askEvt("call-1"), subCtx);
  await h.get("tool_result")(askRes("call-1"), subCtx);
  let l = await calls();
  expect(blockedOf(l).length).toBe(1);
  expect(unblockedOf(l).length).toBe(0);
  await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
  l = await calls();
  expect(unblockedOf(l).length).toBe(1);
});

test("session_stop drops an open ask silently; a later result logs nothing", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await h.get("session_stop")({ session_file: "" }, mainCtx);
  await h.get("tool_result")(askRes("call-1"), mainCtx);
  expect(unblockedOf(await calls()).length).toBe(0);
});

// ---- OMP-HOOK-B2: plan review blocks, plan mode in the status beat ----------
const planReq = (id: string): any => ({
  type: "plan_review_requested", reviewId: id, sessionId: "x",
  title: "PLAN-TITLE-MARKER", planFilePath: "/synthetic/PLAN-TITLE-MARKER.md",
  planContent: "PLAN-BODY-MARKER", options: ["PLAN-BODY-MARKER-opt"], tiers: ["t"],
});
const planRes = (id: string): any => ({
  type: "plan_review_resolved", reviewId: id, sessionId: "x", choice: "PLAN-BODY-MARKER-choice", by: "PLAN-TITLE-MARKER",
});
const modeEvt = (plan: unknown, extra: Record<string, unknown> = {}): any => ({
  type: "mode_changed", previous: { plan: { status: "inactive" } },
  state: { plan: plan, vibe: { status: "VIBE-MARKER" }, goal: { status: "GOAL-MARKER" }, loop: { status: "LOOP-MARKER" }, ...extra },
});

test("plan review raises one blocked beat and one unblocked, and never reads its text", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  let l = await calls();
  expect(blockedOf(l).length).toBe(1);
  const p = payload(blockedOf(l)[0]);
  expect(p.tool_name).toBe("plan_review");
  expect(p.message).toBe("plan review: waiting for your choice");
  expect(unblockedOf(l).length).toBe(0);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  l = await calls();
  expect(blockedOf(l).length).toBe(1);
  expect(unblockedOf(l).length).toBe(1);
  // GLANCE2: the plan TITLE rides as the request question; the body, path,
  // options and choice still never travel.
  expect(p.kb_request).toEqual({ kind: "plan", tool: "plan_review", question: "PLAN-TITLE-MARKER" });
  const raw = readFileSync(CALLS, "utf8");
  expect(raw).not.toContain("PLAN-BODY");
  expect(raw).not.toContain("/synthetic/");
  expect(readFileSync(CAPTURE_CALLS, "utf8")).not.toContain("PLAN-");
});

test("plan review and ask overlap: each is told by name when it closes, either order", async () => {
  await resetLog();
  let h = makePi();
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  expect(endedOf(await calls())).toEqual(["plan:r1"]);
  await h.get("tool_result")(askRes("call-1"), mainCtx);
  expect(endedOf(await calls())).toEqual(["plan:r1", "ask:call-1"]);

  await resetLog();
  h = makePi();
  await h.get("tool_call")(askEvt("call-2"), mainCtx);
  await h.get("plan_review_requested")(planReq("r2"), mainCtx);
  await h.get("tool_result")(askRes("call-2"), mainCtx);
  expect(endedOf(await calls())).toEqual(["ask:call-2"]);
  await h.get("plan_review_resolved")(planRes("r2"), mainCtx);
  expect(endedOf(await calls())).toEqual(["ask:call-2", "plan:r2"]);
});

test("plan review and approval overlap: each is told by name", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  expect(endedOf(await calls())).toEqual(["plan:r1"]);
  await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
  expect(endedOf(await calls())).toEqual(["plan:r1", "approval:a1"]);
});

// ---- HOOKEND: order, a turn that was cut off, the oldest question again ----
test("the name of a question holds plain letters only", () => {
  expect(M.askCall("approval:toolu_01.a-b")).toBe("approval:toolu_01.a-b");
  expect(M.askCall("ask:a|b c/é")).toBe("ask:a_b_c__");
  expect(M.askCall("ask:" + "x".repeat(300)).length).toBe(200);
});

test("an answer never overtakes a slow question, each has its own time, and no handler waits", async () => {
  await resetLog();
  writeFileSync(process.env.KB_BEAT_AT_LOG!, "");
  process.env.KB_STUB_SLOW = "blocked 1";
  try {
    const h = makePi();
    const t0 = Date.now();
    await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
    await Bun.sleep(50);
    await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
    expect(Date.now() - t0).toBeLessThan(700);
    await Bun.sleep(1_500);
    expect((await calls()).map((l) => l.split(" ")[3])).toEqual(["blocked", "unblocked"]);
    const at = readFileSync(process.env.KB_BEAT_AT_LOG!, "utf8").trim().split("\n").map((l) => Number(l.split(" ")[2]));
    expect(at[0]).toBeGreaterThanOrEqual(t0);
    expect(at[1] - at[0]).toBeGreaterThanOrEqual(40);
    expect(at[1] - at[0]).toBeLessThan(700); // when it was answered, not when it was sent
  } finally {
    delete process.env.KB_STUB_SLOW;
  }
});

test("a beat that hangs holds the next one for 2 seconds at most", async () => {
  await resetLog();
  process.env.KB_STUB_SLOW = "blocked 4";
  try {
    const h = makePi();
    await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
    await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
    await Bun.sleep(1_200);
    expect(logLines(readFileSync(CALLS, "utf8"))).toEqual([]);
    await Bun.sleep(1_500);
    expect(unblockedOf(logLines(readFileSync(CALLS, "utf8"))).length).toBe(1);
    await Bun.sleep(2_000); // the slow one lands before the next test
  } finally {
    delete process.env.KB_STUB_SLOW;
  }
});

const runEnd = (last: any, more: any = {}): any => ({
  type: "agent_end",
  messages: [{ role: "user", content: "x" }, last, { role: "toolResult", content: [] }],
  ...more,
});
const cut = (errorMessage?: string): any => ({
  role: "assistant", content: [{ type: "text", text: "CUT-TEXT" }], stopReason: "aborted", ...(errorMessage ? { errorMessage } : {}),
});
const turnEndsOf = async () => (await calls()).filter((l) => l.includes("kb-beat.sh omp turn_end")).map(payload);

test("a turn a person aborts is one stopped turn_end, and a session_stop after all adds none", async () => {
  await resetLog();
  const h = makePi();
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("agent_start")({ type: "agent_start" }, mainCtx);
  await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
  await h.get("agent_end")(runEnd(cut(), { willContinue: true }), mainCtx);
  expect(await turnEndsOf()).toEqual([]);
  await h.get("agent_end")(runEnd(cut("Interrupted by user")), subCtx);
  expect(await turnEndsOf()).toEqual([]);
  await h.get("agent_end")(runEnd(cut("Interrupted by user")), mainCtx);
  await h.get("agent_end")(runEnd(cut("Interrupted by user")), mainCtx);
  await h.get("session_stop")({ ...turnStop, last_assistant_message: cut() }, mainCtx);
  let ends = await turnEndsOf();
  expect(ends.length).toBe(1);
  expect(ends[0].kb_stopped).toBe(true);
  expect(JSON.stringify(ends[0])).not.toContain("CUT-TEXT");
  // The question went with the turn: its late answer says nothing.
  await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
  expect(unblockedOf(await calls()).length).toBe(0);
  // The next turn ends as usual.
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("agent_start")({ type: "agent_start" }, mainCtx);
  await h.get("session_stop")(turnStop, mainCtx);
  await h.get("agent_end")(runEnd({ role: "assistant", content: [], stopReason: "stop" }), mainCtx);
  ends = await turnEndsOf();
  expect(ends.length).toBe(2);
  expect("kb_stopped" in ends[1]).toBe(false);
});

test("an abort that no person made ends the turn without stopped", async () => {
  expect(M.stoppedByPerson(cut())).toBe(true);
  expect(M.stoppedByPerson(cut("Request was aborted"))).toBe(true);
  expect(M.stoppedByPerson(cut("Stopped before model call"))).toBe(false);
  expect(M.stoppedByPerson({ role: "assistant", stopReason: "error" })).toBe(false);
  expect(M.lastAssistant("no")).toBeUndefined();
  await resetLog();
  const h = makePi();
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("agent_end")(runEnd(cut("Stopped before model call")), mainCtx);
  const ends = await turnEndsOf();
  expect(ends.length).toBe(1);
  expect("kb_stopped" in ends[0]).toBe(false);
});

test("the late end of a run does not end the turn of a newer prompt", async () => {
  await resetLog();
  const h = makePi();
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("agent_start")({ type: "agent_start" }, mainCtx);
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("agent_end")(runEnd(cut("Interrupted by user")), mainCtx);
  expect(await turnEndsOf()).toEqual([]);
});

test("an aborted turn under an open plan review tells the ask by name and no turn_end", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await h.get("agent_end")(runEnd(cut("Interrupted by user")), mainCtx);
  const l = await calls();
  expect(clearingOf(l).length).toBe(1);
  expect(endedOf(l)).toEqual(["ask:call-1"]);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
});

// The daemon clears the blocked flag on every lifecycle beat except `blocked`
// and `tool`, and then closes the plan's permission request as answered at the
// terminal. A plan review outlives turns, so none of these may go out while one
// is open.
const clearingOf = (l: string[]) => l.filter((x) => /kb-beat\.sh omp (start|prompt|turn_end|unblocked|end)\b/.test(x));
const countOf = (l: string[], event: string) => l.filter((x) => x.includes(`kb-beat.sh omp ${event} `)).length;
const turnStart: any = { type: "before_agent_start", prompt: "p" };
const turnStop: any = { type: "session_stop", session_file: "" };

test("a turn that starts and ends under an open plan review sends no clearing beat: the session stays blocked", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  // Two turns from another source (a dispatch delivery, a slate wake) while omp still waits on the plan.
  for (let i = 0; i < 2; i++) {
    await h.get("before_agent_start")(turnStart, mainCtx);
    await h.get("session_stop")(turnStop, mainCtx);
  }
  let l = await calls();
  expect(blockedOf(l).length).toBe(1);
  expect(clearingOf(l)).toEqual([]);
  // The review closes: the one unblocked beat, and the session beats as before.
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  l = await calls();
  expect(clearingOf(l).length).toBe(1);
  expect(unblockedOf(l).length).toBe(1);
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("session_stop")(turnStop, mainCtx);
  l = await calls();
  expect(countOf(l, "prompt")).toBe(1);
  expect(countOf(l, "turn_end")).toBe(1);
  expect(blockedOf(l).length).toBe(1);
});

test("session_stop under an open plan review drops the turn's ask block and keeps the plan block", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await h.get("session_stop")(turnStop, mainCtx);
  // The ask died with its turn: its late result closes nothing.
  // No turn_end tells that while the plan waits, so the ask is told by name.
  await h.get("tool_result")(askRes("call-1"), mainCtx);
  expect(clearingOf(await calls()).length).toBe(1);
  expect(endedOf(await calls())).toEqual(["ask:call-1"]);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  const l = await calls();
  expect(endedOf(l)).toEqual(["ask:call-1", "plan:r1"]);
  expect(countOf(l, "turn_end")).toBe(0);
});

test("an approval or ask block alone never holds prompt or turn_end", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_approval_requested")(apprReq("a1"), mainCtx);
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await h.get("before_agent_start")(turnStart, mainCtx);
  await h.get("session_stop")(turnStop, mainCtx);
  let l = await calls();
  expect(countOf(l, "prompt")).toBe(1);
  expect(countOf(l, "turn_end")).toBe(1);
  // session_stop dropped both keys silently, as before.
  await h.get("tool_approval_resolved")(apprRes("a1"), mainCtx);
  await h.get("tool_result")(askRes("call-1"), mainCtx);
  l = await calls();
  expect(unblockedOf(l).length).toBe(0);
});

test("omp's pending review is the authority: a plan key whose review is gone holds nothing", async () => {
  const pendingCtx = (id: unknown): any => ({
    ...mainCtx,
    getPendingPlanReview: () => (id ? { reviewId: id, planContent: "PLAN-BODY-MARKER" } : undefined),
  });
  await resetLog();
  let h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  await h.get("before_agent_start")(turnStart, pendingCtx("r1"));
  await h.get("session_stop")(turnStop, pendingCtx("r1"));
  expect(clearingOf(await calls())).toEqual([]);
  // omp no longer holds that review (another one, or none): the key is dropped and the beat goes.
  await h.get("session_stop")(turnStop, pendingCtx("other"));
  let l = await calls();
  expect(countOf(l, "turn_end")).toBe(1);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  expect(unblockedOf(await calls()).length).toBe(0);

  await resetLog();
  h = makePi();
  await h.get("plan_review_requested")(planReq("r2"), mainCtx);
  await h.get("before_agent_start")(turnStart, pendingCtx(undefined));
  l = await calls();
  expect(countOf(l, "prompt")).toBe(1);

  // An omp that cannot say (the call throws) leaves the bookkeeping in charge.
  await resetLog();
  h = makePi();
  await h.get("plan_review_requested")(planReq("r3"), mainCtx);
  const throwing: any = { ...mainCtx, getPendingPlanReview: () => { throw new Error("boom"); } };
  await h.get("before_agent_start")(turnStart, throwing);
  await h.get("session_stop")(turnStop, throwing);
  expect(clearingOf(await calls())).toEqual([]);
  expect(readFileSync(CALLS, "utf8")).not.toContain("PLAN-BODY");
});

test("a session switch drops the old session's plan block; a subagent's switch does not", async () => {
  const other: any = {
    ...mainCtx,
    sessionManager: { getSessionId: () => "omp-main-2", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
  };
  await resetLog();
  let h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  await h.get("session_switch")({ type: "session_switch" }, subCtx);
  await h.get("session_stop")(turnStop, mainCtx);
  expect(countOf(await calls(), "turn_end")).toBe(0);
  await h.get("session_switch")({ type: "session_switch" }, other);
  // Back on the first session later in the same process: nothing is held.
  await h.get("session_stop")(turnStop, mainCtx);
  const l = await calls();
  expect(countOf(l, "turn_end")).toBe(1);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  expect(unblockedOf(await calls()).length).toBe(0);
});

test("plan_review_resolved with no matching open key logs nothing", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_resolved")(planRes("nope"), mainCtx);
  await h.get("plan_review_resolved")(undefined, mainCtx);
  expect(await calls()).toEqual([]);
});

test("mode_changed: active is plan; inactive and paused are default", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = modelCtx("omp-mode-1");
  await h.get("mode_changed")(modeEvt({ status: "active", planFilePath: "/synthetic/PLAN-TITLE-MARKER.md" }), c);
  let s = await statusLines("omp-mode-1");
  expect(s.length).toBe(1);
  expect(s[0].status.permission_mode).toBe("plan");
  await h.get("mode_changed")(modeEvt({ status: "inactive" }), c);
  s = await statusLines("omp-mode-1");
  expect(s.length).toBe(2);
  expect(s[1].status.permission_mode).toBe("default");
  await h.get("mode_changed")(modeEvt({ status: "paused" }), c);
  s = await statusLines("omp-mode-1");
  expect(s[2].status.permission_mode).toBe("default");
  // a later event that changes only goal still reports default
  await h.get("mode_changed")(modeEvt({ status: "inactive" }, { goal: { status: "active" } }), c);
  s = await statusLines("omp-mode-1");
  expect(s[3].status.permission_mode).toBe("default");
  const raw = readFileSync(CALLS, "utf8");
  for (const m of ["VIBE-MARKER", "GOAL-MARKER", "LOOP-MARKER", "PLAN-TITLE-MARKER"]) expect(raw).not.toContain(m);
});

test("mode_changed with an unknown shape logs nothing and does not throw", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = modelCtx("omp-mode-unk");
  for (const evt of [{}, { state: null }, { state: { plan: {} } }, { state: { plan: { status: 3 } } }, undefined]) {
    await h.get("mode_changed")(evt, c);
  }
  expect(await calls()).toEqual([]);
});

test("session_start reads ctx.sessionModes.getState once; throwing or absent sends no permission_mode", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  await h.get("session_start")({}, modelCtx("omp-mode-st1", { sessionModes: { getState: () => ({ plan: { status: "active" } }) } }));
  await h.get("session_start")({}, modelCtx("omp-mode-st2", { sessionModes: { getState: () => { throw new Error("boom"); } } }));
  await h.get("session_start")({}, modelCtx("omp-mode-st3"));
  expect((await statusLines("omp-mode-st1"))[0].status.permission_mode).toBe("plan");
  const two = await statusLines("omp-mode-st2");
  expect(two.length).toBe(1);
  expect("permission_mode" in two[0].status).toBe(false);
  const three = await statusLines("omp-mode-st3");
  expect(three.length).toBe(1);
  expect("permission_mode" in three[0].status).toBe(false);
});

test("a stored mode rides later status beats; session_shutdown forgets it", async () => {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  const c = modelCtx("omp-mode-keep");
  await h.get("mode_changed")(modeEvt({ status: "active" }), c);
  // let the first (async, git-probing) status land: one build in flight per sid
  expect((await statusLines("omp-mode-keep")).length).toBe(1);
  await h.get("session_stop")({ session_file: "" }, c);
  let s = await statusLines("omp-mode-keep");
  expect(s.length).toBe(2);
  expect(s[1].status.permission_mode).toBe("plan");
  await h.get("session_shutdown")({}, c);
  await h.get("session_stop")({ session_file: "" }, c);
  s = await statusLines("omp-mode-keep");
  expect(s.length).toBe(3);
  expect("permission_mode" in s[2].status).toBe(false);
});

test("a subagent's plan review and mode events log nothing; the main block still closes", async () => {
  await resetLog();
  const h = makePi();
  await h.get("plan_review_requested")(planReq("r1"), mainCtx);
  const sub = modelCtx("omp-mode-sub", {}, "sub");
  await h.get("plan_review_requested")(planReq("r2"), sub);
  await h.get("plan_review_resolved")(planRes("r2"), sub);
  await h.get("mode_changed")(modeEvt({ status: "active" }), sub);
  let l = await calls();
  expect(blockedOf(l).length).toBe(1);
  expect(unblockedOf(l).length).toBe(0);
  expect((await statusLines("omp-mode-sub")).length).toBe(0);
  await h.get("plan_review_resolved")(planRes("r1"), mainCtx);
  l = await calls();
  expect(unblockedOf(l).length).toBe(1);
});

test("session_shutdown drops the open-block set silently", async () => {
  await resetLog();
  const h = makePi();
  await h.get("tool_call")(askEvt("call-1"), mainCtx);
  await resetLog();
  await h.get("session_shutdown")({}, mainCtx);
  await h.get("tool_result")(askRes("call-1"), mainCtx);
  const l = (await calls()).filter((x) => x.includes("kb-beat.sh"));
  expect(unblockedOf(l).length).toBe(0);
  expect(l.every((x) => x.includes("kb-beat.sh omp end"))).toBe(true);
});

test("capAnswer never leaves a lone high surrogate", () => {
  const emoji = "\u{1F600}";
  const cut = M.capAnswer("a".repeat(239) + emoji);
  expect(cut.length).toBe(239);
  expect(/[\uD800-\uDBFF]$/.test(cut)).toBe(false);
  expect(M.capAnswer("a".repeat(240))).toBe("a".repeat(240));
  expect(M.capAnswer("a".repeat(238) + emoji).length).toBe(240);
  expect(M.capAnswer("short")).toBe("short");
});

test("session_stop's answer has no lone surrogate at the cap", async () => {
  const msg = { role: "assistant", content: [{ type: "text", text: "a".repeat(239) + "\u{1F600}tail" }] };
  const p = await turnEndPayload("omp-ans-sur", { last_assistant_message: msg });
  expect(p.last_assistant_message.length).toBe(239);
  expect(/[\uD800-\uDBFF]$/.test(p.last_assistant_message)).toBe(false);
});


// ---- BPH-S4: in-flight subagent count on the main turn_end beat ----------
function subOf(id: string): any {
  return {
    cwd: process.env.KB_TEST_CWD!,
    hasUI: false,
    agent: { kind: "sub", id, name: "task", depth: 1, parentId: "m" },
    sessionManager: { getSessionId: () => "omp-bg-main", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
  };
}
const bgMain: any = {
  cwd: process.env.KB_TEST_CWD!,
  hasUI: false,
  agent: { kind: "main", id: "m", name: "main", depth: 0 },
  sessionManager: { getSessionId: () => "omp-bg-main", getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => "" },
  getAsyncJobSnapshot: () => ({ running: [], recent: [], delivery: {} }),
};
async function bgTurnEnd(
  running: number,
  finished: number,
  extra?: (h: Map<string, any>) => Promise<void>,
  main: any = bgMain,
): Promise<any> {
  await Bun.sleep(600);
  writeFileSync(CALLS, "");
  const h = makePi();
  for (let i = 0; i < running + finished; i++) {
    await h.get("tool_call")({ type: "tool_call", toolName: "read", input: { path: "a.rs" } }, subOf("sub-" + i));
  }
  for (let i = 0; i < finished; i++) await h.get("session_stop")({ session_file: "" }, subOf("sub-" + i));
  if (extra) await extra(h);
  await h.get("session_stop")({ session_file: "" }, main);
  const l = (await calls()).filter((x) => x.includes("kb-beat.sh omp turn_end"));
  expect(l.length).toBe(1);
  return payload(l[0]);
}

test("BPH-S4: 0 in-flight subagents sends no background count", async () => {
  const p = await bgTurnEnd(0, 0);
  expect("background_agents" in p).toBe(false);
  // a tracked zero is a KNOWN zero, distinguishable from "never counted"
  expect(p.background_known).toBe(true);
});

test("BPH-S4: 4 in-flight subagents are reported as background_agents=4", async () => {
  const p = await bgTurnEnd(4, 0);
  expect(p.background_agents).toBe(4);
  expect(p.background_known).toBe(true);
});

test("BPH-S4: 9 in-flight subagents are reported as background_agents=9", async () => {
  const p = await bgTurnEnd(9, 0);
  expect(p.background_agents).toBe(9);
});

test("BPH-S4: finished subagents are not counted", async () => {
  const p = await bgTurnEnd(4, 5);
  expect(p.background_agents).toBe(4);
  const q = await bgTurnEnd(0, 3);
  expect("background_agents" in q).toBe(false);
});

test("BPH-S4: a late event of a finished subagent does not revive it", async () => {
  const p = await bgTurnEnd(0, 2, async (h) => {
    await h.get("tool_result")({ type: "tool_result", toolName: "read", toolCallId: "x" }, subOf("sub-0"));
  });
  expect("background_agents" in p).toBe(false);
});

// omp sends no session_stop for a subagent and keeps a finished one for minutes.
test("BPH-S4: a subagent whose run is over is not counted, until it is asked again", async () => {
  const end = (n: number, evt: any) => (h: Map<string, any>) => h.get("agent_end")({ type: "agent_end", messages: [], ...evt }, subOf("sub-" + n));
  const one = await bgTurnEnd(2, 0, end(0, {}));
  expect(one.background_agents).toBe(1);
  const both = await bgTurnEnd(2, 0, end(0, { willContinue: true }));
  expect(both.background_agents).toBe(2);
  const again = await bgTurnEnd(1, 0, async (h) => {
    await end(0, {})(h);
    await h.get("before_agent_start")({ prompt: "one more thing" }, subOf("sub-0"));
  });
  expect(again.background_agents).toBe(1);
});

test("BPH-S4: a subagent with no usable id makes the count unknown: nothing is sent", async () => {
  const p = await bgTurnEnd(4, 0, async (h) => {
    const anon: any = subOf("");
    await h.get("tool_call")({ type: "tool_call", toolName: "read", input: { path: "a.rs" } }, anon);
  });
  expect("background_agents" in p).toBe(false);
  expect("background_known" in p).toBe(false);
});

test("BPH-S4: SubagentTracker counts ids, caps at 99, ignores main agents and resets", () => {
  const t = new M.SubagentTracker();
  t.seen({ agent: { kind: "main", id: "m" } }, false);
  t.seen({}, false);
  expect(t.count()).toBe(0);
  for (let i = 0; i < 150; i++) t.seen({ agent: { kind: "sub", id: "s" + i } }, false);
  expect(t.count()).toBe(99);
  t.seen({ agent: { kind: "sub", id: "s0" } }, true);
  t.seen({ agent: { kind: "sub", id: "s0" } }, false);
  t.reset();
  expect(t.count()).toBe(0);
});

// ---- background shells at the turn end ----------------------------------------
const withJobs = (running: unknown): any => ({ ...bgMain, getAsyncJobSnapshot: () => ({ running, recent: [], delivery: {} }) });
const serviceResult = (pid: unknown, toolName = "bash"): any => ({
  type: "tool_result", toolName, toolCallId: "svc", input: {}, content: [], isError: false,
  details: { service: { name: "web", state: "ready", ready: true, timedOut: false, pid } },
});

test("a running bash job is a background shell; a task job is not, and a settled one is not", async () => {
  const p = await bgTurnEnd(1, 0, undefined, withJobs([
    { id: "a", type: "bash", status: "running", label: "JOB-LABEL-MARKER" },
    { id: "b", type: "task", status: "running" },
    { id: "c", type: "bash", status: "completed" },
  ]));
  expect(p.background_shells).toBe(1);
  expect(p.background_agents).toBe(1);
  expect(p.background_known).toBe(true);
  expect(JSON.stringify(p)).not.toContain("JOB-LABEL-MARKER");
  const none = await bgTurnEnd(0, 0);
  expect("background_shells" in none).toBe(false);
});

test("a named service counts while its process lives, across a session switch, and no longer when it is dead", async () => {
  const live = Bun.spawn(["sleep", "60"]);
  const dead = Bun.spawnSync(["true"]);
  try {
    const p = await bgTurnEnd(0, 0, async (h) => {
      await h.get("tool_result")(serviceResult(live.pid), subOf("sub-x"));
      await h.get("session_stop")({ session_file: "" }, subOf("sub-x"));
      await h.get("tool_result")(serviceResult(dead.pid), bgMain);
      await h.get("tool_result")(serviceResult(process.pid, "read"), bgMain);
      await h.get("tool_result")(serviceResult(undefined), bgMain);
    });
    expect(p.background_shells).toBe(1);
    expect(p.background_known).toBe(true);
    await resetLog();
    const h = makePi();
    await h.get("session_start")({}, { ...bgMain, sessionManager: { ...bgMain.sessionManager, getSessionId: () => "omp-bg-old" } });
    await h.get("tool_result")(serviceResult(live.pid), bgMain);
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, bgMain);
    await h.get("session_stop")({ session_file: "" }, bgMain);
    const ends = (await calls()).filter((l) => l.includes("kb-beat.sh omp turn_end")).map(payload);
    expect(ends.map((e) => [e.session_id, e.background_shells])).toEqual([["omp-bg-main", 1]]);
  } finally {
    live.kill();
    await live.exited;
  }
  const gone = await bgTurnEnd(0, 0, async (h) => {
    await h.get("tool_result")(serviceResult(live.pid), bgMain);
  });
  expect("background_shells" in gone).toBe(false);
});

test("without omp's job list the count is not said to be known", async () => {
  const cases: any[] = [
    undefined,
    () => null,
    () => ({}),
    () => { throw new Error("boom"); },
  ];
  for (const getAsyncJobSnapshot of cases) {
    const p = await bgTurnEnd(1, 0, undefined, { ...bgMain, getAsyncJobSnapshot });
    expect("background_known" in p).toBe(false);
    expect("background_shells" in p).toBe(false);
    expect(p.background_agents).toBe(1); // what is known to run still counts
  }
});

test("runningShells: only an owned or a foreign live pid counts, capped at 99", () => {
  const services = new Set([11, 12]);
  expect(M.runningShells({ running: [] }, services, (pid: number) => pid === 11)).toEqual({ count: 1, agents: 0, known: true });
  expect([...services]).toEqual([11]);
  const jobs = Array.from({ length: 150 }, () => ({ type: "eval", status: "running" }));
  expect(M.runningShells({ running: jobs }, new Set())).toEqual({ count: 99, agents: 0, known: true });
  // pid 1 belongs to root: the signal is refused, the process is there.
  expect(M.runningShells(null, new Set([1]))).toEqual({ count: 1, agents: 0, known: false });
});

// ---- another session in the same process ------------------------------------
const swCtx = (sid: string, extra: any = {}, kind = "main"): any =>
  modelCtx(sid, {
    sessionManager: { getSessionId: () => sid, getCwd: () => process.env.KB_TEST_CWD!, getSessionFile: () => `/synthetic/${sid}.jsonl` },
    ...extra,
  }, kind);
const beatsOf = (l: string[]) =>
  l.filter((x) => x.includes("kb-beat.sh omp ")).map((x) => `${x.split(" ")[3]} ${payload(x).session_id}`);

for (const event of ["session_switch", "session_branch"]) {
  test(`${event}: end of the old session, start of the new one, its status, one capture of the old file`, async () => {
    await resetLog();
    const h = makePi();
    await h.get("session_start")({}, swCtx("omp-sw-a"));
    await calls();
    writeFileSync(CALLS, "");
    writeFileSync(CAPTURE_CALLS, "");
    const b = swCtx("omp-sw-b", { sessionModes: { getState: () => ({ plan: { status: "active" } }) } });
    await h.get(event)({ type: event, reason: "new" }, b);
    const l = await calls();
    expect(beatsOf(l)).toEqual(["end omp-sw-a", "start omp-sw-b", "status omp-sw-b"]);
    expect(payload(l[2]).status.permission_mode).toBe("plan");
    const caps = logLines(await stableRead(CAPTURE_CALLS)).map(payload);
    expect(caps.map((c) => [c.session_id, c.session_file])).toEqual([["omp-sw-a", "/synthetic/omp-sw-a.jsonl"]]);
    // The same session again, or a subagent's switch: nothing.
    writeFileSync(CALLS, "");
    await h.get(event)({ type: event, reason: "fork" }, b);
    await h.get(event)({ type: event, reason: "new" }, swCtx("omp-sw-sub", {}, "sub"));
    expect(await calls()).toEqual([]);
    // And back to the first one.
    await h.get(event)({ type: event, reason: "resume" }, swCtx("omp-sw-a"));
    expect(beatsOf(await calls())).toEqual(["end omp-sw-b", "start omp-sw-a", "status omp-sw-a"]);
  });
}

test("cameFrom: the shared cases of where omp made a session out of another one", async () => {
  const cases = (await Bun.file(process.env.KB_TEST_LINK_CASES!).json()).omp;
  expect(cases.length).toBeGreaterThan(5);
  for (const c of cases) {
    const want = c.expect && { session_id: c.expect.session_id, kind: c.expect.kind };
    expect([c.name, M.cameFrom(c.header)]).toEqual([c.name, want]);
  }
  for (const header of [undefined, null, "x", { forkTrigger: "toString", parentSession: "a" }]) {
    expect(M.cameFrom(header)).toBe(null);
  }
});

test("the start of a copy says which session it came from, and of no other session", async () => {
  await resetLog();
  const h = makePi();
  const old = "0a000000-0000-4000-8000-000000000001";
  const made = (sid: string, header: () => any) => {
    const c = swCtx(sid);
    return { ...c, sessionManager: { ...c.sessionManager, getHeader: header } };
  };
  const starts = async () =>
    (await calls()).filter((x) => x.includes("kb-beat.sh omp start")).map((x) => payload(x).came_from ?? null);
  const fork = { id: "omp-way-b", parentSession: `/x/2026-09-01T10-00-00-000Z_${old}.jsonl`, forkTrigger: "fork" };
  // omp starts with --fork.
  await h.get("session_start")({}, made("omp-way-b", () => fork));
  expect(await starts()).toEqual([{ session_id: old, kind: "way" }]);
  writeFileSync(CALLS, "");
  // Back to a session that was there, and one whose header cannot be read.
  await h.get("session_switch")({ type: "session_switch", reason: "resume" }, made("omp-way-a", () => ({ id: "omp-way-a" })));
  await h.get("session_switch")({ type: "session_switch", reason: "new" }, made("omp-way-n", () => { throw new Error("no"); }));
  expect(await starts()).toEqual([null, null]);
  writeFileSync(CALLS, "");
  // `/fork` in it.
  await h.get("session_branch")({ type: "session_branch" }, made("omp-way-b", () => fork));
  expect(await starts()).toEqual([{ session_id: old, kind: "way" }]);
});

test("a prompt and a tool call that come while the switch is running are told after the start", async () => {
  await resetLog();
  const h = makePi();
  await h.get("session_start")({}, swCtx("omp-sw-c"));
  await calls();
  writeFileSync(CALLS, "");
  process.env.KB_STUB_START_SLEEP = "0.7";
  try {
    const d = swCtx("omp-sw-d");
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, d);
    await h.get("before_agent_start")({ prompt: "go" }, d);
    await h.get("tool_call")({ type: "tool_call", toolName: "read", input: {} }, d);
    await Bun.sleep(900);
    const l = await calls();
    const at = (what: string) => l.findIndex((x) => x.includes(what));
    expect(beatsOf(l).slice(0, 2)).toEqual(["end omp-sw-c", "start omp-sw-d"]);
    expect(at("kb-beat.sh omp prompt")).toBeGreaterThan(1);
    expect(at("kb-beat-throttle.sh omp")).toBeGreaterThan(1);
    expect(at("kb-beat-pretool.sh omp")).toBeGreaterThan(1);
  } finally {
    delete process.env.KB_STUB_START_SLEEP;
  }
});

test("a start that hangs holds the prompt back for two seconds, not for ever", async () => {
  await resetLog();
  const h = makePi();
  await h.get("session_start")({}, swCtx("omp-sw-h1"));
  await calls();
  writeFileSync(CALLS, "");
  process.env.KB_STUB_START_SLEEP = "20";
  try {
    const c = swCtx("omp-sw-h2");
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, c);
    await h.get("before_agent_start")({ prompt: "go" }, c);
    await Bun.sleep(2_500);
    const l = await calls();
    expect(beatsOf(l)).toContain("prompt omp-sw-h2");
  } finally {
    delete process.env.KB_STUB_START_SLEEP;
  }
});

test("the end of a turn that is still being told when the session changes does not bring the old row back", async () => {
  await resetLog();
  const h = makePi();
  const old = nudgeCtx("omp-sw-e");
  await h.get("session_start")({}, old);
  await h.get("before_agent_start")({ prompt: "x" }, old);
  rmSync(NUDGE);
  try {
    const stopping = h.get("session_stop")({ session_file: "" }, old);
    await calls();
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, swCtx("omp-sw-f"));
    writeFileSync(NUDGE, "");
    await stopping;
    const l = beatsOf(await calls());
    expect(l).toContain("end omp-sw-e");
    expect(l).not.toContain("turn_end omp-sw-e");
  } finally {
    writeFileSync(NUDGE, "");
  }
});

test("a new daemon run after a switch hears only the new session", async () => {
  await resetLog();
  const lines = `${process.env.KB_TEST_CWD!}/watch-lines-switch`;
  const say = (run: string) => writeFileSync(lines, JSON.stringify({ daemon_run: run }) + "\n", { flag: "a" });
  writeFileSync(lines, "");
  process.env.KB_WATCH_LINES = lines;
  try {
    const h = makePi();
    await h.get("session_start")({}, swCtx("omp-swr-1"));
    say("2020-01-01T00:00:00+00:00");
    await Bun.sleep(500);
    const c = swCtx("omp-swr-2");
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, c);
    await calls();
    say("2020-01-02T00:00:00+00:00");
    await Bun.sleep(1_000);
    const l = beatsOf(await calls()).filter((x) => x.startsWith("resend omp-swr-"));
    expect(l).toEqual(["resend omp-swr-2"]);
    await h.get("session_shutdown")({}, c);
  } finally {
    delete process.env.KB_WATCH_LINES;
  }
});

// ---- after a compaction -------------------------------------------------------
test("after a compaction the next prompt wakes again, once, and its recall already sees the epoch", async () => {
  await resetLog();
  await stableRead(INJECT_CALLS);
  writeFileSync(INJECT_CALLS, "");
  const h = makePi();
  const c = swCtx("omp-compact-1");
  const names = async () =>
    logLines(await stableRead(INJECT_CALLS)).map((l) => l.split(" ")[1] + (l.includes("--epoch-only") ? " epoch" : ""));
  await h.get("before_agent_start")({ prompt: "one" }, c);
  await h.get("before_agent_start")({ prompt: "two" }, c);
  expect((await names()).filter((n) => n === "kb-wake.sh").length).toBe(1);
  writeFileSync(INJECT_CALLS, "");
  // omp does not wait for every handler of a compaction: the prompt may come at once.
  const compacting = h.get("session_compact")({ type: "session_compact", fromExtension: false }, c);
  await h.get("before_agent_start")({ prompt: "three" }, c);
  await compacting;
  const l = await names();
  expect(l[0]).toBe("kb-wake.sh epoch");
  expect(l.slice(1).sort()).toEqual(["kb-recall.sh", "kb-wake.sh"]);
  const first = payload(logLines(readFileSync(INJECT_CALLS, "utf8"))[0]);
  expect(first).toEqual({ session_id: "omp-compact-1", source: "compact" });
  await h.get("before_agent_start")({ prompt: "four" }, c);
  expect((await names()).filter((n) => n === "kb-wake.sh").length).toBe(1);
  // A subagent's compaction is not the session's.
  writeFileSync(INJECT_CALLS, "");
  await h.get("session_compact")({ type: "session_compact" }, swCtx("omp-compact-1", {}, "sub"));
  await h.get("before_agent_start")({ prompt: "five" }, c);
  expect(await names()).toEqual(["kb-recall.sh"]);
});

// The text on the groups of terminals comes with a wake. A session gets it once:
// not again after a compaction, and a new session in the same process gets its own.
test("only the wake after a compaction leaves the groups of terminals out", async () => {
  await resetLog();
  const h = makePi();
  const c = swCtx("omp-group-1");
  const wakes = async () =>
    logLines(await stableRead(INJECT_CALLS))
      .filter((l) => l.startsWith("CALL kb-wake.sh"))
      .map((l) => (l.includes("--epoch-only") ? "epoch" : l.includes(" hint=0 ") ? "without" : "with"));
  const prompt = async (ctx: any) => {
    writeFileSync(INJECT_CALLS, "");
    await h.get("before_agent_start")({ prompt: "x" }, ctx);
    return wakes();
  };
  const compact = async (ctx: any) => {
    writeFileSync(INJECT_CALLS, "");
    await h.get("session_compact")({ type: "session_compact" }, ctx);
    return wakes();
  };
  // Before its first prompt a session has not seen the text yet.
  expect(await compact(c)).toEqual(["epoch"]);
  expect(await prompt(c)).toEqual(["with"]);
  expect(await prompt(c)).toEqual([]);
  // The epoch is still written once for each compaction.
  expect(await compact(c)).toEqual(["epoch"]);
  expect(await compact(c)).toEqual(["epoch"]);
  expect(await prompt(c)).toEqual(["without"]);
  expect(await prompt(c)).toEqual([]);
  // One that ended right after a compaction and comes back starts anew.
  expect(await compact(c)).toEqual(["epoch"]);
  await h.get("session_shutdown")({}, c);
  expect(await prompt(c)).toEqual(["with"]);
  const other = swCtx("omp-group-2");
  await h.get("session_switch")({ type: "session_switch", reason: "new" }, other);
  expect(await prompt(other)).toEqual(["with"]);
  await h.get("session_shutdown")({}, other);
});

// ---- the main agent waits for its subagents -----------------------------------
test("a subagent's tool call keeps the main row alive, only while the main turn is open", async () => {
  await resetLog();
  const h = makePi();
  const c = swCtx("omp-wait-1");
  const sub = subOf("sub-w");
  const heart = async () => (await calls()).filter((l) => l.includes("kb-beat-throttle.sh omp")).map(payload);
  const read = { type: "tool_call", toolName: "read", input: { path: "SUB-PATH-MARKER" } };
  await h.get("session_start")({}, c);
  await h.get("tool_call")(read, sub); // no prompt yet
  expect(await heart()).toEqual([]);
  await h.get("before_agent_start")({ prompt: "x" }, c);
  await h.get("tool_call")(read, sub);
  await h.get("tool_call")(read, sub);
  const one = await heart();
  expect(one.length).toBe(1); // throttled
  expect(one[0]).toEqual({ session_id: "omp-wait-1", cwd: c.cwd, model: "synthetic-model-1" });
  expect((await calls()).filter((l) => l.includes("kb-beat-pretool.sh")).length).toBe(0);
  process.env.KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS = "0";
  try {
    await h.get("tool_call")(read, sub);
    expect((await heart()).length).toBe(2);
    // A question to the operator is open: the row waits, and stays so.
    await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", toolCallId: "t9", reason: "r" }, c);
    await h.get("tool_call")(read, sub);
    expect((await heart()).length).toBe(2);
    await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", toolCallId: "t9" }, c);
    await h.get("session_stop")({ session_file: "" }, c);
    await h.get("tool_call")(read, sub); // the turn is over
    expect((await heart()).length).toBe(2);
  } finally {
    delete process.env.KB_BEAT_HEARTBEAT_MIN_INTERVAL_SECS;
  }
});

// omp gives every subagent its own instance of the extension.
test("a subagent in an instance of its own is counted, keeps the main row alive and hands over its service", async () => {
  await resetLog();
  const live = Bun.spawn(["sleep", "60"]);
  try {
    const h = makePi();
    const c = swCtx("omp-inst-1", { getAsyncJobSnapshot: () => ({ running: [] }) });
    await h.get("session_start")({}, c);
    await h.get("before_agent_start")({ prompt: "x" }, c);
    const s = makePi({ agent: true });
    const sub = subOf("sub-own");
    await s.get("session_start")({}, sub);
    await s.get("tool_call")({ type: "tool_call", toolName: "read", input: {} }, sub);
    await s.get("tool_result")(serviceResult(live.pid), sub);
    const hearts = (await calls()).filter((l) => l.includes("kb-beat-throttle.sh omp")).map(payload);
    expect(hearts.map((p) => p.session_id)).toEqual(["omp-inst-1"]);
    const end = async () => {
      writeFileSync(CALLS, "");
      await h.get("session_stop")({ session_file: "" }, c);
      return payload((await calls()).filter((l) => l.includes("kb-beat.sh omp turn_end"))[0]);
    };
    let p = await end();
    expect([p.background_agents, p.background_shells]).toEqual([1, 1]);
    await s.get("agent_end")({ type: "agent_end" }, sub);
    await s.get("session_shutdown")({}, sub);
    p = await end();
    expect("background_agents" in p).toBe(false);
    expect(p.background_shells).toBe(1);
  } finally {
    live.kill();
    await live.exited;
  }
});

test("a running task job counts as an agent even when its subagent told nothing", async () => {
  const p = await bgTurnEnd(0, 0, undefined, withJobs([{ type: "task", status: "running" }, { type: "task", status: "completed" }]));
  expect(p.background_agents).toBe(1);
  expect("background_shells" in p).toBe(false);
});

test("a prompt that waited for a switch is dropped when omp has left its session again", async () => {
  await resetLog();
  const h = makePi();
  await h.get("session_start")({}, swCtx("omp-two-a"));
  await calls();
  writeFileSync(CALLS, "");
  process.env.KB_STUB_START_SLEEP = "0.5";
  try {
    const b = swCtx("omp-two-b");
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, b);
    await h.get("before_agent_start")({ prompt: "go" }, b);
    await h.get("session_switch")({ type: "session_switch", reason: "new" }, swCtx("omp-two-c"));
    await Bun.sleep(1_300);
    // A resend for the session of an earlier test can still come here.
    expect(beatsOf(await calls()).filter((b) => b.includes("omp-two-"))).toEqual([
      "end omp-two-a", "start omp-two-b", "end omp-two-b", "start omp-two-c", "status omp-two-c",
    ]);
  } finally {
    delete process.env.KB_STUB_START_SLEEP;
  }
});

// ---- /kb-distill ----------------------------------------------------------------
test("/kb-distill with an option or a session id follows the skill; other text is a focus", async () => {
  const seen = { commands: new Map<string, any>(), user: [] as string[] };
  makePi(seen);
  const distill = seen.commands.get("kb-distill").handler;
  const id = "0197a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b";
  for (const args of ["--pending", id, `${id} · ${id}`, "--since 7d"]) {
    seen.user.length = 0;
    await distill(args, ctx);
    expect(seen.user.length).toBe(1);
    expect(seen.user[0]).toContain("/skills/kb-distill/SKILL.md");
    expect(seen.user[0]).toContain(args);
    expect(seen.user[0]).not.toContain("THIS SESSION");
  }
  for (const args of ["auth flow", "", "re-check the well-known a--b case"]) {
    seen.user.length = 0;
    await distill(args, ctx);
    expect(seen.user[0]).toContain("THIS SESSION");
    expect(seen.user[0]).not.toContain("SKILL.md");
    if (args) expect(seen.user[0]).toContain(`Focus: ${args}`);
  }
});

TS

if ( cd "$TMPROOT" && HOME="$TMPROOT" PATH="$TMPROOT/bin:$PATH" KB_OMP_TS="$OMP_TS" KB_STATUS_START_DELAY_MS=0 \
       bun test "$TMPROOT/omp-beats.test.ts" ) >"$TMPROOT/bun.log" 2>&1; then
  ok "bun test: tool_call path hand-off, blocked/unblocked beats"
else
  bad "bun test failed"
  grep -v '^(pass)' "$TMPROOT/bun.log" | sed -n '1,120p'
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/bun.log" | sed 's/^/        /'

# kb-code's two extensions run the scripts beside them. omp loads a project's
# `.env`, so a KB_CODE_HOOKS_DIR on its own, or a relative one, must not name
# other scripts. The daemon URL has no listener: the shipped hook stays silent.
cat >"$TMPROOT/hooks-dir.ts" <<'TS'
const out: string[] = [];
for (const ts of [process.env.KB_CODE_OMP_TS!, process.env.KB_CODE_ANN_TS!]) {
  const handlers = new Map<string, any>();
  (await import(ts)).default({ on: (event: string, fn: any) => handlers.set(event, fn) });
  const cwd = process.env.KB_TEST_CWD!;
  const ctx = { cwd, sessionManager: { getSessionId: () => "omp-hooks-dir" } };
  const result = await handlers.get("tool_result")(
    { toolName: "edit", input: { path: `${cwd}/a.rs` }, content: [], isError: false },
    ctx,
  );
  out.push(result === undefined ? "own" : "override");
}
console.log(out.join(" "));
export {};
TS
printf 'x\n' >"$KB_TEST_CWD/a.rs"
hooks_dir_used() { # <KB_CODE_HOOKS_DIR> <KB_CODE_HOOKS_DIR_TEST>
  (cd "$TMPROOT" && HOME="$TMPROOT" XDG_CACHE_HOME="$TMPROOT/cache" KB_CODE_DAEMON_URL="http://127.0.0.1:1" \
    KB_CODE_HOOKS_DIR="$1" KB_CODE_HOOKS_DIR_TEST="$2" bun run "$TMPROOT/hooks-dir.ts" 2>&1)
}
check_hooks_dir() { # <desc> <expected> <actual>
  if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (expected [$2], got [$3])"; fi
}
check_hooks_dir "KB_CODE_HOOKS_DIR: absolute, with the test flag, is used" \
  "override override" "$(hooks_dir_used "$TMPROOT/code-hooks" 1)"
check_hooks_dir "KB_CODE_HOOKS_DIR: a relative value is ignored" \
  "own own" "$(hooks_dir_used "code-hooks" 1)"
check_hooks_dir "KB_CODE_HOOKS_DIR: ignored without the test flag" \
  "own own" "$(hooks_dir_used "$TMPROOT/code-hooks" "")"

# The real kb-wake.sh: --epoch-only writes the epoch and nothing else, and the
# skill file /kb-distill names is there.
EPOCH_HOME="$TMPROOT/epoch"
mkdir -p "$EPOCH_HOME"
epoch_only() { # <session id> <source>
  printf '{"session_id":"%s","source":"%s"}' "$1" "$2" \
    | HOME="$EPOCH_HOME" XDG_CACHE_HOME="$EPOCH_HOME/cache" PATH="$TMPROOT/bin:$PATH" bash "$HOOKS_DIR/kb-wake.sh" --epoch-only
}
: >"$KB_PUSH_CALLS"
out="$(epoch_only epoch-1 compact)$(epoch_only epoch-2 startup)"
if [ -z "$out" ] && [ "$(ls "$EPOCH_HOME/cache/kb")" = "recall-epoch-epoch-1" ] \
   && grep -qE '^[0-9]+$' "$EPOCH_HOME/cache/kb/recall-epoch-epoch-1" && [ ! -s "$KB_PUSH_CALLS" ]; then
  ok "kb-wake.sh --epoch-only writes the epoch of a compaction, prints nothing and calls no kb"
else
  bad "kb-wake.sh --epoch-only (printed [$out], cache: $(ls "$EPOCH_HOME/cache/kb" 2>/dev/null | tr '\n' ' '))"
fi
if [ -f "$HOOKS_DIR/../skills/kb-distill/SKILL.md" ]; then ok "the kb-distill skill file is beside the hooks"; else bad "skills/kb-distill/SKILL.md is missing"; fi

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
