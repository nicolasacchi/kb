#!/usr/bin/env bash
# test-omp-back.sh - kb-omp.ts says at once that the person went back in omp's
# tree (WAYS-LEFT), and writes nothing into the session for it.
#
# Hermetic: an in-process Bun.serve fake on a spare port, HOME in the temp root.
# Every id is synthetic and nothing talks to a real daemon.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-back.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

echo "== kb-omp.ts a go-back (WAYS-LEFT) =="

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  echo "passed=0 failed=0 skipped=1"
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-back-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT

mkdir -p "$TMPROOT/hooks" "$TMPROOT/.config/kb"
for h in kb-recall.sh kb-wake.sh kb-beat.sh kb-beat-throttle.sh kb-capture-omp.sh kb-distill-nudge-omp.sh; do
  printf '#!/usr/bin/env bash\ncat >/dev/null 2>&1\nexit 0\n' >"$TMPROOT/hooks/$h"
  chmod +x "$TMPROOT/hooks/$h"
done
printf 'SYNTH-TOKEN-1\n' >"$TMPROOT/.config/kb/token"

cat >"$TMPROOT/back.test.ts" <<'TS'
import { afterAll, beforeEach, expect, test } from "bun:test";

const M: any = await import(process.env.KB_OMP_TS!);
const SID = "omp-session-back-1";

const reqs: { path: string; auth: string | null; body: any }[] = [];
const srv = Bun.serve({
  port: 0,
  hostname: "127.0.0.1",
  fetch: async (req) => {
    reqs.push({ path: new URL(req.url).pathname, auth: req.headers.get("authorization"), body: await req.json().catch(() => null) });
    return Response.json({ taken: true });
  },
});
afterAll(() => void srv.stop(true));

const written: unknown[] = [];
function load(flags: Record<string, unknown> = {}) {
  const handlers = new Map<string, any>();
  M.default({
    zod: undefined,
    on: (e: string, h: any) => handlers.set(e, h),
    registerTool: () => {},
    registerCommand: () => {},
    registerFlag: () => {},
    getFlag: (n: string) => flags[n],
    appendEntry: (...a: unknown[]) => written.push(a),
    sendMessage: (...a: unknown[]) => written.push(a),
    sendUserMessage: (...a: unknown[]) => written.push(a),
    logger: { warn: () => {} },
  });
  return handlers;
}
const ctx = (over: any = {}): any => ({
  agent: { kind: "main", id: "m" },
  sessionManager: {
    getSessionId: () => SID,
    getCwd: () => "/",
    getSessionFile: () => "",
    getEntries: () => [{ id: "e1" }, { id: "e2" }, { id: "e3" }, { id: "e4" }],
  },
  ...over,
});
const back = { type: "session_tree", newLeafId: "e2", oldLeafId: "e4" };
const until = async (pred: () => boolean) => {
  const end = Date.now() + 15_000;
  while (Date.now() < end && !pred()) await Bun.sleep(10);
  return pred();
};

beforeEach(() => {
  reqs.length = 0;
  written.length = 0;
  process.env.KB_TERM_ID = "abc123";
  process.env.KB_DAEMON_URL = `http://127.0.0.1:${srv.port}`;
  delete process.env.KB_TERM_DAEMON_URL;
});

test("pure: where the conversation stands and the newest entry, or nothing", () => {
  const all = [{ id: "e1" }, { id: "e9" }];
  expect(M.wentBack("s", { newLeafId: "e1" }, all)).toEqual({ v: 1, session_id: "s", leaf: "e1", last: "e9" });
  // Before the first message.
  expect(M.wentBack("s", { newLeafId: null }, all)?.leaf).toBe(null);
  for (const [sid, ev, entries] of [
    ["", { newLeafId: "e1" }, all],
    ["s", { newLeafId: 7 }, all],
    ["s", { newLeafId: "e1" }, []],
    ["s", { newLeafId: "e1" }, undefined],
    ["s", { newLeafId: "e1" }, [{}]],
  ] as const) {
    expect(M.wentBack(sid, ev, entries)).toBeUndefined();
  }
});

test("wiring: a go-back is said once, with the token, and nothing is written into the session", async () => {
  await load().get("session_tree")(back, ctx());
  expect(await until(() => reqs.length === 1)).toBe(true);
  expect(reqs).toEqual([
    { path: "/api/sessions/went-back", auth: "Bearer SYNTH-TOKEN-1", body: { v: 1, session_id: SID, leaf: "e2", last: "e4" } },
  ]);
  await Bun.sleep(100);
  expect(reqs).toHaveLength(1);
  expect(written).toEqual([]);
});

test("wiring: subagents, --kb-off, no terminal and a foreign daemon send nothing; a daemon that is away stops nothing", async () => {
  await load().get("session_tree")(back, ctx({ agent: { kind: "sub", id: "s" } }));
  await load({ "kb-off": true }).get("session_tree")(back, ctx());
  await load().get("session_tree")(back, undefined);
  delete process.env.KB_TERM_ID;
  await load().get("session_tree")(back, ctx());
  process.env.KB_TERM_ID = "abc123";
  process.env.KB_DAEMON_URL = "http://daemon.example.com:4000";
  await load().get("session_tree")(back, ctx());
  await Bun.sleep(150);
  expect(reqs).toEqual([]);
  process.env.KB_DAEMON_URL = "http://127.0.0.1:1";
  await load().get("session_tree")(back, ctx());
});
TS

if ( cd "$TMPROOT" && env HOME="$TMPROOT" XDG_CONFIG_HOME="$TMPROOT/.config" \
  KB_HOOKS_TEST=1 KB_HOOKS_DIR="$TMPROOT/hooks" KB_OMP_TS="$HOOKS_DIR/kb-omp.ts" \
  bun test "$TMPROOT/back.test.ts" ) >"$TMPROOT/back.log" 2>&1; then
  echo "ok      - bun test: a go-back is said at once, by the main agent of a kb terminal only, and never written"
  echo "passed=1 failed=0"
  exit 0
fi
echo "not ok  - bun test (a go-back) failed"
sed -n '1,160p' "$TMPROOT/back.log"
echo "passed=0 failed=1"
exit 1
