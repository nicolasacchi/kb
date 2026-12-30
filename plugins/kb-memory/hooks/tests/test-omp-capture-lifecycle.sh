#!/usr/bin/env bash
# test-omp-capture-lifecycle.sh - kb-omp.ts's CAPTURE spawn path (v0.45 OC):
# the capture script is spawned OWNED (detached: its own session/process group,
# never omp's), a timeout terminates it - SIGTERM to
# its pid first (so its trap can reap what it owns), then SIGKILL of its OWN
# process group as a backstop. An aborted session_stop (omp's 30 s budget) only stops the
# handler WAITING: the capture keeps running detached and lands (operator
# ruling), still bounded by the timeout - and run()'s plain behaviour for every other
# hook is unchanged. Neither a turn end nor a compaction waits for the capture;
# session_shutdown does, and an omp that exits first still leaves one.
#
# The extension is driven WITHOUT omp (the fake `pi` of test-omp-slate.sh); the
# capture script is a stub that records its pids. Every pid this test sees is
# one it started; the cleanup kills only those.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-capture-lifecycle.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
OMP_TS="$HOOKS_DIR/kb-omp.ts"

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

echo "== kb-omp.ts capture spawn path (v0.45 OC) =="

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  echo "passed=0 failed=0 skipped=1"
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-capture-lifecycle.XXXXXX")"
cleanup() {
  # Only pids the stubs recorded in OUR temp dir, and only while they are
  # still the bash/sleep processes the stub started.
  local f p c
  for f in "$TMPROOT"/stub-*/script.pid "$TMPROOT"/stub-*/grandchild.pid; do
    [ -f "$f" ] || continue
    p="$(cat "$f" 2>/dev/null)"
    c="$(cat "/proc/$p/comm" 2>/dev/null)"
    case "$c" in bash | sleep) kill -KILL "$p" 2>/dev/null ;; esac
  done
  rm -rf "$TMPROOT"
}
trap cleanup EXIT

mkdir -p "$TMPROOT/hooks" "$TMPROOT/repo" "$TMPROOT/bin"
# The compaction handler reads the slate through `kb`.
cat >"$TMPROOT/bin/kb" <<'STUB'
#!/usr/bin/env bash
[ "${1:-} ${2:-}" = "slate open" ] || exit 1
printf '%s\n' '{"text":"NOW synthetic slate line\n","head_seq":3}'
STUB
chmod +x "$TMPROOT/bin/kb"
for h in kb-recall.sh kb-wake.sh kb-beat.sh kb-beat-throttle.sh kb-distill-nudge-omp.sh; do
  printf '#!/usr/bin/env bash\ncat >/dev/null 2>&1\nexit 0\n' >"$TMPROOT/hooks/$h"
  chmod +x "$TMPROOT/hooks/$h"
done
# The capture stub: records its own pid, starts a same-group grandchild, and
# (STUB_MODE=trap) behaves like the real adapter - on TERM it notes it, kills
# its grandchild and exits.
cat >"$TMPROOT/hooks/kb-capture-omp.sh" <<'STUB'
#!/usr/bin/env bash
cat >/dev/null
echo $$ >"$STUB_DIR/script.pid"
ps -o pgid= -p $$ | tr -d ' ' >"$STUB_DIR/script.pgid"
ps -o sid= -p $$ | tr -d ' ' >"$STUB_DIR/script.sid"
sleep 300 &
echo $! >"$STUB_DIR/grandchild.pid"
if [ "${STUB_MODE:-}" = "trap" ]; then
  trap 'echo term >"$STUB_DIR/got-term"; kill "$(cat "$STUB_DIR/grandchild.pid")" 2>/dev/null; exit 0' TERM
fi
wait
STUB
chmod +x "$TMPROOT/hooks/kb-capture-omp.sh"
export KB_HOOKS_TEST=1 # without it the extension ignores KB_HOOKS_DIR
export KB_HOOKS_DIR="$TMPROOT/hooks" KB_TEST_CWD="$TMPROOT/repo" TMPROOT

if bun build "$OMP_TS" --target=bun --outfile "$TMPROOT/bundle.js" >"$TMPROOT/build.log" 2>&1; then
  ok "kb-omp.ts parses and bundles (bun build)"
else
  bad "kb-omp.ts does not parse"
  sed -n '1,20p' "$TMPROOT/build.log"
  echo "passed=$PASS failed=$FAIL"
  exit 1
fi

cat >"$TMPROOT/capture-lifecycle.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { spawn } from "node:child_process";

const M: any = await import(process.env.KB_OMP_TS!);
const ROOT = process.env.TMPROOT!;
const SID = "omp-capture-lifecycle-sid";
const FILE = `${ROOT}/session.jsonl`;
writeFileSync(FILE, "{}\n");

delete process.env.KB_CAPTURE_STOP_DETACH;
// A person at the session; `{ ...ctx, hasUI: false }` is a headless one.
const ctx: any = {
  cwd: process.env.KB_TEST_CWD,
  hasUI: true,
  ui: { notify: () => {}, setStatus: () => {} },
  sessionManager: { getSessionId: () => SID, getCwd: () => process.env.KB_TEST_CWD, getSessionFile: () => FILE },
};

function makePi(appendEntry: (type: string, data: any) => void = () => {}) {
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
    registerCommand: () => {},
    registerFlag: () => {},
    getFlag: () => undefined,
    appendEntry,
    sendMessage: () => {},
    sendUserMessage: () => {},
  });
  return handlers;
}

const alive = (pid: number) => {
  try { process.kill(pid, 0); } catch { return false; }
  try { // a zombie is dead for our purposes
    return !readFileSync(`/proc/${pid}/stat`, "utf8").split(") ")[1]?.startsWith("Z");
  } catch { return false; }
};
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function until(cond: () => boolean, ms: number) {
  const t0 = Date.now();
  while (!cond() && Date.now() - t0 < ms) await sleep(25);
  return cond();
}
function stub(name: string) {
  const dir = `${ROOT}/stub-${name}`;
  mkdirSync(dir, { recursive: true });
  process.env.STUB_DIR = dir;
  const rd = (f: string) => (existsSync(`${dir}/${f}`) ? readFileSync(`${dir}/${f}`, "utf8").trim() : "");
  return { dir, rd };
}
function ownGroup(): string {
  return readFileSync("/proc/self/stat", "utf8").split(") ")[1].split(" ")[2];
}

test("a capture TIMEOUT terminates the owned script and its group, never omp's", async () => {
  // A sentinel in OUR group stands in for the rest of omp's process group.
  const sentinel = spawn("sleep", ["300"], { stdio: "ignore" });
  try {
    const s = stub("timeout");
    delete process.env.STUB_MODE;
    process.env.KB_CAPTURE_TIMEOUT_MS = "600";
    const handlers = makePi();
    const t0 = Date.now();
    await handlers.get("session_shutdown")({}, ctx);
    expect(Date.now() - t0).toBeLessThan(5_000); // the 600 ms deadline, not the stub's 300 s
    expect(await until(() => s.rd("grandchild.pid") !== "", 2000)).toBe(true);
    const script = Number(s.rd("script.pid"));
    const grand = Number(s.rd("grandchild.pid"));
    // owned: its own session and process group, distinct from the extension host's
    expect(s.rd("script.pgid")).toBe(String(script));
    expect(s.rd("script.pgid")).not.toBe(ownGroup());
    // TERM first (the stub has no trap, so it dies), the group SIGKILL after the grace
    expect(await until(() => !alive(script) && !alive(grand), 8_000)).toBe(true);
    expect(alive(sentinel.pid!)).toBe(true); // omp's own group was never signalled

  } finally {
    sentinel.kill("SIGKILL");
  }
});

test("the script is asked to stop with SIGTERM first so its trap can reap its own session", async () => {
  const s = stub("trap");
  process.env.STUB_MODE = "trap";
  process.env.KB_CAPTURE_TIMEOUT_MS = "600";
  const handlers = makePi();
  await handlers.get("session_shutdown")({}, ctx);
  expect(await until(() => s.rd("got-term") === "term", 3_000)).toBe(true);
  const script = Number(s.rd("script.pid"));
  const grand = Number(s.rd("grandchild.pid"));
  expect(await until(() => !alive(script) && !alive(grand), 3_000)).toBe(true);
  delete process.env.STUB_MODE;
});

test("an aborted session_stop stops WAITING but the capture keeps running and lands", async () => {
  const s = stub("abort-lands");
  // A capture that needs ~1.5 s: it is still working when the budget aborts.
  writeFileSync(`${ROOT}/hooks/kb-capture-omp.sh`, `#!/usr/bin/env bash
cat >/dev/null
echo $$ >"$STUB_DIR/script.pid"
trap 'echo term >"$STUB_DIR/got-term"; exit 0' TERM
sleep 1.5 &
wait $!
echo landed >"$STUB_DIR/landed"
`);
  process.env.KB_CAPTURE_TIMEOUT_MS = "120000";
  process.env.KB_CAPTURE_STOP_DETACH = "0"; // the mode in which a turn end waits
  const handlers = makePi();
  const ac = new AbortController();
  let returned = false;
  const p = handlers.get("session_stop")({ signal: ac.signal, session_file: FILE }, ctx).then(() => { returned = true; });
  expect(await until(() => s.rd("script.pid") !== "", 4_000)).toBe(true);
  const script = Number(s.rd("script.pid"));
  await sleep(200);
  expect(returned).toBe(false);
  ac.abort();
  await p;
  delete process.env.KB_CAPTURE_STOP_DETACH;
  expect(returned).toBe(true); // the handler stopped waiting ...
  expect(alive(script)).toBe(true); // ... the capture was NOT cancelled ...
  expect(s.rd("got-term")).toBe("");
  expect(await until(() => s.rd("landed") === "landed", 6_000)).toBe(true); // ... and it landed
  expect(await until(() => !alive(script), 3_000)).toBe(true);
  expect(s.rd("got-term")).toBe(""); // it exited by itself, never signalled
});

test("after an abort the capture is still bounded: the timeout kills it, no orphan remains", async () => {
  const s = stub("abort-bounded");
  process.env.STUB_MODE = "trap";
  process.env.KB_CAPTURE_TIMEOUT_MS = "1500";
  writeFileSync(`${ROOT}/hooks/kb-capture-omp.sh`, `#!/usr/bin/env bash
cat >/dev/null
echo $$ >"$STUB_DIR/script.pid"
ps -o pgid= -p $$ | tr -d ' ' >"$STUB_DIR/script.pgid"
sleep 300 &
echo $! >"$STUB_DIR/grandchild.pid"
trap 'echo term >"$STUB_DIR/got-term"; kill "$(cat "$STUB_DIR/grandchild.pid")" 2>/dev/null; exit 0' TERM
wait
`);
  process.env.KB_CAPTURE_STOP_DETACH = "0";
  const handlers = makePi();
  const ac = new AbortController();
  const p = handlers.get("session_stop")({ signal: ac.signal, session_file: FILE }, ctx);
  expect(await until(() => s.rd("grandchild.pid") !== "", 4_000)).toBe(true);
  const script = Number(s.rd("script.pid"));
  const grand = Number(s.rd("grandchild.pid"));
  ac.abort();
  await p;
  delete process.env.KB_CAPTURE_STOP_DETACH;
  await sleep(300);
  expect(alive(script)).toBe(true); // abort alone does not stop it
  expect(s.rd("got-term")).toBe("");
  expect(await until(() => s.rd("got-term") === "term", 5_000)).toBe(true); // the timeout does
  expect(await until(() => !alive(script) && !alive(grand), 6_000)).toBe(true);
  delete process.env.STUB_MODE;
});

test("a capture that finishes normally is left alone", async () => {
  const dir = `${ROOT}/stub-fast`;
  mkdirSync(dir, { recursive: true });
  process.env.STUB_DIR = dir;
  writeFileSync(`${ROOT}/hooks/kb-capture-omp.sh`, `#!/usr/bin/env bash\ncat >/dev/null\necho $$ >"$STUB_DIR/done.pid"\nexit 0\n`);
  process.env.KB_CAPTURE_TIMEOUT_MS = "5000";
  const handlers = makePi();
  const t0 = Date.now();
  await handlers.get("session_shutdown")({}, ctx);
  expect(Date.now() - t0).toBeLessThan(3_000);
  expect(existsSync(`${dir}/done.pid`)).toBe(true);
});

test("a subagent's capture names no terminal, the main session's does", async () => {
  writeFileSync(`${ROOT}/hooks/kb-capture-omp.sh`, `#!/usr/bin/env bash\ncat >/dev/null\necho "term=$KB_TERM_ID" >"$STUB_DIR/term"\n`);
  process.env.KB_CAPTURE_TIMEOUT_MS = "5000";
  const before = process.env.KB_TERM_ID;
  process.env.KB_TERM_ID = "ab12cd34ef";
  try {
    for (const [kind, want] of [["sub", "term="], ["main", "term=ab12cd34ef"]]) {
      const s = stub(`term-${kind}`);
      await makePi().get("session_shutdown")({}, { ...ctx, agent: { kind, id: "x", name: "n", depth: kind === "sub" ? 1 : 0 } });
      expect(s.rd("term")).toBe(want);
    }
  } finally {
    if (before === undefined) delete process.env.KB_TERM_ID;
    else process.env.KB_TERM_ID = before;
  }
});

test("a capture says who started this omp, a subagent's says nobody", async () => {
  writeFileSync(`${ROOT}/hooks/kb-capture-omp.sh`, `#!/usr/bin/env bash\ncat >/dev/null\necho "by=\${KB_LAUNCHED_BY-unset} own=$KB_SESSION_ID" >"$STUB_DIR/by"\n`);
  process.env.KB_CAPTURE_TIMEOUT_MS = "5000";
  const { ompProcess } = M;
  const before = ompProcess.launchedBy;
  ompProcess.launchedBy = "boss-1";
  try {
    for (const [kind, want] of [["main", "by=boss-1"], ["sub", "by="]]) {
      const s = stub(`by-${kind}`);
      await makePi().get("session_shutdown")({}, { ...ctx, agent: { kind, id: "x", name: "n", depth: kind === "sub" ? 1 : 0 } });
      expect(s.rd("by").split(" own=")[0]).toBe(want);
    }
    // Its own id stands in the environment by now; what was there before is kept.
    expect(process.env.KB_SESSION_ID).toBe(ctx.sessionManager.getSessionId());
  } finally {
    ompProcess.launchedBy = before;
  }
});

test("a session is marked one-shot only while every run of it had no UI", async () => {
  const reply = { type: "message", message: { role: "assistant" } };
  const run = (oneShot: boolean) => ({ type: "custom", customType: "kb.run", data: { v: 1, oneShot } });
  // [what the session holds when a process starts a turn, its UI, the mark]
  const cases: [any[], boolean, boolean][] = [
    [[], false, true],
    [[], true, false],
    [[run(true), reply], false, true],
    [[run(false), reply], false, false],
    [[reply], false, false], // driven before this mark existed
    [[run(true), reply], true, false],
    [[run(true), reply, run(false)], false, false],
  ];
  for (const [i, [entries, hasUI, want]] of cases.entries()) {
    const marks: any[] = [];
    const handlers = makePi((type: string, data: any) => { if (type === "kb.run") marks.push(data.oneShot); });
    const sm = { ...ctx.sessionManager, getSessionId: () => `omp-run-${i}`, getEntries: () => entries };
    const turn = { ...ctx, hasUI, sessionManager: sm };
    await handlers.get("before_agent_start")({ prompt: "p" }, turn);
    await handlers.get("before_agent_start")({ prompt: "q" }, turn);
    expect([i, marks]).toEqual([i, [want]]);
  }
}, 30_000);

// A capture that runs until the test lets it go (or gives up after 10 s), and
// that a second request leaves alone, as the real adapter's lock does.
function heldCapture(name: string) {
  const s = stub(name);
  writeFileSync(`${ROOT}/hooks/kb-capture-omp.sh`, `#!/usr/bin/env bash
cat >/dev/null
if ! mkdir "$STUB_DIR/lock" 2>/dev/null; then echo x >>"$STUB_DIR/coalesced"; exit 0; fi
echo $$ >"$STUB_DIR/script.pid"
for ((i = 0; i < 200; i++)); do
  [ -e "$STUB_DIR/go" ] && { echo landed >"$STUB_DIR/landed"; exit 0; }
  sleep 0.05
done
`);
  process.env.KB_CAPTURE_TIMEOUT_MS = "120000";
  return { ...s, go: () => writeFileSync(`${s.dir}/go`, "") };
}

test("a turn end does not wait for the capture; session_shutdown waits for the one still running", async () => {
  const s = heldCapture("stop-free");
  const handlers = makePi();
  // Returning at all is the point: the stub holds until `go`.
  await handlers.get("session_stop")({ session_file: FILE }, ctx);
  expect(s.rd("landed")).toBe("");
  expect(await until(() => s.rd("script.pid") !== "", 4_000)).toBe(true);
  let left = false;
  const p = handlers.get("session_shutdown")({}, ctx).then(() => { left = true; });
  // Its own capture returned at once (one is running) ...
  expect(await until(() => s.rd("coalesced") === "x", 4_000)).toBe(true);
  await sleep(200);
  expect(left).toBe(false); // ... and that is not the end of the wait
  s.go();
  await p;
  expect(s.rd("landed")).toBe("landed");
});

test("a compaction returns its context while the capture is still running, and the capture lands", async () => {
  const s = heldCapture("compact-free");
  const handlers = makePi();
  const out = await handlers.get("session.compacting")({}, ctx);
  expect(out.context).toContain("NOW synthetic slate line");
  expect(s.rd("landed")).toBe("");
  s.go();
  expect(await until(() => s.rd("landed") === "landed", 4_000)).toBe(true);
});

// A headless omp can be a container's main process: its exit kills the capture.
for (const [name, detach, hasUI] of [["headless", undefined, false], ["setting", "0", true]] as const) {
  test(`a turn end waits for the capture (${name})`, async () => {
    const s = heldCapture(`stop-sync-${name}`);
    if (detach !== undefined) process.env.KB_CAPTURE_STOP_DETACH = detach;
    try {
      const handlers = makePi();
      let returned = false;
      const p = handlers.get("session_stop")({ session_file: FILE }, { ...ctx, hasUI }).then(() => { returned = true; });
      expect(await until(() => s.rd("script.pid") !== "", 4_000)).toBe(true);
      await sleep(200);
      expect(returned).toBe(false);
      s.go();
      await p;
      expect(s.rd("landed")).toBe("landed");
    } finally {
      delete process.env.KB_CAPTURE_STOP_DETACH;
    }
  });
}

test("KB_CAPTURE_STOP_DETACH=1 does not wait even when headless", async () => {
  const s = heldCapture("stop-forced");
  process.env.KB_CAPTURE_STOP_DETACH = "1";
  try {
    // Returning at all is the point: the stub holds until `go`.
    await makePi().get("session_stop")({ session_file: FILE }, { ...ctx, hasUI: false });
    expect(s.rd("landed")).toBe("");
    s.go();
    expect(await until(() => s.rd("landed") === "landed", 4_000)).toBe(true);
  } finally {
    delete process.env.KB_CAPTURE_STOP_DETACH;
  }
});

test("a process that exits right after a turn still leaves a capture", async () => {
  const s = heldCapture("exit-after-turn");
  // The host leaves while the capture runs, as omp does when the 2 s of
  // session_shutdown are over.
  writeFileSync(`${ROOT}/host.ts`, `
const M: any = await import(process.env.KB_OMP_TS!);
const handlers = new Map<string, any>();
M.default({ on: (e: string, h: any) => handlers.set(e, h) });
const cwd = process.env.KB_TEST_CWD!;
const file = process.env.TMPROOT + "/session.jsonl";
const ctx = { cwd, hasUI: true, ui: { notify: () => {} }, sessionManager: { getSessionId: () => "omp-exit-sid", getCwd: () => cwd, getSessionFile: () => file } };
await handlers.get("session_stop")({ session_file: file }, ctx);
await Promise.race([handlers.get("session_shutdown")({}, ctx), new Promise((r) => setTimeout(r, 100))]);
process.exit(7);
export {};
`);
  const host = Bun.spawn([process.execPath, "run", `${ROOT}/host.ts`], { env: { ...process.env }, stdout: "ignore", stderr: "ignore" });
  expect(await host.exited).toBe(7);
  expect(s.rd("landed")).toBe(""); // it had not finished when its host left
  s.go();
  expect(await until(() => s.rd("landed") === "landed", 4_000)).toBe(true);
});
TS

if ( cd "$TMPROOT" && HOME="$TMPROOT" PATH="$TMPROOT/bin:$PATH" KB_OMP_TS="$OMP_TS" bun test "$TMPROOT/capture-lifecycle.test.ts" ) >"$TMPROOT/bun.log" 2>&1; then
  ok "bun test: owned spawn, TERM-then-group-KILL on timeout, abort = stop waiting (capture lands, still bounded), turn end and compaction do not wait, shutdown does"
else
  bad "bun test failed"
  sed -n '1,80p' "$TMPROOT/bun.log"
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/bun.log" | sed 's/^/        /'

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
