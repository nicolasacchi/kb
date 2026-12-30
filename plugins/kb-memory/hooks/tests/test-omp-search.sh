#!/usr/bin/env bash
# test-omp-search.sh — kb_search, the one omp tool that looks something up in
# kb (`words`) and opens what was found (`open`). It has no search of its own:
# what is tested is the command it runs, and that the tool list did not grow.
#
# Hermetic: a fake `kb` prints its arguments, HOME is the temp root (kb-omp.ts
# prefers ~/.local/bin/kb over PATH), and the hooks directory holds no script.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-omp-search.sh
set -u

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
OMP_TS="$(cd "$SCRIPT_DIR/.." && pwd)/kb-omp.ts"

echo "== kb-omp.ts kb_search =="

if ! command -v bun >/dev/null 2>&1; then
  # CI sets KB_REQUIRE_BUN=1: a lane that installs bun must not skip silently.
  if [ "${KB_REQUIRE_BUN:-}" = "1" ]; then
    echo "not ok  - bun is required (KB_REQUIRE_BUN=1) but is not installed"
    exit 1
  fi
  echo "SKIP: bun is not installed — kb-omp.ts is a bun/TS extension."
  exit 0
fi

TMPROOT="$(mktemp -d "${TMPDIR:-/tmp}/kb-omp-search-test.XXXXXX")"
trap 'rm -rf "$TMPROOT"' EXIT
mkdir -p "$TMPROOT/bin" "$TMPROOT/hooks"
cat >"$TMPROOT/bin/kb" <<'FAKE'
#!/usr/bin/env bash
if [ "${*: -1}" = "two.html" ]; then
  echo "Error: 5 things have the reference 'two.html'; none was opened. Give one of these:" >&2
  for n in 1 2 3 4 5; do
    printf '%s. A plan with a rather long name, number %s | document | notes | 1 Dec 2025\n' "$n" "$n" >&2
    printf "   open: kb show 'notes/3f2a9c01b7d%s'\n" "$n" >&2
  done
  exit 1
fi
printf 'ARG:%s\n' "$@"
FAKE
chmod +x "$TMPROOT/bin/kb"

cat >"$TMPROOT/omp-search.test.ts" <<'TS'
import { beforeEach, expect, test } from "bun:test";

let off = false;
const M: any = await import(process.env.KB_OMP_TS!);

/** A zod stand-in that keeps the type, the description and what is optional. */
const field = (type: string): any => {
  const f: any = { type, required: true, text: "" };
  f.optional = () => ((f.required = false), f);
  f.describe = (text: string) => ((f.text = text), f);
  return f;
};
const z: any = {
  object: (shape: any) => ({ ...field("object"), shape }),
  string: () => field("string"), number: () => field("number"),
  boolean: () => field("boolean"), array: () => field("array"),
};
const tools = new Map<string, any>();
M.default({
  zod: z, on: () => {}, registerTool: (t: any) => tools.set(t.name, t),
  registerCommand: () => {}, registerFlag: () => {}, getFlag: () => off, sendMessage: () => {},
});
const ctx: any = {
  cwd: process.cwd(), hasUI: false,
  sessionManager: { getSessionId: () => "omp-search-1", getCwd: () => process.cwd(), getSessionFile: () => "" },
};

const run = async (params: any) => {
  const out = await tools.get("kb_search").execute("t", params, null, null, ctx);
  const text: string = out.content[0].text;
  return {
    argv: text.split("\n").filter((l) => l.startsWith("ARG:")).map((l) => l.slice(4)),
    text,
    isError: out.isError === true,
  };
};

beforeEach(() => {
  off = false;
});

test("words are one search over all four kinds", async () => {
  expect((await run({ words: " shed roof " })).argv).toEqual(["search", "--", "shed roof"]);
});

test("the other language and one kind are passed on", async () => {
  expect((await run({ words: "shed roof", also: "tetto capanno", kind: "boards" })).argv)
    .toEqual(["search", "--also=tetto capanno", "--kind=boards", "--", "shed roof"]);
});

for (const kind of ["documents", "conversations", "memories", "boards"]) {
  test(`the kind ${kind} is taken`, async () => {
    expect((await run({ words: "x", kind })).argv).toEqual(["search", `--kind=${kind}`, "--", "x"]);
  });
}

test("an unknown kind runs nothing and names the four", async () => {
  const r = await run({ words: "x", kind: "sessions,--daemon=y" });
  expect(r.isError).toBe(true);
  expect(r.argv).toEqual([]);
  expect(r.text).toContain("documents, conversations, memories, boards");
});

const TURN = "3f0c2a1e-0000-4000-8000-0000000000aa#t-0123456789ab";
for (const [what, open, argv] of [
  ["a reference", TURN, ["show", "--", TURN]],
  ["a file name with spaces", "shed roof.md", ["show", "--", "shed roof.md"]],
  ["a quoted reference", `'${TURN}'`, ["show", "--", TURN]],
  ["the printed command", `kb show '${TURN}'`, ["show", "--", TURN]],
  ["the printed command of a helper", `kb show '${TURN}' --helper 'agent-7'`, ["show", "--helper=agent-7", "--", TURN]],
  ["the same without kb show", `${TURN} --helper 'agent-7'`, ["show", "--helper=agent-7", "--", TURN]],
  ["a quote inside the reference", String.raw`kb show 'dad'\''s shed.md'`, ["show", "--", "dad's shed.md"]],
  ["a command with an option we do not know", "kb show 'x' --daemon 'http://other.example'",
    ["show", "--", "kb show 'x' --daemon 'http://other.example'"]],
] as [string, string, string[]][]) {
  test(`open takes ${what}`, async () => {
    expect((await run({ open })).argv).toEqual(argv);
  });
}

test("a name that several things have lists all of them, as in a shell", async () => {
  const r = await run({ open: "two.html" });
  expect(r.isError).toBe(true);
  for (const n of [1, 2, 3, 4, 5]) {
    expect(r.text).toContain(`\n   open: kb show 'notes/3f2a9c01b7d${n}'`);
  }
});

test("words and open together, or neither, run nothing", async () => {
  for (const params of [{}, { words: " ", open: "" }, { words: "a", open: "b" }]) {
    const r = await run(params);
    expect(r.isError).toBe(true);
    expect(r.argv).toEqual([]);
    expect(r.text).toContain("either `words` or `open`");
  }
});

test("nothing runs while kb is switched off", async () => {
  off = true;
  expect((await run({ words: "x" })).argv).toEqual([]);
});

test("it took the place of kb_recollect: 12 kb tools, and no more text than before", () => {
  expect(tools.has("kb_recollect")).toBe(false);
  expect([...tools.keys()].filter((n) => n.startsWith("kb_")).length).toBe(12);
  const t = tools.get("kb_search");
  const properties: any = {};
  for (const [name, f] of Object.entries<any>(t.parameters.shape)) {
    properties[name] = { type: f.type, description: f.text };
    expect(f.required).toBe(false);
  }
  const sent = JSON.stringify({
    name: t.name, description: t.description, parameters: { type: "object", properties },
  });
  // What kb_recollect took, measured the same way (its one required name included).
  expect(Buffer.byteLength(sent)).toBeLessThanOrEqual(489);
  expect(t.description).toContain("`words`");
  expect(t.description).toContain("`open`");
});
TS

if ( cd "$TMPROOT" && HOME="$TMPROOT" PATH="$TMPROOT/bin:$PATH" KB_HOOKS_TEST=1 \
       KB_HOOKS_DIR="$TMPROOT/hooks" KB_OMP_TS="$OMP_TS" \
       bun test "$TMPROOT/omp-search.test.ts" ) >"$TMPROOT/bun.log" 2>&1; then
  echo "ok      - bun test: the commands it runs, the reference it takes, the size of its text"
  grep -E '^\s*[0-9]+ (pass|fail)' "$TMPROOT/bun.log" | sed 's/^/        /'
else
  echo "not ok  - bun test failed"
  sed -n '1,120p' "$TMPROOT/bun.log"
  exit 1
fi
