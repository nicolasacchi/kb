#!/usr/bin/env bash
# test-way-start.sh - the first message of another way of a conversation comes
# with one sentence: the files of the project were not taken back with it
# (WAYS-ACT). kb-wake.sh says it to Claude Code, kb-omp.ts to omp, word for word.
#
# Told for a copy that ends before the end of the session it is from, while
# nothing was said in it. Not for a copy of all of it, not when the way is resumed
# later, not for any other session.
#
# Fake `kb` on PATH, synthetic session files in a temp root; `jq` is real.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-way-start.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
HOOKS_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-way-start-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
. "$SCRIPT_DIR/lib-sandbox.sh" || exit 1
kb_test_sandbox "$TMPROOT" || exit 1

PASS=0
FAIL=0
ok() { PASS=$((PASS + 1)); printf 'ok      - %s\n' "$1"; }
bad() { FAIL=$((FAIL + 1)); printf 'not ok  - %s\n' "$1"; }

mkdir -p "$TMPROOT/bin" "$TMPROOT/claude" "$TMPROOT/omp"
printf '#!/usr/bin/env bash\n[ "$1" = version ] && echo 1\nexit 0\n' >"$TMPROOT/bin/kb"
chmod +x "$TMPROOT/bin/kb"
PATH="$TMPROOT/bin:$PATH"
export PATH
unset KB_TERM_ID CLAUDE_JOB_DIR KB_HARNESS

WANT='This conversation was taken back to an earlier point. Files are as they are now, not as they were then: read a file again before you change it. Another session may work in this folder too.'

echo "== the sentence at the start of another way =="

# --- Claude Code ---------------------------------------------------------------

# row FILE TYPE UUID TEXT [FROM]: one message, copied from the session FROM.
row() {
  jq -cn --arg type "$2" --arg uuid "$3" --arg text "$4" --arg from "${5:-}" '
    {type: $type, uuid: $uuid, message: {role: $type, content: $text}}
    + if $from == "" then {} else {forkedFrom: {sessionId: $from, messageUuid: $uuid}} end' \
    >>"$TMPROOT/claude/$1.jsonl"
}
# starts ID [SOURCE]: how often the start of the session ID says it.
starts() {
  jq -cn --arg id "$1" --arg source "${2:-resume}" --arg path "$TMPROOT/claude/$1.jsonl" \
    '{hook_event_name: "SessionStart", session_id: $id, cwd: "/tmp/way-proj", source: $source, transcript_path: $path}' \
    | env XDG_CACHE_HOME="$TMPROOT/cache" "$HOOKS_DIR/kb-wake.sh" \
    | jq -r '.hookSpecificOutput.additionalContext' | grep -cxF "$WANT"
}
is() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want $2, got $3)"; fi; }

for m in u1:user u2:assistant u3:user u4:assistant; do
  row first "${m#*:}" "${m%:*}" "synthetic"
done
for m in u1:user u2:assistant; do row back "${m#*:}" "${m%:*}" "synthetic" first; done
for m in u1:user u2:assistant u3:user u4:assistant; do row whole "${m#*:}" "${m%:*}" "synthetic" first; done
for m in u1:user u2:assistant; do row alone "${m#*:}" "${m%:*}" "synthetic" gone; done

is "Claude: a copy up to a message says it once" 1 "$(starts back)"
is "Claude: opened again before anything was said" 1 "$(starts back)"
# What `/resume` itself leaves in the file is nothing that was said.
row back user u8 "<command-name>/resume</command-name>"
is "Claude: a typed command is not a message" 1 "$(starts back)"
is "Claude: not after a compaction" 0 "$(starts back compact)"
row back user u9 "synthetic"
is "Claude: not when the way is resumed later" 0 "$(starts back)"
is "Claude: a copy of all of it was not taken back" 0 "$(starts whole)"
is "Claude: the earlier way says nothing" 0 "$(starts first)"
is "Claude: a copy whose origin is not here says nothing" 0 "$(starts alone)"
is "Claude: a session without a file says nothing" 0 "$(starts none startup)"

# --- omp -----------------------------------------------------------------------

if ! command -v bun >/dev/null 2>&1; then
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    bad "bun is required (KB_REQUIRE_BUN=1) but is not installed"
  else
    echo "SKIP: bun is not installed - kb-omp.ts is a bun/TS extension."
  fi
else
  mkdir -p "$TMPROOT/hooks"
  for h in kb-recall.sh kb-wake.sh kb-beat.sh kb-beat-throttle.sh kb-capture-omp.sh kb-distill-nudge-omp.sh; do
    printf '#!/usr/bin/env bash\ncat >/dev/null 2>&1\nexit 0\n' >"$TMPROOT/hooks/$h"
    chmod +x "$TMPROOT/hooks/$h"
  done
  cat >"$TMPROOT/way.test.ts" <<'TS'
import { expect, test } from "bun:test";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

const M: any = await import(process.env.KB_OMP_TS!);
const DIR = process.env.WAY_DIR!;

const handlers = new Map<string, any>();
M.default({
  zod: undefined,
  on: (e: string, h: any) => handlers.set(e, h),
  registerTool: () => {},
  registerCommand: () => {},
  registerFlag: () => {},
  getFlag: () => undefined,
  appendEntry: () => {},
  sendMessage: () => {},
  sendUserMessage: () => {},
  logger: { warn: () => {} },
});

const said = (id: string, role: string) => ({ type: "message", id, message: { role, content: "synthetic" } });
const ALL = [said("e1", "user"), said("e2", "assistant"), said("e3", "user"), said("e4", "assistant")];
const file = (id: string) => join(DIR, `2026-01-01T00-00-00-000Z_${id}.jsonl`);
function session(id: string, header: any, entries: any[]): any {
  const head = { type: "session", id, ...header };
  writeFileSync(file(id), [head, ...entries].map((e) => JSON.stringify(e)).join("\n") + "\n");
  return {
    agent: { kind: "main", id: "m" },
    hasUI: false,
    sessionManager: {
      getSessionId: () => id,
      getCwd: () => "/",
      getSessionFile: () => file(id),
      getHeader: () => head,
      getEntries: () => entries,
    },
  };
}
const copyOf = (from: string, at: string) => ({ forkTrigger: "fork", branchOf: from, parentSession: from, forkedAt: at });

/** What the model gets with a message in this session. */
async function told(ctx: any): Promise<string> {
  const out = await handlers.get("before_agent_start")({ prompt: "go on" }, ctx);
  return out?.message?.content ?? "";
}

session("first", {}, ALL);

test("the words are those Claude Code gets", () => {
  expect(M.TOOK_BACK).toBe(process.env.WANT);
});

test("the first message of a copy up to a message says it, and only that one", async () => {
  const ctx = session("back", copyOf("first", "e2"), ALL.slice(0, 2));
  expect((await told(ctx)).split(M.TOOK_BACK).length - 1).toBe(1);
  expect(await told(ctx)).not.toContain(M.TOOK_BACK);
});

test("not when the way is resumed later", async () => {
  const ctx = session("later", copyOf("first", "e2"), [...ALL.slice(0, 2), said("e9", "user")]);
  expect(await told(ctx)).not.toContain(M.TOOK_BACK);
});

test("not for a copy of all of it, a side question, or any other session", async () => {
  for (const [id, header] of [
    ["whole", copyOf("first", "e4")],
    ["aside", { ...copyOf("first", "e4"), forkTrigger: "btw" }],
    ["lonely", copyOf("gone", "e4")],
    ["plain", {}],
  ] as const) {
    expect(await told(session(id, header, ALL))).not.toContain(M.TOOK_BACK);
  }
});
TS
  if (cd "$TMPROOT" && env WANT="$WANT" WAY_DIR="$TMPROOT/omp" KB_OMP_TS="$HOOKS_DIR/kb-omp.ts" \
    KB_HOOKS_DIR="$TMPROOT/hooks" KB_DAEMON_URL="http://127.0.0.1:9" \
    timeout 60 bun test ./way.test.ts) >"$TMPROOT/omp.log" 2>&1; then
    ok "omp: the same sentence, once"
  else
    cat "$TMPROOT/omp.log"
    bad "omp: the same sentence, once"
  fi
fi

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]
