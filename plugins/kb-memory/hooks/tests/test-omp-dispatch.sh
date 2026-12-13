#!/usr/bin/env bash
# test-omp-dispatch.sh - kb-omp.ts's dispatch extension channel (DISP34).
#
# Hermetic by construction, same three fences as test-omp-slate.sh: a FAKE
# `kb` first on PATH that records its argv and never opens a socket, HOME at
# the temp root (whichBin prefers ~/.local/bin/kb), and KB_HOOKS_DIR at no-op
# stubs. Fixtures are synthetic; no transcript is read.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-dispatch.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
OMP_TS="$HOOKS_DIR/kb-omp.ts"

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

echo "== kb-omp.ts dispatch channel (DISP34) =="

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  echo "passed=0 failed=0 skipped=1"
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-dispatch-test.XXXXXX")"
cleanup() {
  # Reap any fake child a failed test left behind.
  for f in "$TMPROOT"/*/dwatch.pid; do
    [ -f "$f" ] && kill "$(cat "$f")" 2>/dev/null
  done
  rm -rf "$TMPROOT"
}
trap cleanup EXIT

mkdir -p "$TMPROOT/hooks"
for h in kb-recall.sh kb-wake.sh kb-beat.sh kb-beat-throttle.sh \
         kb-capture-omp.sh kb-distill-nudge-omp.sh; do
  printf '#!/usr/bin/env bash\ncat >/dev/null 2>&1\nexit 0\n' >"$TMPROOT/hooks/$h"
  chmod +x "$TMPROOT/hooks/$h"
done

# The fake kb. `dispatch ls` is the probe (KB_FAKE_DISPATCH: on | off | down);
# `dispatch watch` prints the scenario file's lines, records its pid and idles;
# `dispatch show <id>` cats $KB_FAKE_SHOW_DIR/<id>.json. The slate verbs just
# idle / answer empty so the slate child can coexist.
mkdir -p "$TMPROOT/bin"
cat >"$TMPROOT/bin/kb" <<'FAKE'
#!/usr/bin/env bash
{ printf 'CALL'; printf ' %s' "$@"; printf '\n'; } >>"$KB_FAKE_LOG"
case "${1:-}" in
  dispatch)
    case "${2:-}" in
      ls)
        case "${KB_FAKE_DISPATCH:-on}" in
          on) echo '{"items":[]}'; exit 0 ;;
          off) echo "the dispatch tier is not enabled on this daemon" >&2; exit 1 ;;
          *) echo "daemon not reachable" >&2; exit 1 ;;
        esac
        ;;
      watch)
        echo $$ >"$KB_FAKE_DIR/dwatch.pid"
        if [ "${KB_FAKE_WATCH_DIE:-}" = "1" ]; then exit 1; fi
        [ -f "$KB_FAKE_WATCH_FILE" ] && cat "$KB_FAKE_WATCH_FILE"
        exec sleep 60
        ;;
      show)
        f="$KB_FAKE_SHOW_DIR/${3:-none}.json"
        [ -f "$f" ] && { cat "$f"; exit 0; }
        echo "unknown act" >&2; exit 2
        ;;
    esac
    exit 0
    ;;
  slate)
    case "${2:-}" in
      watch) exec sleep 60 ;;
      delta) echo '{"text":"","head_seq":0}'; exit 0 ;;
    esac
    exit 0
    ;;
esac
echo "unexpected: $*" >&2
exit 1
FAKE
chmod +x "$TMPROOT/bin/kb"

export KB_HOOKS_DIR="$TMPROOT/hooks"
export KB_TEST_CWD="$TMPROOT/repo"
mkdir -p "$KB_TEST_CWD"

if bun build "$OMP_TS" --target=bun --outfile "$TMPROOT/bundle.js" >"$TMPROOT/build.log" 2>&1; then
  ok "kb-omp.ts parses and bundles (bun build)"
else
  bad "kb-omp.ts does not parse"
  sed -n '1,20p' "$TMPROOT/build.log"
  echo "passed=$PASS failed=$FAIL"
  exit 1
fi

# ---- shared prelude imported by every scenario file -------------------------
cat >"$TMPROOT/common.ts" <<'TS'
import { readFileSync, existsSync } from "node:fs";
export const M: any = await import(process.env.KB_OMP_TS!);
export const SID = "omp-session-dispatch-1";
export const CWD = process.env.KB_TEST_CWD!;
export const ctx: any = {
  cwd: CWD,
  hasUI: false,
  isIdle: () => (globalThis as any).__idle !== false,
  sessionManager: { getSessionId: () => SID, getCwd: () => CWD, getSessionFile: () => "" },
};
/** Everything the extension writes to console / stderr while a scenario runs. */
export const out: string[] = [];
for (const k of ["log", "error", "warn", "debug", "info"] as const) {
  (console as any)[k] = (...a: any[]) => out.push(a.map(String).join(" "));
}
const realWrite = process.stderr.write.bind(process.stderr);
(process.stderr as any).write = (s: any) => { out.push(String(s)); return true; };
export const restoreStderr = () => { (process.stderr as any).write = realWrite; };
export function makePi() {
  const chain: any = {};
  chain.optional = () => chain;
  chain.describe = () => chain;
  chain.nullable = () => chain;
  const z: any = {
    object: (o: any) => ({ ...chain, shape: o }),
    string: () => chain, number: () => chain, boolean: () => chain, array: () => chain,
  };
  const handlers = new Map<string, any>();
  const sent: any[] = [];
  M.default({
    zod: z,
    on: (e: string, h: any) => handlers.set(e, h),
    registerTool: () => {},
    registerCommand: () => {},
    registerFlag: () => {},
    getFlag: () => undefined,
    appendEntry: () => {},
    sendMessage: (m: any, o: any) => sent.push({ m, o }),
    sendUserMessage: () => {},
  });
  return { handlers, sent };
}
export const calls = (): string[] =>
  existsSync(process.env.KB_FAKE_LOG!) ? readFileSync(process.env.KB_FAKE_LOG!, "utf8").split("\n").filter(Boolean) : [];
export const count = (prefix: string) => calls().filter((l) => l.startsWith(prefix)).length;
export async function until(pred: () => boolean, ms = 15_000) {
  const end = Date.now() + ms;
  while (Date.now() < end && !pred()) await Bun.sleep(100);
  return pred();
}
export const alive = (pid: number) => { try { process.kill(pid, 0); return true; } catch { return false; } };
TS

# ---- pure helpers + the delivery function with a fake seam ------------------
cat >"$TMPROOT/pure.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { M } from "./common";

const SID = "omp-session-dispatch-1";
const line = (o: any) => JSON.stringify({
  id: "d-1", kind: "send", state: "queued",
  to: { session_id: SID, harness: "omp" },
  actor: { kind: "session", id: "other-session", harness: "claude" },
  text: "SYNTHETIC-ACT-TEXT", ...o,
});

test("the watch argv is the one child's exact argv", () => {
  expect(M.dispatchWatchArgs("s-1")).toEqual(["dispatch", "watch", "--json", "--session", "s-1"]);
});

test("env gate: KB_DISPATCH=0 and KB_TERM_ID each switch the channel off", () => {
  expect(M.dispatchEnvAllows({})).toBe(true);
  expect(M.dispatchEnvAllows({ KB_DISPATCH: "1" })).toBe(true);
  expect(M.dispatchEnvAllows({ KB_DISPATCH: "0" })).toBe(false);
  expect(M.dispatchEnvAllows({ KB_TERM_ID: "t-1" })).toBe(false);
});

test("marker grammar equals the daemon's golden strings", () => {
  expect(M.dispatchMarker("d-4", { kind: "operator" })).toBe("[kb-dispatch d-4 from operator]");
  expect(M.dispatchMarker("d-4", { kind: "session", id: "s-1", harness: "omp" }))
    .toBe("[kb-dispatch d-4 from omp session s-1 (claimed)]");
  expect(M.dispatchMarker("d-4", { kind: "session", id: "s-1", harness: "x y;" }))
    .toBe("[kb-dispatch d-4 from unknown session s-1 (claimed)]");
  expect(M.dispatchMarker("d-4", { kind: "unknown" })).toBe("[kb-dispatch d-4 from unknown (claimed)]");
  expect(M.dispatchMarker("d-4", { kind: "session", id: "bad id;", harness: "omp" }))
    .toBe("[kb-dispatch d-4 from unknown (claimed)]");
  // A bad act id refuses delivery outright.
  for (const bad of ["a;b", "a$(id)", "a b", "", "a\nb", "a".repeat(129)]) {
    expect(M.dispatchMarker(bad, { kind: "operator" })).toBeNull();
  }
});

test("only a queued, foreign, non-start/stop act addressed to this session is a hit", () => {
  expect(M.dispatchWatchLine(line({}), SID)).toEqual({ id: "d-1", kind: "send" });
  for (const kind of ["send", "resume", "ask", "reply", "answer"]) {
    expect(M.dispatchWatchLine(line({ kind }), SID)?.kind).toBe(kind);
  }
  for (const kind of ["start", "stop", "approve", "rule", "policy"]) {
    expect(M.dispatchWatchLine(line({ kind }), SID)).toBeNull();
  }
  for (const state of ["pending-operator", "delivered", "seen", "refused:denied", "cancelled"]) {
    expect(M.dispatchWatchLine(line({ state }), SID)).toBeNull();
  }
  expect(M.dispatchWatchLine(line({ to: { session_id: "elsewhere" } }), SID)).toBeNull();
  expect(M.dispatchWatchLine(line({ to: { term_id: "t-1" } }), SID)).toBeNull();
  // No self-direction.
  expect(M.dispatchWatchLine(line({ actor: { kind: "session", id: SID } }), SID)).toBeNull();
  expect(M.dispatchWatchLine("not json", SID)).toBeNull();
  expect(M.dispatchWatchLine("", SID)).toBeNull();
  expect(M.dispatchWatchLine(line({}), "")).toBeNull();
});

test("the watch line's own text is never part of a hit", () => {
  expect(JSON.stringify(M.dispatchWatchLine(line({}), SID))).not.toContain("SYNTHETIC");
});

const show = (o: any) => JSON.stringify({
  id: "d-1", kind: "send", state: "queued",
  to: { session_id: SID }, actor: { kind: "session", id: "other-session", harness: "claude" },
  body: { scrubbed: "SYNTHETIC-ACT-TEXT" }, ...o,
});

test("fetch-time validation: not queued / not ours / wrong id / oversize deliver nothing", () => {
  expect(M.dispatchActFromShow(show({}), SID, "d-1")).toEqual({
    id: "d-1", kind: "send", body: "SYNTHETIC-ACT-TEXT",
    from: { kind: "session", id: "other-session", harness: "claude" },
  });
  for (const state of ["pending-operator", "delivered", "seen", "refused:blocked", "cancelled", "ended"]) {
    expect(M.dispatchActFromShow(show({ state }), SID, "d-1")).toBeNull();
  }
  expect(M.dispatchActFromShow(show({ to: { session_id: "x" } }), SID, "d-1")).toBeNull();
  expect(M.dispatchActFromShow(show({}), SID, "d-2")).toBeNull();
  expect(M.dispatchActFromShow(show({ kind: "stop" }), SID, "d-1")).toBeNull();
  expect(M.dispatchActFromShow(show({ body: { scrubbed: "" } }), SID, "d-1")).toBeNull();
  expect(M.dispatchActFromShow(show({ body: { scrubbed: "x".repeat(70_000) } }), SID, "d-1")).toBeNull();
  expect(M.dispatchActFromShow("nope", SID, "d-1")).toBeNull();
});

test("delivery plan: idle starts a turn, busy queues after the turn, never steer", () => {
  expect(M.dispatchDeliveryPlan({ idle: true, kind: "send" }))
    .toEqual({ method: "sendMessage", triggerTurn: true });
  expect(M.dispatchDeliveryPlan({ idle: false, kind: "send" }))
    .toEqual({ method: "sendMessage", triggerTurn: false, deliverAs: "followUp" });
  for (const idle of [true, false]) for (const kind of ["send", "resume", "ask", "reply", "answer"]) {
    expect(JSON.stringify(M.dispatchDeliveryPlan({ idle, kind }))).not.toMatch(/steer|aside|nextTurn/);
  }
});

const act = { id: "d-9", kind: "send", body: "SYNTHETIC-ACT-TEXT", from: { kind: "operator" } };
function io(idle: boolean) {
  const sent: any[] = [];
  const debug: string[] = [];
  return { sent, debug, io: { idle: () => idle, send: (m: any, o: any) => sent.push({ m, o }), debug: (l: string) => debug.push(l) } };
}

test("no seam on main: nothing is sent, one debug line, no act text in it", async () => {
  expect(M.dispatchSeam()).toBeNull();
  const t = io(true);
  expect(await M.dispatchDeliver(act, M.dispatchSeam(), t.io)).toBe("no-seam");
  expect(t.sent).toEqual([]);
  expect(t.debug.length).toBe(1);
  expect(t.debug[0]).not.toContain("SYNTHETIC");
});

test("fake seam: a refused claim sends nothing", async () => {
  const t = io(true);
  const reports: any[] = [];
  const r = await M.dispatchDeliver(act, { claim: () => false, report: (...a: any[]) => reports.push(a) }, t.io);
  expect(r).toBe("not-claimed");
  expect(t.sent).toEqual([]);
  expect(reports).toEqual([]);
});

test("fake seam: claim first, send once, then report; idle vs busy options", async () => {
  for (const idle of [true, false]) {
    const t = io(idle);
    const order: string[] = [];
    const seam = {
      claim: (id: string) => { order.push(`claim ${id}`); return true; },
      report: (id: string, o: string) => { order.push(`report ${id} ${o} after ${t.sent.length} sends`); },
    };
    expect(await M.dispatchDeliver(act, seam, t.io)).toBe("sent");
    expect(order).toEqual(["claim d-9", "report d-9 delivered after 1 sends"]);
    expect(t.sent.length).toBe(1);
    expect(t.sent[0].m).toEqual({
      customType: "kb-dispatch",
      content: "[kb-dispatch d-9 from operator]\nSYNTHETIC-ACT-TEXT",
      display: true,
      attribution: "agent",
    });
    expect(t.sent[0].o).toEqual(idle ? { triggerTurn: true } : { triggerTurn: false, deliverAs: "followUp" });
    expect(t.debug).toEqual([]);
  }
});

test("fake seam: a bad act id is refused before any claim", async () => {
  const t = io(true);
  let claimed = 0;
  const r = await M.dispatchDeliver({ ...act, id: "d-1;rm" }, { claim: () => { claimed++; return true; }, report: () => {} }, t.io);
  expect(r).toBe("refused");
  expect(claimed).toBe(0);
  expect(t.sent).toEqual([]);
});
TS

# ---- scenario: dispatch on, a mixed stream ----------------------------------
cat >"$TMPROOT/on.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, SID, calls, count, until, alive, out, restoreStderr } from "./common";
import { readFileSync } from "node:fs";

test("one child, exact argv, beside the slate child; one fetch per deliverable act; nothing delivered", async () => {
  const { handlers, sent } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => count("CALL dispatch show d-7") >= 1)).toBe(true);
  await Bun.sleep(1_500); // let any (wrong) extra fetch land
  const log = calls();
  expect(log.filter((l) => l.startsWith("CALL dispatch watch"))).toEqual([`CALL dispatch watch --json --session ${SID}`]);
  expect(log.filter((l) => l.startsWith("CALL dispatch ls"))).toEqual(["CALL dispatch ls --json --limit 1"]);
  expect(log.some((l) => l.startsWith("CALL slate watch --json --harness omp"))).toBe(true);
  // d-1 appears three times in the stream: one fetch. d-2 (fetch says delivered)
  // is fetched but yields nothing; d-3 self, d-4 start, d-5 stop, d-6 other
  // session, d-8 pending are never fetched.
  const shows = log.filter((l) => l.startsWith("CALL dispatch show")).sort();
  expect(shows).toEqual(["CALL dispatch show d-1 --json", "CALL dispatch show d-2 --json", "CALL dispatch show d-7 --json"]);
  // No seam on main: nothing sent into the session, one debug line per delivered-eligible act.
  expect(sent).toEqual([]);
  const dbg = out.filter((l) => l.includes("[kb-dispatch]"));
  expect(dbg.length).toBe(2);
  expect(out.join("\n")).not.toContain("SYNTHETIC-ACT-TEXT");
  const pid = Number(readFileSync(`${process.env.KB_FAKE_DIR}/dwatch.pid`, "utf8"));
  expect(alive(pid)).toBe(true);
  await handlers.get("session_shutdown")({}, ctx);
  expect(await until(() => !alive(pid), 4_000)).toBe(true);
  restoreStderr();
});
TS

# ---- scenario: no debug flag -> not one line --------------------------------
cat >"$TMPROOT/nodebug.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, calls, count, until, out } from "./common";

test("without KB_DISPATCH_DEBUG nothing at all is logged or sent", async () => {
  const { handlers, sent } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => count("CALL dispatch show d-7") >= 1)).toBe(true);
  await Bun.sleep(500);
  expect(sent).toEqual([]);
  expect(out).toEqual([]);
  await handlers.get("session_shutdown")({}, ctx);
});
TS

# ---- scenario: the child dies -> backoff restart, re-probe, stop on shutdown -
cat >"$TMPROOT/die.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, count, until } from "./common";

test("a dying child restarts with backoff (not tight), re-probing first, and shutdown stops the loop", async () => {
  const { handlers } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => count("CALL dispatch watch") >= 1)).toBe(true);
  await Bun.sleep(2_500);
  expect(count("CALL dispatch watch")).toBe(1); // 5 s backoff has not elapsed
  expect(await until(() => count("CALL dispatch watch") >= 2, 12_000)).toBe(true);
  expect(count("CALL dispatch ls")).toBeGreaterThanOrEqual(2); // probed again before respawning
  await handlers.get("session_shutdown")({}, ctx);
  const n = count("CALL dispatch watch");
  await Bun.sleep(11_000); // would have been the next (doubled) restart
  expect(count("CALL dispatch watch")).toBe(n);
}, 40_000);
TS

# ---- scenario: no-op (dispatch off / daemon down / kb-term / KB_DISPATCH=0) -
cat >"$TMPROOT/noop.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, calls, count, until, out } from "./common";

const probes = Number(process.env.KB_EXPECT_PROBES);

test("a strict no-op: no child, no output, probe count as expected, never a tight re-probe", async () => {
  const { handlers, sent } = makePi();
  await handlers.get("session_start")({}, ctx);
  // The slate child proves the extension is alive and the log is being written.
  expect(await until(() => count("CALL slate watch") >= 1)).toBe(true);
  await Bun.sleep(1_500);
  // A second session_start inside the 5-minute window must not re-probe.
  await handlers.get("session_start")({}, ctx);
  await Bun.sleep(500);
  expect(count("CALL dispatch watch")).toBe(0);
  expect(count("CALL dispatch show")).toBe(0);
  expect(count("CALL dispatch ls")).toBe(probes);
  expect(sent).toEqual([]);
  expect(out).toEqual([]);
  await handlers.get("session_shutdown")({}, ctx);
  expect(calls().some((l) => l.includes("dispatch watch"))).toBe(false);
});
TS

# ---- the fixtures for the stream scenarios ----------------------------------
mkdir -p "$TMPROOT/show"
act_line() { # id kind state to actor-id
  printf '{"id":"%s","kind":"%s","state":"%s","to":{"session_id":"%s","harness":"omp"},"actor":{"kind":"session","id":"%s","harness":"claude"},"text":"SYNTHETIC-ACT-TEXT %s"}\n' "$1" "$2" "$3" "$4" "$5" "$1"
}
SIDV="omp-session-dispatch-1"
{
  act_line d-1 send queued "$SIDV" other
  act_line d-1 send queued "$SIDV" other
  act_line d-1 send queued "$SIDV" other
  act_line d-2 send queued "$SIDV" other
  act_line d-3 send queued "$SIDV" "$SIDV"
  act_line d-4 start queued "$SIDV" other
  act_line d-5 stop queued "$SIDV" other
  act_line d-6 send queued someone-else other
  act_line d-7 ask queued "$SIDV" other
  act_line d-8 send pending-operator "$SIDV" other
} >"$TMPROOT/watch.jsonl"
show_json() { # id state
  printf '{"id":"%s","kind":"send","state":"%s","to":{"session_id":"%s"},"actor":{"kind":"session","id":"other","harness":"claude"},"body":{"scrubbed":"SYNTHETIC-ACT-TEXT %s"}}\n' "$1" "$2" "$SIDV" "$1" >"$TMPROOT/show/$1.json"
}
show_json d-1 queued
show_json d-2 delivered
show_json d-7 queued

# run_scenario <file> <logfile> [VAR=val ...]
run_scenario() {
  local file="$1" log="$2"; shift 2
  local dir="$TMPROOT/run-$$-$RANDOM"
  mkdir -p "$dir"
  ( cd "$TMPROOT" && env HOME="$TMPROOT" PATH="$TMPROOT/bin:$PATH" \
      KB_OMP_TS="$OMP_TS" KB_FAKE_DIR="$dir" KB_FAKE_LOG="$dir/calls.log" \
      KB_FAKE_SHOW_DIR="$TMPROOT/show" KB_FAKE_WATCH_FILE="$TMPROOT/watch.jsonl" \
      "$@" bun test "$file" ) >"$log" 2>&1
}

if run_scenario "$TMPROOT/pure.test.ts" "$TMPROOT/pure.log" KB_FAKE_LOG="$TMPROOT/pure-calls.log"; then
  ok "bun test: argv, env gate, marker goldens, watch filter, fetch validation, plan, seam delivery"
else
  bad "bun test (pure helpers) failed"; sed -n '1,80p' "$TMPROOT/pure.log"
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/pure.log" | sed 's/^/        /'

if run_scenario "$TMPROOT/on.test.ts" "$TMPROOT/on.log" KB_FAKE_DISPATCH=on KB_DISPATCH_DEBUG=1; then
  ok "bun test: one watch child beside the slate child, fetch-per-act dedupe, no-seam sends nothing"
else
  bad "bun test (dispatch on) failed"; sed -n '1,80p' "$TMPROOT/on.log"
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/on.log" | sed 's/^/        /'

if run_scenario "$TMPROOT/nodebug.test.ts" "$TMPROOT/nodebug.log" KB_FAKE_DISPATCH=on; then
  ok "bun test: no debug flag, no output"
else
  bad "bun test (no debug) failed"; sed -n '1,60p' "$TMPROOT/nodebug.log"
fi

if run_scenario "$TMPROOT/die.test.ts" "$TMPROOT/die.log" KB_FAKE_DISPATCH=on KB_FAKE_WATCH_DIE=1; then
  ok "bun test: backoff restart with re-probe, stopped at shutdown"
else
  bad "bun test (child dies) failed"; sed -n '1,60p' "$TMPROOT/die.log"
fi

noop() { # label probes env...
  local label="$1" probes="$2"; shift 2
  if run_scenario "$TMPROOT/noop.test.ts" "$TMPROOT/noop-$label.log" KB_EXPECT_PROBES="$probes" "$@"; then
    ok "bun test: strict no-op - $label"
  else
    bad "bun test (no-op $label) failed"; sed -n '1,60p' "$TMPROOT/noop-$label.log"
  fi
}
noop "dispatch off (404)" 1 KB_FAKE_DISPATCH=off
noop "daemon down" 1 KB_FAKE_DISPATCH=down
noop "inside kb-term (KB_TERM_ID set)" 0 KB_FAKE_DISPATCH=on KB_TERM_ID=t-synthetic-1
noop "KB_DISPATCH=0" 0 KB_FAKE_DISPATCH=on KB_DISPATCH=0

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
