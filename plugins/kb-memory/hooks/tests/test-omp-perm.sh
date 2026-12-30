#!/usr/bin/env bash
# test-omp-perm.sh - kb-omp.ts's omp permission capture (DISP44): tool
# approvals, and plan reviews through the same seam.
#
# Hermetic: the daemon is an in-process Bun.serve fake on a spare port, the
# hooks dir holds no-op stubs (kb-beat.sh logs its argv), HOME is the temp
# root, and ctx.resolveToolApproval / ctx.resolvePlanReview are recording
# fakes. Fixtures are synthetic; no transcript is read and nothing talks to a
# real daemon.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-perm.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
OMP_TS="$HOOKS_DIR/kb-omp.ts"

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

echo "== kb-omp.ts permission capture (DISP44) =="

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  echo "passed=0 failed=0 skipped=1"
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-perm-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT

mkdir -p "$TMPROOT/hooks" "$TMPROOT/.config/kb" "$TMPROOT/repo"
for h in kb-recall.sh kb-wake.sh kb-beat-throttle.sh kb-capture-omp.sh kb-distill-nudge-omp.sh; do
  printf '#!/usr/bin/env bash\ncat >/dev/null 2>&1\nexit 0\n' >"$TMPROOT/hooks/$h"
  chmod +x "$TMPROOT/hooks/$h"
done
# The blocked beat is how the board learns the session needs the human: log it.
cat >"$TMPROOT/hooks/kb-beat.sh" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$KB_BEAT_LOG"
cat >/dev/null 2>&1
exit 0
STUB
chmod +x "$TMPROOT/hooks/kb-beat.sh"
printf 'SYNTH-TOKEN-1\n' >"$TMPROOT/.config/kb/token"

export KB_HOOKS_TEST=1 # without it the extension ignores KB_HOOKS_DIR
export KB_HOOKS_DIR="$TMPROOT/hooks"
export KB_TEST_CWD="$TMPROOT/repo"
export KB_BEAT_LOG="$TMPROOT/beats.log"
: >"$KB_BEAT_LOG"

if bun build "$OMP_TS" --target=bun --outfile "$TMPROOT/bundle.js" >"$TMPROOT/build.log" 2>&1; then
  ok "kb-omp.ts parses and bundles (bun build)"
else
  bad "kb-omp.ts does not parse"
  sed -n '1,20p' "$TMPROOT/build.log"
  echo "passed=$PASS failed=$FAIL"
  exit 1
fi

cat >"$TMPROOT/perm.test.ts" <<'TS'
import { afterAll, beforeEach, expect, test } from "bun:test";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const M: any = await import(process.env.KB_OMP_TS!);
const SID = "omp-session-perm-1";
const CWD = process.env.KB_TEST_CWD!;

const out: string[] = [];
for (const k of ["log", "error", "warn", "debug", "info"] as const) {
  (console as any)[k] = (...a: any[]) => out.push(a.map(String).join(" "));
}

type Req = { method: string; path: string; auth: string | null; body: string };
const reqs: Req[] = [];
// What the fake daemon answers: the POST status and the poll states, in order
// (the last one repeats).
// `denyMessage` rides a `deny` reply as the operator's message, like the real route.
const daemon = { postStatus: 202, polls: ["pending"] as string[], pollStatus: 200, giveupState: "gone", denyMessage: "", i: 0 };
const reply = (state: string) =>
  Response.json({ state, ...(state === "deny" && daemon.denyMessage ? { message: daemon.denyMessage } : {}) });
const srv = Bun.serve({
  port: 0,
  async fetch(req) {
    const u = new URL(req.url);
    const body = req.method === "POST" ? await req.text() : "";
    reqs.push({ method: req.method, path: u.pathname + u.search, auth: req.headers.get("authorization"), body });
    if (req.method === "POST" && u.pathname === "/api/dispatch/perm") {
      if (daemon.postStatus !== 202) return new Response(null, { status: daemon.postStatus });
      return Response.json({ id: "d-7", state: "pending-operator" }, { status: 202 });
    }
    if (req.method === "POST" && u.pathname === "/api/dispatch/perm/d-7/giveup") {
      return reply(daemon.giveupState);
    }
    if (req.method === "GET" && u.pathname === "/api/dispatch/perm/d-7") {
      if (daemon.pollStatus !== 200) return new Response(null, { status: daemon.pollStatus });
      return reply(daemon.polls[Math.min(daemon.i++, daemon.polls.length - 1)]);
    }
    return new Response(null, { status: 404 });
  },
});
afterAll(() => srv.stop(true));

const resolves: [string, any][] = [];
let resolveImpl: (id: string, d: any) => any = () => true;
// Every argument of every ctx.resolvePlanReview call, exactly as passed.
const planResolves: any[][] = [];
let planResolveImpl: () => any = () => true;
const mkCtx = (over: any = {}): any => ({
  cwd: CWD,
  hasUI: false,
  isIdle: () => true,
  sessionManager: { getSessionId: () => SID, getCwd: () => CWD, getSessionFile: () => "" },
  resolveToolApproval: (id: string, d: any) => {
    resolves.push([id, d]);
    return resolveImpl(id, d);
  },
  resolvePlanReview: (...a: any[]) => {
    planResolves.push(a);
    return planResolveImpl();
  },
  ...over,
});

let flags: Record<string, any> = {};
const sent: any[][] = [];
const warned: string[] = [];
function makePi() {
  const handlers = new Map<string, any>();
  M.default({
    zod: undefined,
    on: (e: string, h: any) => handlers.set(e, h),
    registerTool: () => {},
    registerCommand: () => {},
    registerFlag: () => {},
    getFlag: (n: string) => flags[n],
    appendEntry: () => {},
    sendMessage: (...a: any[]) => sent.push(a),
    sendUserMessage: () => {},
    logger: { warn: (m: string) => warned.push(m) },
  });
  return handlers;
}

const evt = (over: any = {}) => ({
  type: "tool_approval_requested",
  approvalId: "appr-1",
  toolName: "bash",
  toolCallId: "tc-1",
  approvalMode: "always-ask",
  prompt: { full: "FULL-PROMPT-SECRET", compact: "Command: echo hi", session: "s" },
  answerable: true,
  input: { command: "echo hi" },
  ...over,
});

const REVIEW = "3f2b8c1e-0d4a-4b6f-9a57-1c2d3e4f5a6b";
// Everything but the title is a marker that must never leave the process.
const PLAN_MARKERS = ["PLAN-BODY-MARKER", "PLAN-PATH-MARKER", "OPTION-LABEL-MARKER", "TIER-ROLE-MARKER", "TIER-MODEL-MARKER", REVIEW];
const planEvt = (over: any = {}) => ({
  type: "plan_review_requested",
  reviewId: REVIEW,
  sessionId: SID,
  title: "Refactor the loader",
  planFilePath: "local://PLAN-PATH-MARKER.md",
  planContent: "PLAN-BODY-MARKER step one\nstep two",
  options: [
    { id: "execute", label: "OPTION-LABEL-MARKER execute", disabled: false },
    { id: "compact", label: "OPTION-LABEL-MARKER compact", disabled: false },
    { id: "keep", label: "OPTION-LABEL-MARKER keep", disabled: false },
    { id: "refine", label: "OPTION-LABEL-MARKER refine", disabled: false },
    { id: "save", label: "OPTION-LABEL-MARKER save", disabled: false },
  ],
  tiers: [
    { role: "TIER-ROLE-MARKER", provider: "p", model: "TIER-MODEL-MARKER" },
    { role: "default", provider: "p", model: "m" },
  ],
  ...over,
});
const planDone = (over: any = {}) => ({ type: "plan_review_resolved", reviewId: REVIEW, sessionId: SID, choice: "execute", by: "local", ...over });

const EMOJI = "\u{1F600}";
// JSON.stringify writes a lone surrogate as a \ud... escape (a whole pair stays
// raw), and the daemon's JSON parser refuses that escape: the request is lost.
const LONE_ESCAPE = /\\ud[89a-f][0-9a-f]{2}/i;
const loneSurrogate = (s: string) => /[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/.test(s);

const until = async (pred: () => boolean, ms = 15_000) => {
  const end = Date.now() + ms;
  while (Date.now() < end && !pred()) await Bun.sleep(25);
  return pred();
};
const posts = () => reqs.filter((r) => r.method === "POST" && r.path === "/api/dispatch/perm");
const giveups = () => reqs.filter((r) => r.path.endsWith("/giveup"));
const SAVED = { ...process.env };

beforeEach(() => {
  reqs.length = 0;
  resolves.length = 0;
  planResolves.length = 0;
  sent.length = 0;
  out.length = 0;
  resolveImpl = () => true;
  planResolveImpl = () => true;
  flags = {};
  Object.assign(daemon, { postStatus: 202, polls: ["pending"], pollStatus: 200, giveupState: "gone", denyMessage: "", i: 0 });
  for (const k of ["KB_PERM", "KB_PERM_OMP", "KB_PERM_WAIT_SECS", "KB_PERM_POLL_SECS", "KB_TERM_DAEMON_URL", "KB_TERM_TOKEN_FILE"]) delete process.env[k];
  process.env.KB_DAEMON_URL = `http://127.0.0.1:${srv.port}`;
  process.env.HOME = process.env.KB_FAKE_HOME!;
  // The token file lives under XDG_CONFIG_HOME when the runner sets it.
  process.env.XDG_CONFIG_HOME = `${process.env.KB_FAKE_HOME}/.config`;
});

test("pure: env gates, wait and poll clamps", () => {
  expect(M.permEnvAllows({})).toBe(true);
  expect(M.permEnvAllows({ KB_PERM: "0" })).toBe(false);
  expect(M.permEnvAllows({ KB_PERM_OMP: "0" })).toBe(false);
  expect(M.permWaitSecs({})).toBe(120);
  expect(M.permWaitSecs({ KB_PERM_WAIT_SECS: "1" })).toBe(5);
  expect(M.permWaitSecs({ KB_PERM_WAIT_SECS: "9999" })).toBe(300);
  expect(M.permWaitSecs({ KB_PERM_WAIT_SECS: "abc" })).toBe(120);
  expect(M.permPollSecs({})).toBe(1);
  expect(M.permPollSecs({ KB_PERM_POLL_SECS: "99" })).toBe(5);
});

test("pure: the body is JSON only, hostile arguments stay inside it, strings are capped, prompt.full is never read", () => {
  const hostile = "$(id)\n'\"; rm -rf / `x` --flag";
  const r = M.permRequestBody(SID, evt({ input: { command: hostile, long: "a".repeat(5000) } }), 120);
  const b = JSON.parse(r.text);
  expect(b.session_id).toBe(SID);
  expect(b.tool_name).toBe("bash");
  expect(b.harness).toBe("omp");
  expect(b.wait_secs).toBe(120);
  expect(b.tool_input.command).toBe(hostile);
  expect(b.tool_input.long.length).toBe(2000);
  expect(r.text).not.toContain("FULL-PROMPT-SECRET");
  // No `input`: only the short compact line stands in; never prompt.full.
  const c = JSON.parse(M.permRequestBody(SID, evt({ input: undefined }), 120).text);
  expect(c.tool_input).toBe("Command: echo hi");
  const none = JSON.parse(M.permRequestBody(SID, evt({ input: undefined, prompt: { full: "X" } }), 120).text);
  expect(none.tool_input).toEqual({});
  // Many wide values: only the start of each is sent.
  const wide: Record<string, string> = {};
  for (let i = 0; i < 40; i++) wide["k" + i] = "z".repeat(2000);
  const w = M.permRequestBody(SID, evt({ input: wide }), 120);
  expect(Buffer.byteLength(w.text)).toBeLessThanOrEqual(16 * 1024);
  // An untouched body carries no flag; every cut path sets it.
  expect(b.truncated).toBe(true); // `long` was cut above
  expect(JSON.parse(M.permRequestBody(SID, evt({ input: { command: "echo hi" } }), 120).text).truncated).toBeUndefined();
  const flagged = (input: any) => JSON.parse(M.permRequestBody(SID, evt({ input }), 120).text).truncated;
  // PERMCARD: a long command arrives whole; any other value stops at 2000.
  expect(flagged({ command: "x".repeat(16001) })).toBe(true);
  const longCmd = JSON.parse(M.permRequestBody(SID, evt({ input: { command: "x".repeat(16000) } }), 120).text);
  expect(longCmd.tool_input.command.length).toBe(16000);
  expect(longCmd.truncated).toBeUndefined();
  expect(flagged({ note: "x".repeat(2001) })).toBe(true);
  expect(flagged({ list: Array.from({ length: 51 }, (_, i) => i) })).toBe(true);
  expect(flagged({ ["k".repeat(65)]: "v" })).toBe(true);
  expect(flagged({ a: { b: { c: { d: "deep" } } } })).toBe(true);
  expect(JSON.parse(w.text).truncated).toBe(true); // the slim fallback
  const tl = JSON.parse(M.permRequestBody(SID, evt({ input: undefined, prompt: { compact: "c".repeat(2500) } }), 120).text);
  expect(tl.truncated).toBe(true);
  expect(M.permRequestBody("bad sid;", evt(), 120)).toBeNull();
  expect(M.permRequestBody(SID, evt({ toolName: "" }), 120)).toBeNull();
  expect(M.permRequestBody(SID, undefined, 120)).toBeNull();
});

test("allow -> resolveToolApproval(id, 'once') exactly once, bearer sent, blocked beat first, never 'session'", async () => {
  daemon.polls = ["pending", "allow"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(resolves).toEqual([["appr-1", "once"]]);
  expect(posts()).toHaveLength(1);
  expect(posts()[0].auth).toBe("Bearer SYNTH-TOKEN-1");
  // Exact, key set included: the daemon refuses a body with a field it does not know.
  const b = JSON.parse(posts()[0].body);
  expect(b).toEqual({
    session_id: SID,
    tool_name: "bash",
    tool_input: { command: "echo hi" },
    harness: "omp",
    wait_secs: 120,
  });
  expect(Object.keys(b).sort()).toEqual(["harness", "session_id", "tool_input", "tool_name", "wait_secs"]);
  expect(Object.keys(b.tool_input)).toEqual(["command"]);
  expect(readFileSync(process.env.KB_BEAT_LOG!, "utf8")).toContain("omp blocked");
  expect(giveups()).toHaveLength(0);
  expect(out).toEqual([]);
}, 20_000);

test("deny -> resolveToolApproval(id, 'deny') exactly once", async () => {
  daemon.polls = ["deny"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(resolves).toEqual([["appr-1", "deny"]]);
}, 20_000);

// omp 19.8.16 and later: the resolver takes the reason as a third argument.
const withReason = (calls: any[][]) =>
  mkCtx({
    resolveToolApproval: (id: string, d: any, o: any) => {
      calls.push(o === undefined ? [id, d] : [id, d, o]);
      return true;
    },
  });

test("deny with a message: the reason goes with the answer, and nothing is sent beside it", async () => {
  daemon.polls = ["deny"];
  daemon.denyMessage = "use the staging copy";
  const got: any[][] = [];
  await makePi().get("tool_approval_requested")(evt(), withReason(got));
  expect(await until(() => got.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(got).toEqual([["appr-1", "deny", { reason: "use the staging copy" }]]);
  expect(sent).toEqual([]);
}, 20_000);

test("allow, and a deny without a message, pass no reason", async () => {
  for (const [state, answer] of [["allow", "once"], ["deny", "deny"]]) {
    daemon.polls = [state];
    daemon.i = 0;
    const got: any[][] = [];
    await makePi().get("tool_approval_requested")(evt(), withReason(got));
    expect(await until(() => got.length >= 1)).toBe(true);
    await Bun.sleep(300);
    expect(got).toEqual([["appr-1", answer]]);
  }
  expect(sent).toEqual([]);
}, 20_000);

test("an older omp gets the reason as one steering message, only when the deny was taken", async () => {
  daemon.polls = ["deny"];
  daemon.denyMessage = "use the staging copy";
  await makePi().get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => sent.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(resolves).toEqual([["appr-1", "deny"]]);
  expect(sent).toHaveLength(1);
  expect(sent[0][0].content).toContain("use the staging copy");
  expect(sent[0][1]).toEqual({ triggerTurn: false, deliverAs: "steer" });
  expect(out).toEqual([]);
  // The person at the terminal was first: the reason is about nothing.
  sent.length = 0;
  resolves.length = 0;
  daemon.i = 0;
  resolveImpl = () => false;
  await makePi().get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(sent).toEqual([]);
}, 20_000);

test("the human answered first: tool_approval_resolved stops the watch, giveup is sent, nothing is resolved", async () => {
  daemon.polls = ["pending"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => reqs.some((r) => r.method === "GET"))).toBe(true);
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", approvalId: "appr-1", toolCallId: "tc-1", approved: true, by: "local" }, mkCtx());
  expect(await until(() => giveups().length >= 1)).toBe(true);
  daemon.polls = ["allow"];
  await Bun.sleep(1_500);
  expect(resolves).toEqual([]);
  expect(giveups()).toHaveLength(1);
}, 20_000);

test("a resolved event for a different approval does not stop the watch", async () => {
  daemon.polls = ["pending", "pending", "allow"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", approvalId: "other" }, mkCtx());
  expect(await until(() => resolves.length >= 1)).toBe(true);
  expect(resolves).toEqual([["appr-1", "once"]]);
}, 20_000);

test("timeout: no resolve, giveup sent, returns within the bound", async () => {
  process.env.KB_PERM_WAIT_SECS = "5";
  daemon.polls = ["pending"];
  const t0 = Date.now();
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(Date.now() - t0).toBeLessThan(1_000); // the handler itself never waits
  expect(await until(() => giveups().length >= 1, 12_000)).toBe(true);
  expect(Date.now() - t0).toBeLessThan(9_000);
  expect(resolves).toEqual([]);
}, 20_000);

test("a last-second tap returned by the giveup is still applied at the deadline", async () => {
  process.env.KB_PERM_WAIT_SECS = "5";
  daemon.polls = ["pending"];
  daemon.giveupState = "allow";
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1, 12_000)).toBe(true);
  expect(resolves).toEqual([["appr-1", "once"]]);
}, 20_000);

test("a poll error whose giveup reply carries a tap applies that one answer; a bare gone applies nothing", async () => {
  daemon.pollStatus = 500;
  daemon.giveupState = "deny";
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1)).toBe(true);
  expect(resolves).toEqual([["appr-1", "deny"]]);
  expect(giveups()).toHaveLength(1);
}, 20_000);

test("a command over the cap is posted with truncated: true", async () => {
  daemon.polls = ["gone"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt({ input: { command: "echo " + "a".repeat(17000) } }), mkCtx());
  expect(await until(() => posts().length >= 1)).toBe(true);
  const b = JSON.parse(posts()[0].body);
  expect(b.truncated).toBe(true);
  expect(b.tool_input.command.length).toBe(16000);
});

test("the slim 16 KiB fallback is posted with truncated: true", async () => {
  daemon.polls = ["gone"];
  const wide: Record<string, string> = {};
  for (let i = 0; i < 40; i++) wide["k" + i] = "z".repeat(2000);
  const h = makePi();
  await h.get("tool_approval_requested")(evt({ input: wide }), mkCtx());
  expect(await until(() => posts().length >= 1)).toBe(true);
  expect(JSON.parse(posts()[0].body).truncated).toBe(true);
});

test("an untouched command is posted without the flag", async () => {
  daemon.polls = ["gone"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt({ input: { command: "echo hi" } }), mkCtx());
  expect(await until(() => posts().length >= 1)).toBe(true);
  expect(JSON.parse(posts()[0].body).truncated).toBeUndefined();
});

test("a gone request: giveup, no resolve", async () => {
  daemon.polls = ["gone"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => giveups().length >= 1)).toBe(true);
  expect(resolves).toEqual([]);
}, 20_000);

for (const [label, status] of [["feature off (404)", 404], ["pause (503)", 503], ["hands-off (409)", 409]] as const) {
  test(`${label}: omp keeps its own prompt - nothing resolved, nothing polled, nothing printed`, async () => {
    daemon.postStatus = status;
    const h = makePi();
    await h.get("tool_approval_requested")(evt(), mkCtx());
    expect(await until(() => posts().length >= 1)).toBe(true);
    await Bun.sleep(400);
    expect(reqs.filter((r) => r.method === "GET")).toHaveLength(0);
    expect(giveups()).toHaveLength(0);
    expect(resolves).toEqual([]);
    expect(out).toEqual([]);
  });
}

test("a poll error (500) stops with giveup and no resolve", async () => {
  daemon.pollStatus = 500;
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => giveups().length >= 1)).toBe(true);
  expect(resolves).toEqual([]);
});

test("an unreachable daemon is a silent no-op", async () => {
  process.env.KB_DAEMON_URL = "http://127.0.0.1:1";
  const h = makePi();
  await h.get("tool_approval_requested")(evt(), mkCtx());
  await Bun.sleep(700);
  expect(reqs).toEqual([]);
  expect(resolves).toEqual([]);
  expect(out).toEqual([]);
});

test("every off-switch and gate is a silent no-op", async () => {
  const cases: [string, () => void, any, any][] = [
    ["KB_PERM=0", () => { process.env.KB_PERM = "0"; }, evt(), mkCtx()],
    ["KB_PERM_OMP=0", () => { process.env.KB_PERM_OMP = "0"; }, evt(), mkCtx()],
    ["--kb-off", () => { flags["kb-off"] = true; }, evt(), mkCtx()],
    ["sub-agent", () => {}, evt(), mkCtx({ agent: { kind: "sub" } })],
    ["not answerable", () => {}, evt({ answerable: false }), mkCtx()],
    ["answerable missing", () => {}, evt({ answerable: undefined }), mkCtx()],
    ["bad approval id", () => {}, evt({ approvalId: "a b;$(id)" }), mkCtx()],
    ["no approval id", () => {}, evt({ approvalId: undefined }), mkCtx()],
    ["no session id", () => {}, evt(), mkCtx({ sessionManager: { getSessionId: () => "", getCwd: () => CWD, getSessionFile: () => "" } })],
    ["no resolver on ctx", () => {}, evt(), mkCtx({ resolveToolApproval: undefined })],
  ];
  for (const [label, arm, e, c] of cases) {
    reqs.length = 0;
    flags = {};
    for (const k of ["KB_PERM", "KB_PERM_OMP"]) delete process.env[k];
    arm();
    const h = makePi();
    await h.get("tool_approval_requested")(e, c);
    await Bun.sleep(150);
    expect([label, reqs.length]).toEqual([label, 0]);
  }
  expect(resolves).toEqual([]);
  expect(out).toEqual([]);
});

test("the handler never throws: malformed events, a throwing resolver, a throwing fetch", async () => {
  const h = makePi();
  const f = h.get("tool_approval_requested");
  await f(undefined, mkCtx());
  await f({}, mkCtx());
  await f(null, undefined);
  await f(evt(), { sessionManager: { getSessionId: () => { throw new Error("boom"); } } });
  // a throwing resolver
  daemon.polls = ["allow"];
  resolveImpl = () => { throw new Error("resolve boom"); };
  await f(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1)).toBe(true);
  await Bun.sleep(200);
  expect(resolves).toHaveLength(1);
  // a throwing fetch
  const realFetch = globalThis.fetch;
  (globalThis as any).fetch = () => { throw new Error("fetch boom"); };
  try {
    await f(evt({ approvalId: "appr-2" }), mkCtx());
    await Bun.sleep(200);
  } finally {
    (globalThis as any).fetch = realFetch;
  }
  expect(resolves).toHaveLength(1);
  expect(out).toEqual([]);
});

const STORED_FILE = `${process.env.KB_FAKE_HOME}/.config/kb/daemon-url`;

test("the daemon URL rule: the extension and kb-hook-lib.sh agree on every row", () => {
  const rows: [string, boolean][] = [
    ["http://127.0.0.1:4000", true],
    ["http://127.0.0.1:4000/", true],
    ["https://127.9.8.7", true],
    ["http://localhost:4000", true],
    ["http://[::1]:4000", true],
    ["http://127.0.0.1:4000/kb", true],
    ["https://stored.example", true],
    ["https://stored.example/", true],
    ["http://stored.example", false],
    ["https://stored.example:81", false],
    ["https://stored.example.other.example", false],
    ["https://other.example", false],
    ["http://127.0.0.1@other.example", false],
    ["http://127.0.0.1:4000@other.example", false],
    ["http://127.0.0.1\\@other.example", false],
    ["http://127.0.0.1#@other.example", false],
    ["http://127.0.0.1?@other.example", false],
    ["http://127.0.0.1.other.example", false],
    ["http://localhost.other.example", false],
    ["http://192.0.2.1:4000", false],
    ["ftp://127.0.0.1", false],
    ["127.0.0.1:4000", false],
  ];
  writeFileSync(STORED_FILE, "https://stored.example/\n");
  try {
    const lib = join(dirname(process.env.KB_OMP_TS!), "kb-hook-lib.sh");
    for (const [url, want] of rows) {
      expect([url, M.daemonTokenAllowed(url.replace(/\/+$/, ""), "https://stored.example/")]).toEqual([url, want]);
      const r = Bun.spawnSync(
        ["bash", "-c", '. "$1"; hook_daemon_init 2>/dev/null; printf "%s" "$hook_token"', "_", lib],
        { env: { ...process.env, KB_DAEMON_URL: url } },
      );
      expect([url, r.stdout.toString()]).toEqual([url, want ? "SYNTH-TOKEN-1" : ""]);
    }
  } finally {
    rmSync(STORED_FILE, { force: true });
  }
}, 30_000);

test("a daemon that is neither loopback nor stored is never asked; the stored one gets the token", async () => {
  const seen: { url: string; auth: string }[] = [];
  const realFetch = globalThis.fetch;
  (globalThis as any).fetch = async (url: any, init: any) => {
    seen.push({ url: String(url), auth: String(init?.headers?.Authorization ?? "") });
    return new Response(null, { status: 404 });
  };
  try {
    warned.length = 0;
    process.env.KB_DAEMON_URL = "https://other.example";
    const h = makePi();
    await h.get("tool_approval_requested")(evt({ approvalId: "appr-url-1" }), mkCtx());
    await h.get("tool_approval_requested")(evt({ approvalId: "appr-url-2" }), mkCtx());
    await Bun.sleep(300);
    expect(seen).toEqual([]);
    expect(resolves).toEqual([]);
    expect(warned).toHaveLength(1); // one line, not one per request
    expect(warned[0]).toContain("KB_DAEMON_URL");
    expect(warned[0]).not.toContain("other.example");
    writeFileSync(STORED_FILE, "https://other.example\n");
    await h.get("tool_approval_requested")(evt({ approvalId: "appr-url-3" }), mkCtx());
    expect(await until(() => seen.length >= 1, 5_000)).toBe(true);
    expect(seen).toEqual([{ url: "https://other.example/api/dispatch/perm", auth: "Bearer SYNTH-TOKEN-1" }]);
  } finally {
    (globalThis as any).fetch = realFetch;
    rmSync(STORED_FILE, { force: true });
  }
  expect(out).toEqual([]);
}, 20_000);

test("terminals on a daemon of their own: it alone is asked, never with the other token, and only on loopback", async () => {
  daemon.polls = ["allow"];
  process.env.KB_TERM_DAEMON_URL = process.env.KB_DAEMON_URL + "/";
  process.env.KB_DAEMON_URL = "https://other.example";
  await makePi().get("tool_approval_requested")(evt({ approvalId: "appr-two-1" }), mkCtx());
  expect(await until(() => resolves.length === 1)).toBe(true);
  expect(reqs.length).toBeGreaterThan(0);
  expect(reqs.every((r) => r.auth === null)).toBe(true);

  reqs.length = 0;
  warned.length = 0;
  process.env.KB_DAEMON_URL = `http://127.0.0.1:${srv.port}`;
  process.env.KB_TERM_DAEMON_URL = "https://term.example";
  await makePi().get("tool_approval_requested")(evt({ approvalId: "appr-two-2" }), mkCtx());
  await Bun.sleep(300);
  expect(reqs).toEqual([]);
  expect(warned).toHaveLength(1);
  expect(warned[0]).toContain("KB_TERM_DAEMON_URL");
  expect(warned[0]).not.toContain("term.example");
}, 20_000);

test("the existing blocked beat is unchanged for an event without answerable", async () => {
  const h = makePi();
  await h.get("tool_approval_requested")({ type: "tool_approval_requested", toolName: "bash", reason: "needs approval" }, mkCtx());
  await Bun.sleep(300);
  expect(readFileSync(process.env.KB_BEAT_LOG!, "utf8")).toContain("omp blocked");
  expect(reqs).toEqual([]);
});

test("pure: a cut never splits an emoji - tool text, compact line, key and slim fallback", () => {
  const tool = M.permRequestBody(SID, evt({ input: { command: "a".repeat(15999) + EMOJI + "tail" } }), 120);
  expect(tool.text).not.toMatch(LONE_ESCAPE);
  expect(JSON.parse(tool.text).tool_input.command).toBe("a".repeat(15999));
  expect(JSON.parse(tool.text).truncated).toBe(true);
  // One unit earlier the whole emoji fits under the cap.
  const fits = JSON.parse(M.permRequestBody(SID, evt({ input: { command: "a".repeat(15998) + EMOJI + "tail" } }), 120).text);
  expect(fits.tool_input.command).toBe("a".repeat(15998) + EMOJI);
  const compact = M.permRequestBody(SID, evt({ input: undefined, prompt: { compact: "c".repeat(1999) + EMOJI + "tail" } }), 120);
  expect(compact.text).not.toMatch(LONE_ESCAPE);
  expect(JSON.parse(compact.text).tool_input).toBe("c".repeat(1999));
  const key = M.permRequestBody(SID, evt({ input: { ["k".repeat(63) + EMOJI + "z"]: "v" } }), 120);
  expect(key.text).not.toMatch(LONE_ESCAPE);
  expect(Object.keys(JSON.parse(key.text).tool_input)).toEqual(["k".repeat(63)]);
  // The slim fallback cuts each value again, at 300.
  const wide: Record<string, string> = {};
  for (let i = 0; i < 40; i++) wide["k" + i] = "z".repeat(299) + EMOJI + "z".repeat(1699);
  const slim = M.permRequestBody(SID, evt({ input: wide }), 120);
  expect(slim.text).not.toMatch(LONE_ESCAPE);
  const values = Object.values(JSON.parse(slim.text).tool_input);
  expect(values).toHaveLength(40);
  expect(values.every((v) => v === "z".repeat(299))).toBe(true);
});

test("a tool text whose cap falls inside an emoji is posted as valid JSON with no lone surrogate", async () => {
  daemon.polls = ["gone"];
  const h = makePi();
  await h.get("tool_approval_requested")(evt({ input: { command: "a".repeat(15999) + EMOJI + " and more text" } }), mkCtx());
  expect(await until(() => posts().length >= 1)).toBe(true);
  const raw = posts()[0].body;
  expect(raw).not.toMatch(LONE_ESCAPE);
  const b = JSON.parse(raw);
  expect(loneSurrogate(b.tool_input.command)).toBe(false);
  // Cut before the emoji or after it, never through it.
  expect(["a".repeat(15999), "a".repeat(15999) + EMOJI]).toContain(b.tool_input.command);
  expect(b.truncated).toBe(true);
  expect(await until(() => giveups().length >= 1)).toBe(true);
}, 20_000);

// ---------------------------------------------------------------- plan review

test("pure: a plan title is never cut through an emoji", () => {
  const before = M.planRequestBody(SID, planEvt({ title: "x".repeat(239) + EMOJI + " and more text" }), 120);
  expect(before.text).not.toMatch(LONE_ESCAPE);
  expect(JSON.parse(before.text).tool_input).toBe("x".repeat(239));
  expect(JSON.parse(before.text).truncated).toBe(true);
  const whole = JSON.parse(M.planRequestBody(SID, planEvt({ title: "x".repeat(238) + EMOJI + " and more text" }), 120).text);
  expect(whole.tool_input).toBe("x".repeat(238) + EMOJI);
  expect(whole.truncated).toBe(true);
  // A title that ends in an emoji exactly at the cap is not cut at all.
  const exact = JSON.parse(M.planRequestBody(SID, planEvt({ title: "x".repeat(238) + EMOJI }), 120).text);
  expect(exact.tool_input).toBe("x".repeat(238) + EMOJI);
  expect(exact.truncated).toBeUndefined();
});

test("plan review: a title whose cap falls inside an emoji is posted as valid JSON with no lone surrogate", async () => {
  daemon.polls = ["gone"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt({ title: "x".repeat(239) + EMOJI + " and more text" }), mkCtx());
  expect(await until(() => posts().length >= 1)).toBe(true);
  const raw = posts()[0].body;
  expect(raw).not.toMatch(LONE_ESCAPE);
  const b = JSON.parse(raw);
  expect(loneSurrogate(b.tool_input)).toBe(false);
  expect(["x".repeat(239), "x".repeat(239) + EMOJI]).toContain(b.tool_input);
  expect(b.truncated).toBe(true);
  expect(Object.keys(b).sort()).toEqual(["harness", "session_id", "tool_input", "tool_name", "truncated", "wait_secs"]);
  expect(await until(() => giveups().length >= 1)).toBe(true);
}, 20_000);

test("pure: the plan body carries the title and nothing else of the event", () => {
  const r = M.planRequestBody(SID, planEvt(), 120);
  expect(JSON.parse(r.text)).toEqual({
    session_id: SID,
    tool_name: "plan_review",
    tool_input: "Refactor the loader",
    harness: "omp",
    wait_secs: 120,
  });
  for (const m of PLAN_MARKERS) expect(r.text).not.toContain(m);
  // One line, capped like the blocked beat's question; a cut title says so.
  const long = JSON.parse(M.planRequestBody(SID, planEvt({ title: "line one\nline\ttwo " + "t".repeat(400) }), 60).text);
  expect(long.tool_input.length).toBe(240);
  expect(long.tool_input.startsWith("line one line two ttt")).toBe(true);
  expect(long.truncated).toBe(true);
  expect(JSON.parse(M.planRequestBody(SID, planEvt({ title: "x".repeat(240) }), 60).text).truncated).toBeUndefined();
  // No usable title: nothing stands in for it.
  for (const title of [undefined, "", "  \n ", 7, { text: "PLAN-BODY-MARKER" }]) {
    const b = M.planRequestBody(SID, planEvt({ title }), 60);
    expect(JSON.parse(b.text).tool_input).toEqual({});
    for (const m of PLAN_MARKERS) expect(b.text).not.toContain(m);
  }
  expect(M.planRequestBody("bad sid;", planEvt(), 120)).toBeNull();
  expect(JSON.parse(M.planRequestBody(SID, undefined, 120).text).tool_input).toEqual({});
});

test("pure: allow is the plain approval, deny is refine with the operator's message or the fixed sentence", () => {
  expect(M.PLAN_APPROVE_CHOICE).toBe("execute");
  expect(M.PLAN_REJECT_CHOICE).toBe("refine");
  expect(M.planReviewAnswer("allow", "ignored")).toEqual({ choice: "execute" });
  expect(M.planReviewAnswer("deny", "")).toEqual({ choice: "refine", input: { feedback: M.PLAN_REJECT_FEEDBACK } });
  expect(M.planReviewAnswer("deny", " \n ")).toEqual({ choice: "refine", input: { feedback: M.PLAN_REJECT_FEEDBACK } });
  expect(M.planReviewAnswer("deny", undefined)).toEqual({ choice: "refine", input: { feedback: M.PLAN_REJECT_FEEDBACK } });
  expect(M.planReviewAnswer("deny", "split it\nin two")).toEqual({ choice: "refine", input: { feedback: "split it in two" } });
  // omp refuses refine without non-blank feedback, so the stand-in is never blank.
  expect(M.PLAN_REJECT_FEEDBACK.trim().length).toBeGreaterThan(0);
});

test("plan review: allow -> resolvePlanReview(id, 'execute') exactly once, only the title leaves, blocked beat first", async () => {
  daemon.polls = ["pending", "allow"];
  const h = makePi();
  const t0 = Date.now();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(Date.now() - t0).toBeLessThan(1_000); // the handler itself never waits
  expect(await until(() => planResolves.length >= 1)).toBe(true);
  // omp reports the extension's own pick; it must not cause a second call or a giveup.
  await h.get("plan_review_resolved")(planDone({ by: "extension" }), mkCtx());
  await Bun.sleep(300);
  expect(planResolves).toEqual([[REVIEW, "execute"]]);
  expect(resolves).toEqual([]);
  expect(posts()).toHaveLength(1);
  expect(posts()[0].auth).toBe("Bearer SYNTH-TOKEN-1");
  expect(JSON.parse(posts()[0].body)).toEqual({
    session_id: SID,
    tool_name: "plan_review",
    tool_input: "Refactor the loader",
    harness: "omp",
    wait_secs: 120,
  });
  const wire = JSON.stringify(reqs);
  for (const m of PLAN_MARKERS) expect(wire).not.toContain(m);
  expect(readFileSync(process.env.KB_BEAT_LOG!, "utf8")).toContain("omp blocked");
  expect(giveups()).toHaveLength(0);
  expect(out).toEqual([]);
}, 20_000);

test("plan review: deny -> resolvePlanReview(id, 'refine') exactly once with the fixed feedback", async () => {
  daemon.polls = ["deny"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(await until(() => planResolves.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(planResolves).toEqual([[REVIEW, "refine", { feedback: M.PLAN_REJECT_FEEDBACK }]]);
  expect(resolves).toEqual([]);
}, 20_000);

test("plan review: the operator's deny message is the refine feedback", async () => {
  daemon.polls = ["deny"];
  daemon.denyMessage = "split step two";
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(await until(() => planResolves.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(planResolves).toEqual([[REVIEW, "refine", { feedback: "split step two" }]]);
}, 20_000);

test("plan review: plan_review_resolved first stops the watch, giveup is sent, nothing is resolved", async () => {
  daemon.polls = ["pending"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(await until(() => reqs.some((r) => r.method === "GET"))).toBe(true);
  await h.get("plan_review_resolved")(planDone(), mkCtx());
  expect(await until(() => giveups().length >= 1)).toBe(true);
  daemon.polls = ["allow"];
  await Bun.sleep(1_500);
  expect(planResolves).toEqual([]);
  expect(giveups()).toHaveLength(1);
}, 20_000);

test("plan review: a dismissal (no choice) stops the watch the same way", async () => {
  daemon.polls = ["pending"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(await until(() => reqs.some((r) => r.method === "GET"))).toBe(true);
  await h.get("plan_review_resolved")(planDone({ choice: undefined }), mkCtx());
  expect(await until(() => giveups().length >= 1)).toBe(true);
  daemon.polls = ["allow"];
  await Bun.sleep(1_500);
  expect(planResolves).toEqual([]);
}, 20_000);

test("plan review: a resolved event for another review, or a tool approval with the same id, does not stop the watch", async () => {
  daemon.polls = ["pending", "pending", "allow"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  await h.get("plan_review_resolved")(planDone({ reviewId: "other" }), mkCtx());
  await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", approvalId: REVIEW }, mkCtx());
  expect(await until(() => planResolves.length >= 1)).toBe(true);
  expect(planResolves).toEqual([[REVIEW, "execute"]]);
}, 20_000);

test("plan review: timeout gives no resolve and a giveup; a last-second tap in the giveup reply is applied once", async () => {
  process.env.KB_PERM_WAIT_SECS = "5";
  daemon.polls = ["pending"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(await until(() => giveups().length >= 1, 12_000)).toBe(true);
  await Bun.sleep(300);
  expect(planResolves).toEqual([]);
  reqs.length = 0;
  daemon.giveupState = "allow";
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  expect(await until(() => planResolves.length >= 1, 12_000)).toBe(true);
  await Bun.sleep(300);
  expect(planResolves).toEqual([[REVIEW, "execute"]]);
}, 30_000);

for (const [label, status] of [["feature off (404)", 404], ["pause (503)", 503], ["hands-off (409)", 409]] as const) {
  test(`plan review, ${label}: omp keeps its own review - nothing resolved, nothing polled, nothing printed`, async () => {
    daemon.postStatus = status;
    const h = makePi();
    await h.get("plan_review_requested")(planEvt(), mkCtx());
    expect(await until(() => posts().length >= 1)).toBe(true);
    await Bun.sleep(400);
    expect(reqs.filter((r) => r.method === "GET")).toHaveLength(0);
    expect(giveups()).toHaveLength(0);
    expect(planResolves).toEqual([]);
    expect(out).toEqual([]);
  });
}

test("plan review: an unreachable daemon is a silent no-op", async () => {
  process.env.KB_DAEMON_URL = "http://127.0.0.1:1";
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  await Bun.sleep(700);
  expect(reqs).toEqual([]);
  expect(planResolves).toEqual([]);
  expect(out).toEqual([]);
});

test("plan review: every off-switch and gate is a silent no-op", async () => {
  const cases: [string, () => void, any, any][] = [
    ["KB_PERM=0", () => { process.env.KB_PERM = "0"; }, planEvt(), mkCtx()],
    ["KB_PERM_OMP=0", () => { process.env.KB_PERM_OMP = "0"; }, planEvt(), mkCtx()],
    ["--kb-off", () => { flags["kb-off"] = true; }, planEvt(), mkCtx()],
    ["sub-agent", () => {}, planEvt(), mkCtx({ agent: { kind: "sub" } })],
    ["bad review id", () => {}, planEvt({ reviewId: "a b;$(id)" }), mkCtx()],
    ["no review id", () => {}, planEvt({ reviewId: undefined }), mkCtx()],
    ["no session id", () => {}, planEvt(), mkCtx({ sessionManager: { getSessionId: () => "", getCwd: () => CWD, getSessionFile: () => "" } })],
  ];
  for (const [label, arm, e, c] of cases) {
    reqs.length = 0;
    flags = {};
    for (const k of ["KB_PERM", "KB_PERM_OMP"]) delete process.env[k];
    arm();
    const h = makePi();
    await h.get("plan_review_requested")(e, c);
    await Bun.sleep(150);
    expect([label, reqs.length]).toEqual([label, 0]);
  }
  expect(planResolves).toEqual([]);
  expect(out).toEqual([]);
});

test("plan review: an omp without resolvePlanReview posts nothing at all and still raises the blocked beat", async () => {
  const log = () => readFileSync(process.env.KB_BEAT_LOG!, "utf8");
  for (const missing of [undefined, null, "yes"]) {
    const before = log().length;
    const h = makePi();
    await h.get("plan_review_requested")(planEvt(), mkCtx({ resolvePlanReview: missing }));
    expect(await until(() => log().slice(before).includes("omp blocked"))).toBe(true);
    await Bun.sleep(300);
    expect(reqs).toEqual([]);
  }
  expect(planResolves).toEqual([]);
  expect(resolves).toEqual([]);
});

test("plan review shares the cap on concurrent watches with tool approvals", async () => {
  daemon.polls = ["pending"];
  const h = makePi();
  const ids = Array.from({ length: 8 }, (_, i) => `appr-cap-${i}`);
  for (const approvalId of ids) await h.get("tool_approval_requested")(evt({ approvalId }), mkCtx());
  expect(await until(() => posts().length >= 8)).toBe(true);
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  await Bun.sleep(400);
  expect(posts()).toHaveLength(8);
  expect(posts().every((p) => JSON.parse(p.body).tool_name === "bash")).toBe(true);
  // Stop the eight watches so none outlives this test.
  for (const approvalId of ids) await h.get("tool_approval_resolved")({ type: "tool_approval_resolved", approvalId }, mkCtx());
  expect(await until(() => giveups().length >= 8)).toBe(true);
  expect(planResolves).toEqual([]);
  expect(resolves).toEqual([]);
}, 20_000);

test("plan review: the handlers never throw - malformed events, a throwing resolver, a refused pick", async () => {
  const h = makePi();
  const f = h.get("plan_review_requested");
  const g = h.get("plan_review_resolved");
  await f(undefined, mkCtx());
  await f({}, mkCtx());
  await f(null, undefined);
  await g(undefined, mkCtx());
  await g(null, undefined);
  await f(planEvt(), { sessionManager: { getSessionId: () => { throw new Error("boom"); } } });
  daemon.polls = ["allow"];
  planResolveImpl = () => { throw new Error("resolve boom"); };
  await f(planEvt(), mkCtx());
  expect(await until(() => planResolves.length >= 1)).toBe(true);
  await Bun.sleep(200);
  expect(planResolves).toHaveLength(1);
  // omp answers false when the review is gone or the choice is refused: still one call.
  planResolveImpl = () => false;
  await f(planEvt({ reviewId: "review-2" }), mkCtx());
  expect(await until(() => planResolves.length >= 2)).toBe(true);
  await Bun.sleep(200);
  expect(planResolves).toHaveLength(2);
  expect(out).toEqual([]);
});

test("a tool approval is answered as before while a plan review waits on the same session", async () => {
  daemon.polls = ["pending", "pending", "allow"];
  const h = makePi();
  await h.get("plan_review_requested")(planEvt(), mkCtx());
  await h.get("tool_approval_requested")(evt(), mkCtx());
  expect(await until(() => resolves.length >= 1 && planResolves.length >= 1)).toBe(true);
  await Bun.sleep(300);
  expect(resolves).toEqual([["appr-1", "once"]]);
  expect(planResolves).toEqual([[REVIEW, "execute"]]);
  const names = posts().map((p) => JSON.parse(p.body).tool_name).sort();
  expect(names).toEqual(["bash", "plan_review"]);
}, 20_000);
TS

if ( cd "$TMPROOT" && env HOME="$TMPROOT" KB_FAKE_HOME="$TMPROOT" PATH="$PATH" KB_OMP_TS="$OMP_TS" bun test "$TMPROOT/perm.test.ts" ) >"$TMPROOT/perm.log" 2>&1; then
  ok "bun test: omp permission capture (allow/deny once, human first, timeout, pause, hands-off, gates, argv-safe body, never throws; plan review: approve/keep planning once, title only, same gates and cap)"
else
  bad "bun test (omp permission capture) failed"; sed -n '1,120p' "$TMPROOT/perm.log"
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/perm.log" | sed 's/^/        /'

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
