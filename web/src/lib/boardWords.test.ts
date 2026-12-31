import { describe, expect, it } from "vitest";
import { boardError, boardReason, isNoBoard } from "./boardWords";

// Node's fs without Node typings (same trick as styles/tokens.palette.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
  readdirSync(url: URL, o: { recursive: true }): string[];
};
const ROOTS = ["../", "../../../ui/src/"].map((r) => new URL(r, import.meta.url));

/** The older word where a person reads it: not in an address (`/slates`), a command (`kb slate`) or a longer name. */
const WORD = String.raw`(?<![/\w.-]|kb )slates?(?![\w-])`;
const SHOWN = [
  // title="…", label: `…`, aria-label={"…"} and the like
  new RegExp(String.raw`\b(?:title|label|reason|hint|what|group|placeholder|aria-label|ariaLabel)\s*[=:]\s*\{?(["'\x60])(?:(?!\1)[^\n])*${WORD}`, "gi"),
  // text between two tags
  new RegExp(String.raw`>[^<>{}=;()]*${WORD}[^<>{}=;()]*<`, "gi"),
  // a sentence in a string: the word with a space on one side
  new RegExp(String.raw`(["\x60])(?:[^"\x60\n]* )?${WORD} [^"\x60\n]*\1`, "gi"),
  // or the last word of it
  new RegExp(String.raw`["\x60][^"\x60\n]* ${WORD}["\x60]`, "gi"),
];

const shown = (code: string): string[] => {
  const bare = code.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "$1");
  return SHOWN.flatMap((r) => bare.match(r) ?? []);
};

describe("one word on screen", () => {
  it("finds the older word where it is read, and leaves addresses and commands alone", () => {
    expect(shown('<p title="All slates">')).not.toEqual([]);
    expect(shown("<h1>\n  Slates\n</h1>")).not.toEqual([]);
    expect(shown("parts.push(`slate ${n} new`)")).not.toEqual([]);
    expect(shown('<Link to="/slates" title="Boards" cli="kb slate open">x</Link>')).toEqual([]);
    expect(shown('// the "slate board" of a project')).toEqual([]);
  });

  it("no page, menu, label or message says it", () => {
    const found = ROOTS.flatMap((root) =>
      fs
        .readdirSync(root, { recursive: true })
        .filter((f) => /\.tsx?$/.test(f) && !/\.(test|testkit)\.tsx?$|^api\/generated\//.test(f))
        // What the daemon says is looked up here, by its own words.
        .filter((f) => f !== "lib/boardWords.ts")
        // Slate, the colour, is also the name of a theme.
        .filter((f) => f !== "themes/registry.gen.ts")
        .flatMap((f) => shown(fs.readFileSync(new URL(f, root), "utf8")).map((hit) => `${f}: ${hit}`)),
    );
    // The error a missing board is known by; `boardError` rewords it before it is drawn.
    expect(found.filter((f) => !f.includes("slate-unknown: "))).toEqual([]);
  });
});

describe("what the daemon says about a board", () => {
  it("knows a board nobody posted to from a failed read", () => {
    expect(isNoBoard('SlateApiError: Not Found: slate-unknown: no slate "x"')).toBe(true);
    expect(isNoBoard("404 Not Found")).toBe(false);
    expect(isNoBoard("Error: upstream said 404 for slate-unknownish")).toBe(true);
    expect(isNoBoard("Bad Gateway: proxy returned 404")).toBe(false);
    expect(isNoBoard("TypeError: Failed to fetch")).toBe(false);
    expect(isNoBoard(null)).toBe(false);
  });

  it("is put in the reader's word", () => {
    expect(boardError('SlateApiError: Not Found: slate-unknown: no slate "x"')).toBe("there is no board with this name");
    expect(boardError("SlateApiError: 502 Bad Gateway")).toBe("502 Bad Gateway");
    expect(boardError("TypeError: Failed to fetch")).toBe("TypeError: Failed to fetch");
    // An address that can be no board's name, and a file the daemon could not read.
    expect(boardError('SlateApiError: Bad Request: bad-slug: bad request: slate slug must match [a-z0-9_-]+, got "My.App"')).toBe(
      "a board cannot have this name",
    );
    expect(boardError("SlateApiError: Internal Server Error: slate ledger line 3: expected value")).toBe(
      "Internal Server Error: board ledger line 3: expected value",
    );
    expect(boardError('SlateApiError: Conflict: run `kb slate reopen x`, "slate" is closed, see /slates/x')).toBe(
      'Conflict: run `kb slate reopen x`, "slate" is closed, see /slates/x',
    );
    expect(boardReason("no slate")).toBe("no board");
    expect(boardReason("slate unreadable")).toBe("the board could not be read");
    expect(boardReason("no project slug")).toBe("no project slug");
    expect(boardReason(undefined)).toBeUndefined();
  });
});
