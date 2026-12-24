#!/usr/bin/env bash
# test-omp-save.sh - a session omp stopped writing to its own file.
#
#   1. kb-omp.ts notices it (entries in memory that the file lacks, twice) and
#      never for a fresh, new, switched, branched or slowly written session;
#   2. it keeps a private copy, says so once, and takes all of it back when the
#      file has caught up;
#   3. kb-capture-omp.sh makes the same capture from the copy as from a file
#      that holds the same entries, and never prefers a copy the session has
#      left behind.
#
# Driven WITHOUT omp (the fake `pi` of the sibling tests): the hook scripts the
# extension starts are stubs that log. The second look is fired by the test, so
# nothing here waits for a clock. Part 3 runs the real capture script against
# the fake `kb` of the adapter tests.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-save.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-save-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
# shellcheck source=lib-sandbox.sh
. "$SCRIPT_DIR/lib-sandbox.sh"
kb_test_sandbox "$TMPROOT" || exit 1
unset KB_SAVE_CHECK KB_SAVE_RECHECK_SECS

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

echo "== the capture reads the copy while the file is behind =="
mkdir -p "$TMPROOT/bin" "$TMPROOT/sessions" "$TMPROOT/s"
cp "$SCRIPT_DIR/fixtures/fake-capture-kb.sh" "$TMPROOT/bin/kb"
chmod +x "$TMPROOT/bin/kb"
FIXTURE="$SCRIPT_DIR/fixtures/omp-session-commit.jsonl"
SID="$(jq -r 'select(.type == "session") | .id' "$FIXTURE" | head -n 1)"
N_LINES="$(wc -l <"$FIXTURE")"
OWN="$TMPROOT/s/session.jsonl"
UNSAVED="$XDG_CACHE_HOME/kb/unsaved-sessions"
capture() { # prints the landed document
  rm -f "$TMPROOT/sessions"/*.html
  jq -nc --arg f "$OWN" --arg s "$SID" '{session_file: $f, session_id: $s, cwd: "/w"}' \
    | env PATH="$TMPROOT/bin:$PATH" HOOKS_DIR="$HOOKS_DIR" KB_SESSIONS_DIR="$TMPROOT/sessions" \
      "$HOOKS_DIR/kb-capture-omp.sh" >/dev/null 2>&1
  cat "$TMPROOT/sessions"/*.html 2>/dev/null
}
put_copy() {
  mkdir -p "$UNSAVED"
  cp "$FIXTURE" "$UNSAVED/$SID.jsonl"
  printf 'harness=omp\n' >"$UNSAVED/$SID.note"
}
cp "$FIXTURE" "$OWN"
capture >"$TMPROOT/whole"
grep -q '<pre>' "$TMPROOT/whole" && ok "the whole file is captured" || bad "no capture from the file"

head -n $((N_LINES - 2)) "$FIXTURE" >"$OWN"
capture >"$TMPROOT/short"
cmp -s "$TMPROOT/whole" "$TMPROOT/short" && bad "the cut file gives the same capture: this test proves nothing" \
  || ok "without a copy, what is missing from the file is missing from the capture"
put_copy
capture >"$TMPROOT/copied"
cmp -s "$TMPROOT/whole" "$TMPROOT/copied" && ok "with the copy the capture is what the whole file gives, byte for byte" \
  || bad "the capture from the copy differs"
[ -f "$UNSAVED/$SID.jsonl" ] && ok "the copy stays while the file is behind" || bad "the copy went too early"

rm -f "$OWN"
capture >"$TMPROOT/nofile"
cmp -s "$TMPROOT/whole" "$TMPROOT/nofile" && ok "a session that never had a file is captured from the copy" \
  || bad "no capture without the file"

{
  head -n $((N_LINES - 2)) "$FIXTURE"
  printf '%s\n' '{"type":"message","id":"0dd0dd01","parentId":null,"timestamp":"2026-01-01T00:00:00Z","message":{"role":"user","content":[{"type":"text","text":"WENT ON FROM THE FILE"}]}}'
} >"$OWN"
capture >"$TMPROOT/went-on"
grep -q 'WENT ON FROM THE FILE' "$TMPROOT/went-on" && [ -f "$UNSAVED/$SID.jsonl" ] \
  && ok "a session that went on from its file is captured from the file, and the copy is left for its owner" \
  || bad "the copy hid a session that went on"

cp "$FIXTURE" "$OWN"
capture >"$TMPROOT/caught-up"
cmp -s "$TMPROOT/whole" "$TMPROOT/caught-up" && [ ! -e "$UNSAVED/$SID.jsonl" ] && [ ! -e "$UNSAVED/$SID.note" ] \
  && ok "a file that caught up is read again, and the copy and its note go" || bad "the copy outlived its use"

echo
echo "== kb-omp.ts notices, copies, says so and takes it back =="
if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    bad "bun is required (KB_REQUIRE_BUN=1) but is not installed"
  else
    echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  fi
  echo "passed=$PASS failed=$FAIL"
  [ "$FAIL" -eq 0 ]
  exit
fi

mkdir -p "$TMPROOT/hooks"
for h in kb-recall.sh kb-wake.sh kb-beat.sh kb-capture-omp.sh kb-distill-nudge-omp.sh; do
  cat >"$TMPROOT/hooks/$h" <<'STUB'
#!/usr/bin/env bash
body="$(cat | tr -d '\n')"
printf '%s %s %s\n' "$(basename "$0")" "$*" "$body" >>"$SAVE_LOG"
STUB
  chmod +x "$TMPROOT/hooks/$h"
done
export KB_HOOKS_TEST=1 # without it the extension ignores KB_HOOKS_DIR
export KB_HOOKS_DIR="$TMPROOT/hooks" SAVE_LOG="$TMPROOT/calls.log" TMPROOT UNSAVED
export KB_CAPTURE_STOP_DETACH=0 # a turn end returns once its capture did
export KB_SAVE_RECHECK_SECS=4242
export KB_SLATE_PUSH=0 KB_DISPATCH=0 # no child that would talk to a daemon
: >"$SAVE_LOG"

cat >"$TMPROOT/omp-save.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, utimesSync, writeFileSync } from "node:fs";

// The second look is a timer of KB_SAVE_RECHECK_SECS: held here, fired by hand.
const realSetTimeout = globalThis.setTimeout;
let second: (() => void)[] = [];
(globalThis as any).setTimeout = (fn: any, ms?: number, ...a: any[]) => {
  if (ms !== 4_242_000) return realSetTimeout(fn, ms, ...a);
  second.push(fn);
  return realSetTimeout(() => {}, 0);
};

const M: any = await import(process.env.KB_OMP_TS!);
const ROOT = process.env.TMPROOT!;
const DIR = process.env.UNSAVED!;
const LOG = process.env.SAVE_LOG!;

const line = (o: unknown) => JSON.stringify(o) + "\n";
let made = 0;
const entry = (role = "assistant", text = "x"): any => ({
  type: "message",
  id: (0xabc00000 + ++made).toString(16),
  parentId: null,
  timestamp: "2020-01-02T03:04:05.000Z",
  message: { role, content: [{ type: "text", text }] },
});

/** One omp session: what it holds, and what its file holds. */
function session(name: string) {
  const s: any = {
    sid: `save-${name}`,
    file: `${ROOT}/s-${name}.jsonl`,
    entries: [entry("user"), entry()],
    notices: [] as string[],
    extra: {},
  };
  s.header = () => ({ type: "session", version: 3, id: s.sid, timestamp: "2020-01-02T03:04:05.000Z", cwd: "/w" });
  s.body = (n = s.entries.length) =>
    M.titleSlot("t", "auto", "2020-01-02T03:04:05.000Z") + line(s.header()) + s.entries.slice(0, n).map(line).join("");
  s.write = (n?: number) => writeFileSync(s.file, s.body(n));
  s.ctx = {
    cwd: ROOT,
    hasUI: true,
    ui: { notify: (m: string) => void s.notices.push(m), setStatus: () => {} },
    sessionManager: {
      getSessionId: () => s.sid,
      getSessionFile: () => s.file,
      getCwd: () => ROOT,
      getEntries: () => [...s.entries],
      getHeader: () => s.header(),
      getSessionName: () => "t",
      ...s.extra,
    },
  };
  s.copy = `${DIR}/${s.sid}.jsonl`;
  s.note = `${DIR}/${s.sid}.note`;
  const handlers = new Map<string, any>();
  M.default({ on: (e: string, h: any) => handlers.set(e, h) });
  s.turn = () => handlers.get("session_stop")({}, s.ctx);
  s.start = () => handlers.get("session_start")({}, s.ctx);
  s.end = () => handlers.get("session_shutdown")({}, s.ctx);
  second = [];
  /** The second look, and one more turn behind it so that it is over. */
  s.lookAgain = async () => {
    const due = second;
    second = [];
    for (const f of due) f();
    await s.turn();
    return due.length;
  };
  return s;
}
const quiet = (s: any) => {
  expect(s.notices).toEqual([]);
  expect(existsSync(s.note)).toBe(false);
  expect(existsSync(s.copy)).toBe(false);
};
const calls = () => readFileSync(LOG, "utf8").split("\n");
const saves = (s: any) =>
  calls()
    .filter((l) => l.startsWith("kb-beat.sh omp status ") && l.includes(`"${s.sid}"`) && l.includes('"save"'))
    .map((l) => JSON.parse(l.slice("kb-beat.sh omp status ".length)).status.save);
async function until(cond: () => boolean) {
  for (let i = 0; i < 400 && !cond(); i++) await new Promise((r) => realSetTimeout(r, 25));
  expect(cond()).toBe(true);
}

test("a file that holds the newest entry is fine, turn after turn", async () => {
  const s = session("fresh");
  s.write();
  await s.turn();
  s.entries.push(entry("user"), entry("assistant", "é".repeat(200_000)));
  s.write();
  await s.turn();
  expect(second.length).toBe(0);
  quiet(s);
});

test("a new session without a file, and one kept in a remote store, prove nothing", async () => {
  const s = session("new");
  s.entries = [entry("user")];
  await s.turn();
  expect(second.length).toBe(0);
  quiet(s);
  const r = session("remote");
  r.ctx.sessionManager.isSessionOnDisk = () => true;
  await r.turn();
  expect(second.length).toBe(0);
  quiet(r);
});

test("a slow write that lands before the second look is never reported", async () => {
  const s = session("slow");
  s.write(1);
  await s.turn();
  expect(second.length).toBe(1);
  s.write();
  await s.lookAgain();
  quiet(s);
});

test("a writer that is always one entry late is slow, not lost", async () => {
  const s = session("late");
  for (let i = 0; i < 4; i++) {
    s.write(s.entries.length - 1);
    await s.turn();
    s.write(s.entries.length);
    s.entries.push(entry());
    expect(await s.lookAgain()).toBe(1);
    expect(s.notices).toEqual([]);
    expect(existsSync(s.note)).toBe(false);
  }
});

test("a switch or a branch to another file before the second look reports nothing", async () => {
  const s = session("switch");
  s.write(1);
  await s.turn();
  const old = { sid: s.sid, note: s.note, copy: s.copy };
  s.write(); // omp wrote the rest as it left the session
  s.sid = "save-switched-to";
  s.file = `${ROOT}/s-switched-to.jsonl`;
  s.entries = [s.entries[0], entry()];
  s.write();
  await s.lookAgain();
  expect(s.notices).toEqual([]);
  expect(existsSync(old.note)).toBe(false);
  expect(existsSync(old.copy)).toBe(false);
});

test("omp going on in a new file with all entries settles the old session", async () => {
  const s = session("moved");
  s.write(1);
  await s.turn();
  await s.lookAgain();
  expect(s.notices.length).toBe(1);
  const old = { sid: s.sid, note: s.note };
  s.sid = "save-moved-to";
  s.file = `${ROOT}/s-moved-to.jsonl`;
  s.write();
  await s.turn();
  expect(existsSync(old.note)).toBe(false);
  await until(() => saves(old).some((x: any) => x.state === "saved"));
});

test("a file that stays behind: copied, said once, repeated to the daemon, taken back", async () => {
  const s = session("lost");
  s.write(1);
  await s.turn();
  expect(s.notices).toEqual([]); // one look decides nothing
  await s.lookAgain();
  expect(s.notices.length).toBe(1);
  expect(s.notices[0]).toContain(`kb sessions recover ${s.sid} --saved-copy`);
  expect(readFileSync(s.copy, "utf8")).toBe(s.body());
  expect(statSync(s.copy).mode & 0o777).toBe(0o600);
  expect(statSync(s.note).mode & 0o777).toBe(0o600);
  expect(statSync(DIR).mode & 0o777).toBe(0o700);
  const note = readFileSync(s.note, "utf8");
  expect(note).toContain(`file=${s.file}\n`);
  expect(note).toContain(`since=${Date.parse("2020-01-02T03:04:05Z") / 1000}\ncopy=1\n`);
  await until(() => saves(s).some((x: any) => x.state === "behind" && x.copy === true));

  // The next turns renew the copy and do not say it again.
  s.entries.push({ ...entry(), type: "title_change", title: "a new name", source: "user" }, entry());
  await s.turn();
  const copy = readFileSync(s.copy, "utf8");
  expect(JSON.parse(copy.split("\n")[0]!).title).toBe("a new name");
  expect(copy.split("\n").slice(1)).toEqual(s.body().split("\n").slice(1));
  expect(readFileSync(s.file, "utf8")).toBe(s.body(1)); // omp's own file is never written
  expect(s.notices.length).toBe(1);

  s.write();
  await s.turn();
  expect(existsSync(s.copy)).toBe(false);
  expect(existsSync(s.note)).toBe(false);
  await until(() => saves(s).some((x: any) => x.state === "saved"));
  expect(s.notices.length).toBe(1);
});

test("a process that ends while the file is behind leaves the copy; the next one never writes over it", async () => {
  const s = session("ended");
  s.write(1);
  await s.end();
  expect(readFileSync(s.copy, "utf8")).toBe(s.body());
  expect(existsSync(s.note)).toBe(true);
  expect(s.notices).toEqual([]);
  const first = readFileSync(s.copy, "utf8");
  const again = session("ended");
  again.write(1);
  await again.turn();
  expect(readFileSync(again.copy, "utf8")).toBe(again.body());
  const aside = readdirSync(DIR).filter((f) => /^save-ended\.\d+\.jsonl$/.test(f));
  expect(aside.length).toBe(1);
  expect(readFileSync(`${DIR}/${aside[0]}`, "utf8")).toBe(first);
});

test("a copy nobody came back for goes after 30 days; a younger one stays", async () => {
  mkdirSync(DIR, { recursive: true });
  const at = (days: number) => Date.now() / 1000 - days * 86_400;
  for (const [name, days] of [["old", 31], ["young", 29]] as const) {
    writeFileSync(`${DIR}/${name}.jsonl`, "x");
    utimesSync(`${DIR}/${name}.jsonl`, at(days), at(days));
  }
  await session("sweeps").start();
  await until(() => !existsSync(`${DIR}/old.jsonl`));
  expect(existsSync(`${DIR}/young.jsonl`)).toBe(true);
});

test("entries are copied as omp writes them, and omp's own objects stay as they are", async () => {
  const image = { type: "image", mimeType: "image/png", data: "A".repeat(4096) };
  const signed = { type: "thinking", thinking: "t".repeat(600_000), thinkingSignature: "sig" };
  const e = { type: "message", id: "x", message: { content: [image, { type: "text", text: "z".repeat(600_000) }, signed], details: { jsonlEvents: [1], n: 1 } } };
  const before = JSON.stringify(e);
  const out = M.persistedValue(e, () => "blob:sha256:0");
  expect(JSON.stringify(e)).toBe(before);
  expect(out.message.content[0]).toEqual({ ...image, data: "blob:sha256:0" });
  expect(out.message.content[1].text.length).toBe(500_000);
  expect(out.message.content[1].text.endsWith("[Session persistence truncated large content]")).toBe(true);
  expect(out.message.content[2]).toEqual(signed);
  expect(out.message.details).toEqual({ n: 1 });
});

test("a failure anywhere leaves the turn and its capture alone", async () => {
  const captured = (s: any) => calls().some((l) => l.startsWith("kb-capture-omp.sh") && l.includes(`"${s.sid}"`));
  const broken = session("throws");
  broken.write(1);
  broken.ctx.sessionManager.getEntries = () => { throw new Error("no entries"); };
  await broken.turn();
  expect(captured(broken)).toBe(true);
  quiet(broken);

  // No room for a copy: the directory is a file.
  const keep = process.env.KB_UNSAVED_DIR;
  process.env.KB_UNSAVED_DIR = `${ROOT}/not-a-dir`;
  writeFileSync(process.env.KB_UNSAVED_DIR, "");
  try {
    const s = session("no-room");
    s.write(1);
    await s.turn();
    await s.lookAgain();
    expect(captured(s)).toBe(true);
    expect(s.notices.length).toBe(1);
    expect(s.notices[0]).toContain("could not make a copy");
    await until(() => saves(s).some((x: any) => x.state === "behind" && x.copy === false));
  } finally {
    if (keep === undefined) delete process.env.KB_UNSAVED_DIR;
    else process.env.KB_UNSAVED_DIR = keep;
  }
});

test("KB_SAVE_CHECK=0 looks at nothing", async () => {
  process.env.KB_SAVE_CHECK = "0";
  try {
    const s = session("off");
    s.write(1);
    await s.turn();
    await s.end();
    expect(second.length).toBe(0);
    quiet(s);
  } finally {
    delete process.env.KB_SAVE_CHECK;
  }
});
TS

if (cd "$TMPROOT" && PATH="$TMPROOT/bin:$PATH" KB_OMP_TS="$HOOKS_DIR/kb-omp.ts" bun test "$TMPROOT/omp-save.test.ts") >"$TMPROOT/bun.log" 2>&1; then
  ok "bun test: noticed only when real, copied, said once, taken back, harmless on failure"
else
  bad "bun test failed"
  sed -n '1,120p' "$TMPROOT/bun.log"
fi
grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/bun.log" | sed 's/^/        /'

echo
echo "passed=$PASS failed=$FAIL"
[ "$FAIL" -eq 0 ]
