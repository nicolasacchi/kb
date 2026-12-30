#!/usr/bin/env bash
# test-omp-words.sh - kb-omp.ts's report of the message omp is writing
# (LIVEWORDS).
#
# Hermetic: the rules run on a fake clock with a recording sender; the wiring
# runs against an in-process Bun.serve fake on a spare port with HOME in the
# temp root. Every text is synthetic and nothing talks to a real daemon.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-words.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

echo "== kb-omp.ts words in progress (LIVEWORDS) =="

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  echo "passed=0 failed=0 skipped=1"
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-words-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT

mkdir -p "$TMPROOT/hooks" "$TMPROOT/.config/kb"
for h in kb-recall.sh kb-wake.sh kb-beat.sh kb-beat-throttle.sh kb-capture-omp.sh kb-distill-nudge-omp.sh; do
  printf '#!/usr/bin/env bash\ncat >/dev/null 2>&1\nexit 0\n' >"$TMPROOT/hooks/$h"
  chmod +x "$TMPROOT/hooks/$h"
done
printf 'SYNTH-TOKEN-1\n' >"$TMPROOT/.config/kb/token"

cat >"$TMPROOT/words.test.ts" <<'TS'
import { afterAll, beforeEach, expect, test } from "bun:test";
import { writeFileSync } from "node:fs";

const M: any = await import(process.env.KB_OMP_TS!);
const SID = "omp-session-words-1";
const T0 = 1_700_000_000_000;

// ---------------------------------------------------------------- the rules, on a fake clock

type Sent = { sid: string; phase: string; at: number; blocks?: { kind: string; text: string; ended: boolean }[]; cut?: boolean; age_ms?: number; began_ms?: number };

function rig() {
  let now = T0;
  let timers: { at: number; fn: () => void }[] = [];
  const sent: Sent[] = [];
  const st = { answer: "watched" as string, hold: null as null | Promise<void>, sids: 0 };
  const w = new M.LiveWords({
    now: () => now,
    later: (ms: number, fn: () => void) => {
      const t = { at: now + ms, fn };
      timers.push(t);
      return () => {
        timers = timers.filter((x) => x !== t);
      };
    },
    send: async (sid: string, r: any) => {
      sent.push({ sid, at: now - T0, ...r });
      if (st.hold) await st.hold;
      if (st.answer === "throw") throw new Error("no daemon");
      return st.answer;
    },
  });
  const settle = async () => {
    for (let i = 0; i < 40; i++) await Promise.resolve();
  };
  const go = async (ms: number) => {
    const end = now + ms;
    for (;;) {
      const next = timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at)[0];
      if (!next) break;
      timers = timers.filter((x) => x !== next);
      now = Math.max(now, next.at);
      next.fn();
      await settle();
    }
    now = end;
  };
  const say = async (text: string, over: any = {}) => {
    w.update({ role: "assistant", timestamp: T0, content: [{ type: "text", text }], ...over }, () => {
      st.sids += 1;
      return SID;
    });
    await settle();
  };
  return { w, st, sent, go, say, settle, timers: () => timers.length };
}
const writing = (r: { sent: Sent[] }) => r.sent.filter((s) => s.phase === "writing");

test("nobody looks: one question every 3 s, no text, no timer", async () => {
  const r = rig();
  r.st.answer = "unwatched";
  for (let i = 0; i < 100; i++) {
    await r.say("private words ".repeat(i + 1));
    await r.go(100);
  }
  expect(r.sent.map((s) => s.phase)).toEqual(["asking", "asking", "asking", "asking"]);
  expect(JSON.stringify(r.sent)).not.toContain("private");
  expect(r.sent.map((s) => s.at)).toEqual([0, 3_000, 6_000, 9_000]);
  expect(r.timers()).toBe(0);
  expect(r.st.sids).toBe(1);
});

test("somebody looks: the text goes at once, then once a second at most, always whole and the newest", async () => {
  const r = rig();
  for (let i = 0; i < 50; i++) {
    await r.say(`${"w ".repeat(i)}n${i}`);
    await r.go(100);
  }
  expect(r.sent[0].phase).toBe("asking");
  const w = writing(r);
  expect(w[0].at).toBe(0);
  expect(w.length).toBeLessThanOrEqual(6);
  for (let i = 1; i < w.length; i++) expect(w[i].at - w[i - 1].at).toBeGreaterThanOrEqual(1_000);
  await r.go(1_000);
  const last = writing(r).at(-1)!;
  expect(last.blocks).toEqual([{ kind: "text", text: `${"w ".repeat(49)}n49`, ended: false }]);
  expect(last.began_ms).toBe(T0);
  expect(last.age_ms).toBe(last.at);
});

test("while a report is on its way nothing else is sent and nothing piles up", async () => {
  const r = rig();
  await r.say("one ");
  let free = () => {};
  r.st.hold = new Promise((res) => (free = res));
  await r.go(1_000);
  await r.say("one two ");
  await r.go(1_000);
  const n = r.sent.length;
  for (let i = 0; i < 200; i++) {
    await r.say(`one two ${i} `);
    await r.go(50);
  }
  expect(r.sent.length).toBe(n);
  expect(r.timers()).toBeLessThanOrEqual(1);
  r.st.hold = null;
  free();
  await r.settle();
  await r.go(1_000);
  expect(r.sent.length).toBe(n + 1);
  expect(r.sent.at(-1)!.blocks![0].text).toBe("one two 199 ");
});

test("the end withdraws the words, also when a report is still on its way, and late updates say nothing", async () => {
  const r = rig();
  await r.say("one ");
  r.w.end(T0);
  await r.settle();
  expect(r.sent.at(-1)).toMatchObject({ sid: SID, phase: "ended" });
  const n = r.sent.length;
  // omp may deliver the last updates of a message after its end.
  await r.say("one two ");
  await r.go(10_000);
  expect(r.sent.length).toBe(n);

  await r.say("next ", { timestamp: T0 + 20_000 });
  let free = () => {};
  r.st.hold = new Promise((res) => (free = res));
  await r.say("next one ", { timestamp: T0 + 20_000 });
  await r.go(1_000);
  r.w.end(T0 + 20_000);
  await r.settle();
  expect(r.sent.at(-1)!.phase).toBe("writing");
  r.st.hold = null;
  free();
  await r.settle();
  expect(r.sent.at(-1)!.phase).toBe("ended");
  expect(r.timers()).toBe(0);
});

test("an unchanged text is confirmed every 5 s, and no more once the message stands still for a minute", async () => {
  const r = rig();
  await r.say("one ");
  await r.go(21_000);
  expect(writing(r).map((s) => s.at)).toEqual([0, 5_000, 10_000, 15_000, 20_000]);
  await r.go(120_000);
  const n = r.sent.length;
  expect(r.timers()).toBe(0);
  expect(writing(r).at(-1)!.at).toBeLessThan(60_000);
  // It goes on after all.
  await r.say("one two ");
  expect(r.sent.length).toBe(n + 1);
});

test("a daemon that is down, refuses or throws is left alone, and nothing reaches omp", async () => {
  for (const [answer, quiet] of [["down", 30_000], ["throw", 30_000], ["absent", 600_000]] as const) {
    const r = rig();
    r.st.answer = answer;
    await r.say("one ");
    expect(r.sent.length).toBe(1);
    for (let t = 0; t < quiet - 1_000; t += 1_000) {
      await r.go(1_000);
      await r.say("one ");
    }
    expect(r.sent.length).toBe(1);
    await r.go(1_000);
    await r.say("one ");
    expect(r.sent.length).toBe(2);
    expect(r.timers()).toBe(0);
  }
});

test("they stop looking: no text after the answer that says so", async () => {
  const r = rig();
  await r.say("one ");
  r.st.answer = "unwatched";
  await r.go(900);
  await r.say("one two ");
  await r.go(5_000);
  await r.say("one two three ");
  expect(writing(r).length).toBe(2);
  expect(r.sent.at(-1)!.phase).toBe("asking");
});

test("a message without a start time, or of a session that is off, is not reported", async () => {
  const r = rig();
  await r.say("one ", { timestamp: undefined });
  r.w.update({ timestamp: T0, content: [{ type: "text", text: "x" }] }, () => "");
  await r.go(5_000);
  expect(r.sent).toEqual([]);
});

test("blocks: thinking stays thinking, tool calls stay out, a finished block is marked once it stood still", async () => {
  const content = [
    { type: "thinking", thinking: "let me see" },
    { type: "text", text: "I read it now" },
    { type: "toolCall", id: "c1", name: "write", arguments: { content: "FILE-BODY" } },
  ];
  const r = rig();
  await r.say("", { content });
  await r.go(1_000);
  const w = writing(r);
  expect(w[0].blocks!.map((b) => [b.kind, b.ended])).toEqual([["thinking", false], ["text", false]]);
  expect(w[1].blocks!.map((b) => [b.kind, b.ended])).toEqual([["thinking", true], ["text", true]]);
  expect(JSON.stringify(r.sent)).not.toContain("FILE-BODY");
  // Only a tool call so far: there is nothing to report.
  const t = rig();
  await t.say("", { content: [content[2]] });
  await t.go(3_000);
  expect(writing(t)).toEqual([]);
});

test("a report is bounded from the start of the text and never holds half a character", () => {
  const long = M.wordsBlocks({ content: [{ type: "text", text: "a".repeat(M.WORDS_TEXT_CAP + 5) }, { type: "text", text: "b" }] });
  expect(long.cut).toBe(true);
  expect(long.blocks).toEqual([{ kind: "text", text: "a".repeat(M.WORDS_TEXT_CAP), ended: false }]);
  const both = M.wordsBlocks({ content: [{ type: "thinking", thinking: "t".repeat(M.WORDS_THINKING_CAP + 1) }, { type: "text", text: "answer" }] });
  expect(both.blocks.map((b: any) => b.text.length)).toEqual([M.WORDS_THINKING_CAP, 6]);
  const many = M.wordsBlocks({ content: Array.from({ length: 200 }, () => ({ type: "text", text: "x" })) });
  expect([many.blocks.length, many.cut]).toEqual([64, true]);
  const half = "\u{1F600}".slice(0, 1);
  for (const text of [`ok ${half}`, `${half} ok`, "a".repeat(M.WORDS_TEXT_CAP - 1) + "\u{1F600}"]) {
    const json = JSON.stringify(M.wordsBlocks({ content: [{ type: "text", text }] }));
    expect(/\\ud[89a-f][0-9a-f]{2}/i.test(json)).toBe(false);
  }
  for (const msg of [null, {}, { content: "text" }, { content: [null, 3, { type: "text" }] }]) {
    expect(M.wordsBlocks(msg).blocks).toEqual([]);
  }
});

test("only a kb terminal reports, and each switch turns it off", () => {
  const on = (env: any) => M.wordsEnvAllows(env);
  expect(on({ KB_TERM_ID: "abc123" })).toBe(true);
  expect(on({})).toBe(false);
  expect(on({ KB_TERM_ID: "NOT/AN/ID" })).toBe(false);
  expect(on({ KB_TERM_ID: "abc123", KB_LIVE_WORDS: "0" })).toBe(false);
  expect(on({ KB_TERM_ID: "abc123", KB_BEAT_CONTENT: "0" })).toBe(false);
});

// ---------------------------------------------------------------- the wiring, against a fake daemon

const reqs: { path: string; auth: string | null; body: any }[] = [];
const daemon = { status: 200, watched: true };
const srv = Bun.serve({
  port: 0,
  async fetch(req) {
    reqs.push({ path: new URL(req.url).pathname, auth: req.headers.get("authorization"), body: await req.json() });
    if (daemon.status !== 200) return new Response(null, { status: daemon.status, headers: { location: "http://127.0.0.1:1/" } });
    return Response.json({ watched: daemon.watched });
  },
});
afterAll(() => srv.stop(true));

function load(flags: Record<string, unknown> = {}) {
  const handlers = new Map<string, any>();
  M.default({
    zod: undefined,
    on: (e: string, h: any) => handlers.set(e, h),
    registerTool: () => {},
    registerCommand: () => {},
    registerFlag: () => {},
    getFlag: (n: string) => flags[n],
    appendEntry: () => {},
    sendMessage: () => {},
    sendUserMessage: () => {},
    logger: { warn: () => {} },
  });
  return handlers;
}
const ctx = (over: any = {}): any => ({
  agent: { kind: "main", id: "m" },
  sessionManager: { getSessionId: () => SID, getCwd: () => "/", getSessionFile: () => "" },
  ...over,
});
let stamp = T0;
const upd = (text: string, role = "assistant") => ({ type: "message_update", message: { role, timestamp: stamp, content: [{ type: "text", text }] } });
const until = async (pred: () => boolean) => {
  const end = Date.now() + 15_000;
  while (Date.now() < end && !pred()) await Bun.sleep(10);
  return pred();
};

beforeEach(() => {
  reqs.length = 0;
  stamp += 1_000;
  Object.assign(daemon, { status: 200, watched: true });
  delete process.env.KB_LIVE_WORDS;
  delete process.env.KB_BEAT_CONTENT;
  delete process.env.KB_TERM_DAEMON_URL;
  delete process.env.KB_TERM_TOKEN_FILE;
  process.env.KB_TERM_ID = "abc123";
  process.env.KB_DAEMON_URL = `http://127.0.0.1:${srv.port}`;
});

test("wiring: the message is asked for, reported with the token and withdrawn at its end", async () => {
  const h = load();
  await h.get("message_update")(upd("hello there "), ctx());
  expect(await until(() => reqs.length === 2)).toBe(true);
  expect(reqs.map((r) => r.body.phase)).toEqual(["asking", "writing"]);
  expect(reqs.every((r) => r.path === "/api/sessions/writing" && r.auth === "Bearer SYNTH-TOKEN-1")).toBe(true);
  expect(reqs[0].body).toEqual({ v: 1, session_id: SID, phase: "asking" });
  expect(reqs[1].body.blocks).toEqual([{ kind: "text", text: "hello there ", ended: false }]);
  await h.get("message_end")({ type: "message_end", message: upd("hello there ").message }, ctx());
  expect(await until(() => reqs.length === 3)).toBe(true);
  expect(reqs[2].body.phase).toBe("ended");
});

test("wiring: leaving the session withdraws the words of the old one", async () => {
  const h = load();
  await h.get("message_update")(upd("hello "), ctx());
  expect(await until(() => reqs.length === 2)).toBe(true);
  await h.get("session_switch")({}, ctx({ agent: { kind: "sub", id: "x" } }));
  expect(await until(() => reqs.length === 3)).toBe(true);
  expect(reqs[2].body).toEqual({ v: 1, session_id: SID, phase: "ended" });
});

test("wiring: subagents, other roles, --kb-off and a missing terminal send nothing", async () => {
  await load().get("message_update")(upd("a "), ctx({ agent: { kind: "sub", id: "s" } }));
  await load().get("message_update")(upd("a ", "user"), ctx());
  await load({ "kb-off": true }).get("message_update")(upd("a "), ctx());
  await load().get("message_update")({}, undefined);
  delete process.env.KB_TERM_ID;
  expect(load().has("message_update")).toBe(false);
  await Bun.sleep(150);
  expect(reqs).toEqual([]);
});

test("wiring: a daemon the operator did not choose gets nothing, a redirect is not followed", async () => {
  process.env.KB_DAEMON_URL = "http://daemon.example.com:4000";
  await load().get("message_update")(upd("a "), ctx());
  await Bun.sleep(100);
  process.env.KB_DAEMON_URL = `http://127.0.0.1:${srv.port}`;
  daemon.status = 307;
  stamp += 1_000;
  await load().get("message_update")(upd("a "), ctx());
  expect(await until(() => reqs.length === 1)).toBe(true);
  await Bun.sleep(100);
  expect(reqs.map((r) => r.body.phase)).toEqual(["asking"]);
});

test("pure: a second daemon is one with another address", () => {
  const T = "http://127.0.0.1:4010";
  expect(M.termDaemonBase({})).toBe(null);
  expect(M.termDaemonBase({ KB_TERM_DAEMON_URL: "" })).toBe(null);
  expect(M.termDaemonBase({ KB_TERM_DAEMON_URL: "http://127.0.0.1:4000/" })).toBe(null);
  expect(M.termDaemonBase({ KB_TERM_DAEMON_URL: `${T}/`, KB_DAEMON_URL: T })).toBe(null);
  expect(M.termDaemonBase({ KB_TERM_DAEMON_URL: `${T}/` })).toBe(T);
});

test("wiring: with a second daemon the words go to it alone, with its own token or none", async () => {
  process.env.KB_DAEMON_URL = "http://127.0.0.1:1";
  process.env.KB_TERM_DAEMON_URL = `http://127.0.0.1:${srv.port}/`;
  const file = `${process.env.HOME}/term-token`;
  for (const [text, auth] of [[null, null], ["TERM-TOKEN\nrest\n", "Bearer TERM-TOKEN"], ["SYNTH-TOKEN-1\n", null], ["two words\n", null]] as const) {
    if (text !== null) {
      writeFileSync(file, text);
      process.env.KB_TERM_TOKEN_FILE = file;
    }
    reqs.length = 0;
    stamp += 1_000;
    await load().get("message_update")(upd("hello "), ctx());
    expect(await until(() => reqs.length === 2)).toBe(true);
    expect(reqs.map((r) => r.auth)).toEqual([auth, auth]);
  }
  // Off this host: nobody gets the words, not even the first daemon.
  process.env.KB_DAEMON_URL = `http://127.0.0.1:${srv.port}`;
  process.env.KB_TERM_DAEMON_URL = "http://daemon.example.com:4010";
  reqs.length = 0;
  stamp += 1_000;
  await load().get("message_update")(upd("hello "), ctx());
  await Bun.sleep(150);
  expect(reqs).toEqual([]);
});
TS

if ( cd "$TMPROOT" && env HOME="$TMPROOT" XDG_CONFIG_HOME="$TMPROOT/.config" \
  KB_HOOKS_TEST=1 KB_HOOKS_DIR="$TMPROOT/hooks" KB_OMP_TS="$HOOKS_DIR/kb-omp.ts" \
  bun test "$TMPROOT/words.test.ts" ) >"$TMPROOT/words.log" 2>&1; then
  echo "ok      - bun test: words in progress (nobody looks, throttle, one at a time, end, repeat, down, bounds, gates)"
  rc=0
else
  echo "not ok  - bun test (words in progress) failed"
  sed -n '1,160p' "$TMPROOT/words.log"
  rc=1
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/words.log" | sed 's/^/        /'
exit "$rc"
