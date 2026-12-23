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
# `dispatch show <id>` cats $KB_FAKE_SHOW_DIR/<id>.json; `dispatch claim <id>`
# answers (ONCE) the JSON in $KB_FAKE_CLAIM_DIR/<id>.json, else exits 3;
# `dispatch report` answers {}. Every call also lands in $KB_FAKE_DIR/ts.log
# with a microsecond clock (the backoff test reads spawn times from it). The
# slate verbs just idle / answer empty so the slate child can coexist.
#
# Each log line is ONE write. The extension starts the slate child and the
# dispatch probe in the same tick, so two fakes append to the same file at
# once: a line assembled from several writes gets the other process's bytes
# in the middle of it, and every `startsWith("CALL ...")` the scenarios count
# on then misses both calls.
mkdir -p "$TMPROOT/bin"
cat >"$TMPROOT/bin/kb" <<'FAKE'
#!/usr/bin/env bash
printf -v argv ' %s' "$@"
printf 'CALL%s\n' "$argv" >>"$KB_FAKE_LOG"
ts="${EPOCHREALTIME:-}"; ts="${ts/./}"; [ -n "$ts" ] || ts="$(date +%s)000000"
printf '%s %s %s\n' "$ts" "${1:-}" "${2:-}" >>"$KB_FAKE_DIR/ts.log"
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
      claim)
        f="$KB_FAKE_CLAIM_DIR/${3:-none}.json"
        if [ -f "$f" ]; then cat "$f"; rm -f "$f"; exit 0; fi
        echo '{"error":"cannot be claimed","exit":3}'; exit 3
        ;;
      report) echo '{}'; exit 0 ;;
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

export KB_HOOKS_TEST=1 # without it the extension ignores KB_HOOKS_DIR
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
import { readFileSync, existsSync, mkdirSync, writeFileSync } from "node:fs";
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
export function makePi(opts: { sendThrows?: boolean } = {}) {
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
    sendMessage: (m: any, o: any) => {
      if (opts.sendThrows) throw new Error("synthetic send failure");
      sent.push({ m, o });
    },
    sendUserMessage: () => {},
  });
  return { handlers, sent };
}
/** What the fake `claim` answers (once) for an act: the daemon's composed text. */
export function seedClaim(id: string, text: string) {
  const dir = process.env.KB_FAKE_CLAIM_DIR!;
  mkdirSync(dir, { recursive: true });
  writeFileSync(`${dir}/${id}.json`, JSON.stringify({ id, text }));
}
/** `[microsecond clock, verb, subverb]` of every fake `kb` call, oldest first. */
export const tsLog = (): [number, string, string][] =>
  existsSync(`${process.env.KB_FAKE_DIR}/ts.log`)
    ? readFileSync(`${process.env.KB_FAKE_DIR}/ts.log`, "utf8").split("\n").filter(Boolean)
        .map((l) => { const [t, a, b] = l.split(" "); return [Number(t), a, b ?? ""] as [number, string, string]; })
    : [];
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

test("no seam: nothing is sent, one debug line, no act text in it", async () => {
  const t = io(true);
  expect(await M.dispatchDeliver(act, null, t.io)).toBe("no-seam");
  expect(t.sent).toEqual([]);
  expect(t.debug.length).toBe(1);
  expect(t.debug[0]).not.toContain("SYNTHETIC");
});

const CLAIMED = "[kb-dispatch d-9 from operator]\nSYNTHETIC-CLAIMED-TEXT";

test("fake seam: a refused claim sends nothing and reports nothing", async () => {
  const t = io(true);
  const reports: any[] = [];
  const r = await M.dispatchDeliver(act, { claim: () => null, report: (...a: any[]) => reports.push(a) }, t.io);
  expect(r).toBe("not-claimed");
  expect(t.sent).toEqual([]);
  expect(reports).toEqual([]);
  // A claim that throws is a refused claim.
  const r2 = await M.dispatchDeliver(act, { claim: () => { throw new Error("x"); }, report: () => {} }, t.io);
  expect(r2).toBe("not-claimed");
  expect(t.sent).toEqual([]);
});

test("fake seam: claim first, send the CLAIMED text once, then report; idle vs busy options", async () => {
  for (const idle of [true, false]) {
    const t = io(idle);
    const order: string[] = [];
    const seam = {
      claim: (id: string) => { order.push(`claim ${id}`); return CLAIMED; },
      report: (id: string, o: string, r?: string) => { order.push(`report ${id} ${o} ${r ?? "-"} after ${t.sent.length} sends`); },
    };
    expect(await M.dispatchDeliver(act, seam, t.io)).toBe("sent");
    expect(order).toEqual(["claim d-9", "report d-9 delivered - after 1 sends"]);
    expect(t.sent.length).toBe(1);
    // The daemon-composed text, NOT the scrubbed text `show` carried.
    expect(t.sent[0].m).toEqual({
      customType: "kb-dispatch",
      content: CLAIMED,
      display: true,
      attribution: "agent",
    });
    expect(t.sent[0].o).toEqual(idle ? { triggerTurn: true } : { triggerTurn: false, deliverAs: "followUp" });
    expect(t.debug).toEqual([]);
  }
});

test("fake seam: a throwing send reports failed with send-error and sends nothing more", async () => {
  const reports: any[] = [];
  const seam = { claim: () => CLAIMED, report: (...a: any[]) => { reports.push(a); } };
  const boom = { idle: () => true, send: () => { throw new Error("synthetic"); }, debug: () => {} };
  expect(await M.dispatchDeliver(act, seam, boom)).toBe("send-failed");
  expect(reports).toEqual([["d-9", "failed", "send-error"]]);
  const unsupported = { idle: () => true, send: () => { const e: any = new Error("none"); e.kbDispatchReason = "unsupported"; throw e; }, debug: () => {} };
  reports.length = 0;
  expect(await M.dispatchDeliver(act, seam, unsupported)).toBe("send-failed");
  expect(reports).toEqual([["d-9", "failed", "unsupported"]]);
});

test("fake seam: a send that returns a rejecting promise reports failed, never delivered", async () => {
  const reports: any[] = [];
  const seam = { claim: () => CLAIMED, report: (...a: any[]) => { reports.push(a); } };
  const rejects = { idle: () => true, send: () => Promise.reject(new Error("synthetic")), debug: () => {} };
  expect(await M.dispatchDeliver(act, seam, rejects)).toBe("send-failed");
  expect(reports).toEqual([["d-9", "failed", "send-error"]]);
});

// ---- DISP33: an approved interrupt ------------------------------------------
function ioI(idleSeq: boolean[], opts: { abort?: "ok" | "none" | "throws" } = {}) {
  const log: string[] = [];
  let i = 0;
  const idle = () => {
    const v = idleSeq[Math.min(i, idleSeq.length - 1)];
    i++;
    return v;
  };
  const base: any = {
    idle,
    send: (m: any, o: any) => { log.push(`send ${JSON.stringify(o)}`); },
    debug: () => {},
    sleep: async () => { log.push("sleep"); },
  };
  if (opts.abort !== "none") {
    base.abort = () => {
      log.push("abort");
      if (opts.abort === "throws") throw new Error("synthetic abort failure");
    };
  }
  return { log, io: base };
}
const INT = { claim: () => ({ text: CLAIMED, interrupt: true }) };

test("interrupt: abort runs BEFORE the send, then it sends as a new turn (never steer)", async () => {
  const reports: any[] = [];
  const t = ioI([false, false, true]);
  const seam = { ...INT, report: (...a: any[]) => { reports.push(a); } };
  expect(await M.dispatchDeliver(act, seam, t.io)).toBe("sent");
  expect(t.log[0]).toBe("abort");
  expect(t.log.filter((l) => l.startsWith("send")).length).toBe(1);
  expect(t.log.indexOf("abort")).toBeLessThan(t.log.findIndex((l) => l.startsWith("send")));
  expect(t.log[t.log.length - 1]).toBe(`send ${JSON.stringify({ triggerTurn: true })}`);
  expect(JSON.stringify(t.log)).not.toMatch(/steer|followUp/);
  expect(reports).toEqual([["d-9", "delivered"]]);
});

test("interrupt: an idle session at claim time gets a plain send, no abort", async () => {
  const t = ioI([true]);
  expect(await M.dispatchDeliver(act, { ...INT, report: () => {} }, t.io)).toBe("sent");
  expect(t.log).toEqual([`send ${JSON.stringify({ triggerTurn: true })}`]);
});

test("interrupt: no abort API reports failed interrupt-unsupported and sends nothing", async () => {
  const reports: any[] = [];
  const t = ioI([false], { abort: "none" });
  expect(await M.dispatchDeliver(act, { ...INT, report: (...a: any[]) => { reports.push(a); } }, t.io)).toBe("send-failed");
  expect(reports).toEqual([["d-9", "failed", "interrupt-unsupported"]]);
  expect(t.log).toEqual([]);
  // The wiring's own abort throws this reason when ctx.abort is missing.
  const reports2: any[] = [];
  const t2 = ioI([false]);
  t2.io.abort = () => { const e: any = new Error("none"); e.kbDispatchReason = "interrupt-unsupported"; throw e; };
  expect(await M.dispatchDeliver(act, { ...INT, report: (...a: any[]) => { reports2.push(a); } }, t2.io)).toBe("send-failed");
  expect(reports2).toEqual([["d-9", "failed", "interrupt-unsupported"]]);
  expect(t2.log).toEqual([]);
});

test("interrupt: a session that never goes idle reports not-idle after the 3 s window and sends nothing", async () => {
  const reports: any[] = [];
  const t = ioI([false]);
  expect(await M.dispatchDeliver(act, { ...INT, report: (...a: any[]) => { reports.push(a); } }, t.io)).toBe("send-failed");
  expect(reports).toEqual([["d-9", "failed", "not-idle"]]);
  expect(t.log.filter((l) => l === "sleep").length).toBe(M.DISPATCH_IDLE_WAIT_MS / M.DISPATCH_IDLE_POLL_MS);
  expect(t.log.some((l) => l.startsWith("send"))).toBe(false);
});

test("interrupt: a throwing abort reports send-error and sends nothing", async () => {
  const reports: any[] = [];
  const t = ioI([false], { abort: "throws" });
  expect(await M.dispatchDeliver(act, { ...INT, report: (...a: any[]) => { reports.push(a); } }, t.io)).toBe("send-failed");
  expect(reports).toEqual([["d-9", "failed", "send-error"]]);
  expect(t.log.some((l) => l.startsWith("send"))).toBe(false);
});

test("interrupt: a plain act (bare string or no flag) never aborts, even when busy", async () => {
  for (const claim of [() => CLAIMED, () => ({ text: CLAIMED }), () => ({ text: CLAIMED, interrupt: false })]) {
    const t = ioI([false]);
    expect(await M.dispatchDeliver(act, { claim, report: () => {} }, t.io)).toBe("sent");
    expect(t.log).toEqual([`send ${JSON.stringify({ triggerTurn: false, deliverAs: "followUp" })}`]);
  }
});

test("interrupt: the watch stream accepts kind interrupt, and the claim answer carries the flag", () => {
  expect(M.dispatchWatchLine(line({ kind: "interrupt" }), SID)).toEqual({ id: "d-1", kind: "interrupt" });
  expect(M.dispatchActFromShow(show({ kind: "interrupt" }), SID, "d-1")?.kind).toBe("interrupt");
  expect(M.dispatchClaimAnswer(JSON.stringify({ id: "d-3", text: "T", interrupt: true }), "d-3")).toEqual({ text: "T", interrupt: true });
  expect(M.dispatchClaimAnswer(JSON.stringify({ id: "d-3", text: "T" }), "d-3")).toEqual({ text: "T", interrupt: false });
  // Only a literal true counts.
  expect(M.dispatchClaimAnswer(JSON.stringify({ id: "d-3", text: "T", interrupt: "true" }), "d-3")?.interrupt).toBe(false);
  expect(M.dispatchClaimAnswer(JSON.stringify({ id: "d-3", text: "T", interrupt: 1 }), "d-3")?.interrupt).toBe(false);
});

test("interrupt: the real seam keeps a bare string for plain acts and {text, interrupt} for an interrupt", async () => {
  const mk = (stdout: string) => M.makeDispatchSeam("s-1", async () => ({ code: 0, stdout }));
  expect(await mk(JSON.stringify({ id: "d-3", text: "T" })).claim("d-3")).toBe("T");
  expect(await mk(JSON.stringify({ id: "d-3", text: "T", interrupt: true })).claim("d-3")).toEqual({ text: "T", interrupt: true });
});

test("fake seam: a bad act id is refused before any claim", async () => {
  const t = io(true);
  let claimed = 0;
  const r = await M.dispatchDeliver({ ...act, id: "d-1;rm" }, { claim: () => { claimed++; return CLAIMED; }, report: () => {} }, t.io);
  expect(r).toBe("refused");
  expect(claimed).toBe(0);
  expect(t.sent).toEqual([]);
});

test("claim and report argv, and the claim answer's shape", () => {
  expect(M.dispatchClaimArgs("d-3", "s-1")).toEqual(["dispatch", "claim", "d-3", "--session", "s-1", "--json"]);
  expect(M.dispatchReportArgs("d-3", "s-1", "delivered"))
    .toEqual(["dispatch", "report", "d-3", "--session", "s-1", "--outcome", "delivered", "--json"]);
  expect(M.dispatchReportArgs("d-3", "s-1", "failed", "not-idle"))
    .toEqual(["dispatch", "report", "d-3", "--session", "s-1", "--outcome", "failed", "--reason", "not-idle", "--json"]);
  expect(M.dispatchReportArgs("d-3", "s-1", "failed"))
    .toEqual(["dispatch", "report", "d-3", "--session", "s-1", "--outcome", "failed", "--reason", "extension-failed", "--json"]);
  const ok = JSON.stringify({ id: "d-3", text: "T" });
  expect(M.dispatchClaimText(ok, "d-3")).toBe("T");
  expect(M.dispatchClaimText(ok, "d-4")).toBeNull();
  for (const bad of ["", "nope", "{}", JSON.stringify({ id: "d-3" }), JSON.stringify({ id: "d-3", text: "  " }),
    JSON.stringify({ id: "d-3", text: 7 }), JSON.stringify({ error: "x", exit: 3 }),
    JSON.stringify({ id: "d-3", text: "x".repeat(300_000) })]) {
    expect(M.dispatchClaimText(bad, "d-3")).toBeNull();
  }
});

test("the real seam shells out to kb only; a failing claim is null, a report never throws", async () => {
  const seen: string[][] = [];
  let answer = { code: 0, stdout: JSON.stringify({ id: "d-3", text: "CLAIMED-TEXT" }) };
  const seam = M.makeDispatchSeam("s-1", async (args: string[]) => { seen.push(args); return answer; });
  expect(await seam.claim("d-3")).toBe("CLAIMED-TEXT");
  await seam.report("d-3", "delivered");
  await seam.report("d-3", "failed", "send-error");
  expect(seen.map((a) => a.slice(0, 3).join(" "))).toEqual(["dispatch claim d-3", "dispatch report d-3", "dispatch report d-3"]);
  answer = { code: 3, stdout: JSON.stringify({ error: "refused", exit: 3 }) };
  expect(await seam.claim("d-3")).toBeNull();
  const boom = M.makeDispatchSeam("s-1", async () => { throw new Error("spawn failed"); });
  expect(await boom.claim("d-3")).toBeNull();
  await boom.report("d-3", "delivered"); // does not throw
  // A bad id or session id never reaches kb.
  seen.length = 0;
  expect(await seam.claim("d-3;rm")).toBeNull();
  expect(await M.makeDispatchSeam("bad id", async (a: string[]) => { seen.push(a); return answer; }).claim("d-3")).toBeNull();
  expect(seen).toEqual([]);
});

test("the first backoff delay is injectable, validated, and defaults to 5 s", () => {
  expect(M.dispatchBackoffStartMs({})).toBe(5_000);
  expect(M.dispatchBackoffStartMs({ KB_DISPATCH_BACKOFF_MS: "150" })).toBe(150);
  for (const bad of ["0", "-5", "abc", "1.5", "60001", ""]) {
    expect(M.dispatchBackoffStartMs({ KB_DISPATCH_BACKOFF_MS: bad })).toBe(5_000);
  }
});

test("the watch line buffer is bounded: an over-long partial line is dropped, never a torn tail", () => {
  const st = { buf: "", skipping: false };
  const good = JSON.stringify({ id: "d-1", kind: "send", state: "queued" });
  expect(M.dispatchFeed(st, `${good}\n`)).toEqual([good]);
  // 1 MiB with no newline, in 64 KiB chunks: nothing is emitted and the
  // buffer never grows past the cap plus one chunk.
  const chunk = "x".repeat(65_536);
  let peak = 0;
  for (let i = 0; i < 16; i++) {
    expect(M.dispatchFeed(st, chunk)).toEqual([]);
    peak = Math.max(peak, st.buf.length);
  }
  expect(peak).toBeLessThanOrEqual(M.DISPATCH_LINE_CAP + 65_536);
  expect(st.buf.length).toBe(0);
  // The rest of the torn line is skipped up to its newline, then a good line parses.
  expect(M.dispatchFeed(st, `tail-of-the-torn-line\n${good}\n`)).toEqual([good]);
  expect(st.skipping).toBe(false);
  // A line split across chunks still joins.
  expect(M.dispatchFeed(st, good.slice(0, 10))).toEqual([]);
  expect(M.dispatchFeed(st, `${good.slice(10)}\n`)).toEqual([good]);
  // One chunk holding an over-long line and then a good one drops only the long one.
  expect(M.dispatchFeed(st, `${"y".repeat(300_000)}\n${good}\n`)).toEqual([good]);
});
TS

# ---- scenario: dispatch on, a mixed stream ----------------------------------
cat >"$TMPROOT/on.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, SID, calls, count, until, alive, out, restoreStderr, seedClaim } from "./common";
import { readFileSync } from "node:fs";

test("one child, exact argv, beside the slate child; claim once per deliverable act; delivered once and reported", async () => {
  // What the daemon would hand over (composed: marker line, then the raw text).
  seedClaim("d-1", "[kb-dispatch d-1 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT one");
  seedClaim("d-7", "[kb-dispatch d-7 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT seven");
  const { handlers, sent } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => count(`CALL dispatch report d-7 --session ${SID} --outcome delivered --json`) >= 1)).toBe(true);
  expect(await until(() => count(`CALL dispatch report d-1 --session ${SID} --outcome delivered --json`) >= 1)).toBe(true);
  await Bun.sleep(1_500); // let any (wrong) extra fetch, claim or send land
  const log = calls();
  expect(log.filter((l) => l.startsWith("CALL dispatch watch"))).toEqual([`CALL dispatch watch --json --session ${SID}`]);
  expect(log.filter((l) => l.startsWith("CALL dispatch ls"))).toEqual(["CALL dispatch ls --json --limit 1"]);
  expect(log.some((l) => l.startsWith("CALL slate watch --json --harness omp"))).toBe(true);
  // d-1 appears three times in the stream: one fetch. d-2 (fetch says delivered)
  // is fetched but yields nothing; d-3 self, d-4 start, d-5 stop, d-6 other
  // session, d-8 pending are never fetched.
  const shows = log.filter((l) => l.startsWith("CALL dispatch show")).sort();
  expect(shows).toEqual(["CALL dispatch show d-1 --json", "CALL dispatch show d-2 --json", "CALL dispatch show d-7 --json"]);
  // One claim per deliverable act, never one for d-2; one report each.
  expect(log.filter((l) => l.startsWith("CALL dispatch claim")).sort()).toEqual([
    `CALL dispatch claim d-1 --session ${SID} --json`,
    `CALL dispatch claim d-7 --session ${SID} --json`,
  ]);
  expect(log.filter((l) => l.startsWith("CALL dispatch report")).sort()).toEqual([
    `CALL dispatch report d-1 --session ${SID} --outcome delivered --json`,
    `CALL dispatch report d-7 --session ${SID} --outcome delivered --json`,
  ]);
  // Delivered once each, with the CLAIMED text (not the scrubbed `show` text).
  expect(sent.map((x: any) => x.m.content).sort()).toEqual([
    "[kb-dispatch d-1 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT one",
    "[kb-dispatch d-7 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT seven",
  ]);
  for (const x of sent) {
    expect(x.m.customType).toBe("kb-dispatch");
    expect(x.o).toEqual({ triggerTurn: true });
  }
  // Under KB_DISPATCH_DEBUG=1 the extension still says nothing about act text.
  expect(out.join("\n")).not.toContain("SYNTHETIC");
  expect(out.filter((l) => l.includes("[kb-dispatch]"))).toEqual([]);
  const pid = Number(readFileSync(`${process.env.KB_FAKE_DIR}/dwatch.pid`, "utf8"));
  expect(alive(pid)).toBe(true);
  await handlers.get("session_shutdown")({}, ctx);
  expect(await until(() => !alive(pid), 4_000)).toBe(true);
  restoreStderr();
  // The waits above are bounded by `until`, so the test's own limit has to
  // cover them: bun's 5 s default would end a slow run before they can.
}, 40_000);
TS

# ---- scenario: the send throws -> reported failed, nothing delivered --------
cat >"$TMPROOT/failsend.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, SID, calls, count, until, out, seedClaim } from "./common";

test("a throwing sendMessage reports failed with send-error and never delivered", async () => {
  seedClaim("d-1", "[kb-dispatch d-1 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT one");
  seedClaim("d-7", "[kb-dispatch d-7 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT seven");
  const { handlers, sent } = makePi({ sendThrows: true });
  await handlers.get("session_start")({}, ctx);
  const failed = (id: string) => `CALL dispatch report ${id} --session ${SID} --outcome failed --reason send-error --json`;
  expect(await until(() => count(failed("d-1")) >= 1 && count(failed("d-7")) >= 1)).toBe(true);
  await Bun.sleep(500);
  expect(calls().filter((l) => l.startsWith("CALL dispatch report")).length).toBe(2);
  expect(calls().some((l) => l.includes("--outcome delivered"))).toBe(false);
  expect(sent).toEqual([]);
  expect(out.join("\n")).not.toContain("SYNTHETIC");
  await handlers.get("session_shutdown")({}, ctx);
}, 30_000);
TS

# ---- scenario: a 1 MiB newline-free burst in the watch stream ---------------
cat >"$TMPROOT/bigline.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, SID, calls, count, until, seedClaim } from "./common";

test("an over-long torn line is dropped and the next good line is still delivered", async () => {
  seedClaim("d-1", "[kb-dispatch d-1 from omp session other (claimed)]\nSYNTHETIC-CLAIM-TEXT one");
  const { handlers, sent } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => count(`CALL dispatch report d-1 --session ${SID} --outcome delivered --json`) >= 1)).toBe(true);
  expect(sent.length).toBe(1);
  // Exactly one fetch: the torn burst was never parsed as an act.
  expect(calls().filter((l) => l.startsWith("CALL dispatch show"))).toEqual(["CALL dispatch show d-1 --json"]);
  await handlers.get("session_shutdown")({}, ctx);
}, 30_000);
TS

# ---- scenario: no debug flag -> not one line --------------------------------
cat >"$TMPROOT/nodebug.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, calls, count, until, out } from "./common";

test("a refused claim sends nothing, and without KB_DISPATCH_DEBUG nothing at all is logged", async () => {
  const { handlers, sent } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => count("CALL dispatch claim d-7") >= 1)).toBe(true);
  await Bun.sleep(500);
  // Every claim is refused by the (fake) daemon: nothing sent, nothing reported.
  expect(count("CALL dispatch claim d-1")).toBe(1);
  expect(count("CALL dispatch report")).toBe(0);
  expect(sent).toEqual([]);
  expect(out).toEqual([]);
  await handlers.get("session_shutdown")({}, ctx);
}, 30_000);
TS

# ---- scenario: the child dies -> backoff restart, re-probe, stop on shutdown -
# KB_DISPATCH_BACKOFF_MS=400 makes the first delay 400 ms (default 5 s); the
# claims are read from the fake `kb`'s own microsecond clock, so nothing here
# depends on how fast the extension reacts: the second delay must be at least
# 200 ms longer than the first (it doubles to 800 ms) and the loop must stop.
cat >"$TMPROOT/die.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { makePi, ctx, count, until, tsLog } from "./common";

const watches = () => tsLog().filter(([, a, b]) => a === "dispatch" && b === "watch").map(([t]) => t);
const probes = () => tsLog().filter(([, a, b]) => a === "dispatch" && b === "ls").map(([t]) => t);

test("a dying child restarts with a doubling backoff (not tight), re-probing first, and shutdown stops the loop", async () => {
  const { handlers } = makePi();
  await handlers.get("session_start")({}, ctx);
  expect(await until(() => watches().length >= 3, 20_000)).toBe(true);
  const [t1, t2, t3] = watches();
  const gap1 = (t2 - t1) / 1000; // ms
  const gap2 = (t3 - t2) / 1000;
  // Not a tight loop: the first restart waits the (injected) 400 ms.
  expect(gap1).toBeGreaterThanOrEqual(350);
  // The backoff DOUBLES: the second wait is 800 ms against the first 400 ms,
  // so it is at least 200 ms longer and at least 1.5 x the base delay.
  expect(gap2 - gap1).toBeGreaterThanOrEqual(200);
  expect(gap2).toBeGreaterThanOrEqual(600);
  // Re-probed before EVERY respawn: a probe landed between each pair of spawns.
  const ls = probes();
  expect(ls.some((t) => t > t1 && t < t2)).toBe(true);
  expect(ls.some((t) => t > t2 && t < t3)).toBe(true);
  // Shutdown ends the loop: the next restart would have been 1600 ms away.
  await handlers.get("session_shutdown")({}, ctx);
  const n = count("CALL dispatch watch");
  await Bun.sleep(2_500);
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
  // Wait for the expected probes to LAND (poll, generous cap), never a fixed
  // sleep: how long the fake `kb` takes to start is the machine's business.
  expect(await until(() => count("CALL dispatch ls") >= probes, 15_000)).toBe(true);
  // More session_starts inside the 5-minute window must not re-probe. They are
  // spread over the settle window so that some arrive AFTER the probe has
  // answered: one that arrives while it is still in flight is skipped because
  // a probe is running, which never consults the window this test guards.
  // A (wrong) re-probe from any of them lands inside the same window.
  for (let i = 0; i < 5; i++) {
    await handlers.get("session_start")({}, ctx);
    await Bun.sleep(200);
  }
  expect(count("CALL dispatch watch")).toBe(0);
  expect(count("CALL dispatch show")).toBe(0);
  expect(count("CALL dispatch ls")).toBe(probes);
  expect(sent).toEqual([]);
  expect(out).toEqual([]);
  await handlers.get("session_shutdown")({}, ctx);
  expect(calls().some((l) => l.includes("dispatch watch"))).toBe(false);
}, 40_000);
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

LAST_RUN_DIR=""
# run_scenario <file> <logfile> [VAR=val ...]
run_scenario() {
  local file="$1" log="$2"; shift 2
  # mktemp, not $RANDOM: two scenarios that drew the same number shared one
  # call log, and the counts of the second included the first one's calls.
  local dir
  dir="$(mktemp -d "$TMPROOT/run-XXXXXX")" || return 1
  LAST_RUN_DIR="$dir"
  mkdir -p "$dir/claim"
  ( cd "$TMPROOT" && env HOME="$TMPROOT" PATH="$TMPROOT/bin:$PATH" \
      KB_OMP_TS="$OMP_TS" KB_FAKE_DIR="$dir" KB_FAKE_LOG="$dir/calls.log" \
      KB_FAKE_CLAIM_DIR="$dir/claim" \
      KB_FAKE_SHOW_DIR="$TMPROOT/show" KB_FAKE_WATCH_FILE="$TMPROOT/watch.jsonl" \
      "$@" bun test "$file" ) >"$log" 2>&1
}

# What the fake `kb` recorded in the scenario that just failed, printed beside
# the bun output: a count that is off by one is only explained by the calls.
show_calls() {
  [ -f "$LAST_RUN_DIR/calls.log" ] || return 0
  echo "        fake kb calls:"
  sed -n '1,60p' "$LAST_RUN_DIR/calls.log" | sed 's/^/        /'
}

if run_scenario "$TMPROOT/pure.test.ts" "$TMPROOT/pure.log" KB_FAKE_LOG="$TMPROOT/pure-calls.log"; then
  ok "bun test: argv, env gate, marker goldens, watch filter, fetch validation, plan, seam delivery, line buffer"
else
  bad "bun test (pure helpers) failed"; sed -n '1,80p' "$TMPROOT/pure.log"
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/pure.log" | sed 's/^/        /'

if run_scenario "$TMPROOT/on.test.ts" "$TMPROOT/on.log" KB_FAKE_DISPATCH=on KB_DISPATCH_DEBUG=1; then
  ok "bun test: one watch child beside the slate child, one claim per act, delivered once with the claimed text and reported"
else
  bad "bun test (dispatch on) failed"; sed -n '1,80p' "$TMPROOT/on.log"; show_calls
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/on.log" | sed 's/^/        /'

if run_scenario "$TMPROOT/failsend.test.ts" "$TMPROOT/failsend.log" KB_FAKE_DISPATCH=on; then
  ok "bun test: a throwing send reports failed (send-error), never delivered"
else
  bad "bun test (failing send) failed"; sed -n '1,80p' "$TMPROOT/failsend.log"; show_calls
fi

# A 1 MiB newline-free burst, a newline, then one good line.
{ head -c 1048576 /dev/zero | tr '\0' 'x'; printf '\n'; act_line d-1 send queued "$SIDV" other; } >"$TMPROOT/watch-big.jsonl"
if run_scenario "$TMPROOT/bigline.test.ts" "$TMPROOT/bigline.log" KB_FAKE_DISPATCH=on \
     KB_FAKE_WATCH_FILE="$TMPROOT/watch-big.jsonl"; then
  ok "bun test: an over-long torn watch line is dropped, the next good line is delivered"
else
  bad "bun test (big line) failed"; sed -n '1,80p' "$TMPROOT/bigline.log"; show_calls
fi

if run_scenario "$TMPROOT/nodebug.test.ts" "$TMPROOT/nodebug.log" KB_FAKE_DISPATCH=on; then
  ok "bun test: a refused claim sends and reports nothing, no debug flag, no output"
else
  bad "bun test (no debug) failed"; sed -n '1,60p' "$TMPROOT/nodebug.log"; show_calls
fi

if run_scenario "$TMPROOT/die.test.ts" "$TMPROOT/die.log" KB_FAKE_DISPATCH=on KB_FAKE_WATCH_DIE=1 KB_DISPATCH_BACKOFF_MS=400; then
  ok "bun test: backoff restart doubles, re-probes before each respawn, stopped at shutdown"
else
  bad "bun test (child dies) failed"; sed -n '1,60p' "$TMPROOT/die.log"; show_calls
fi

noop() { # label probes env...
  local label="$1" probes="$2"; shift 2
  if run_scenario "$TMPROOT/noop.test.ts" "$TMPROOT/noop-$label.log" KB_EXPECT_PROBES="$probes" "$@"; then
    ok "bun test: strict no-op - $label"
  else
    bad "bun test (no-op $label) failed"; sed -n '1,60p' "$TMPROOT/noop-$label.log"; show_calls
  fi
}
noop "dispatch off (404)" 1 KB_FAKE_DISPATCH=off
noop "daemon down" 1 KB_FAKE_DISPATCH=down
noop "inside kb-term (KB_TERM_ID set)" 0 KB_FAKE_DISPATCH=on KB_TERM_ID=t-synthetic-1
noop "KB_DISPATCH=0" 0 KB_FAKE_DISPATCH=on KB_DISPATCH=0

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
