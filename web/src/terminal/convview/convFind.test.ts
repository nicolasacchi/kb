// CVFIND - the pure find: fold, index, scan, keys, coverage. Content is invented.
import { describe, expect, it } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import {
  buildIndex,
  coverageCaption,
  excerptAround,
  foldText,
  hitKeyFor,
  scan,
  SCAN_CAP,
  step,
} from "./convFind";
import { mkTurn } from "./convTurnsFixture.testutil";

const tool = (ordinal: number, headline: string, preview: string, raw: string): Turn =>
  mkTurn(ordinal, {
    role: "assistant",
    items: [
      {
        item: "ToolCall",
        name: "Bash",
        kind: "other",
        headline,
        input_view: { kind: "Small", pretty: "" },
        result: { preview, is_error: false, raw },
        unpaired: false,
        path_for_link: null,
      },
    ],
  });

const prose = (ordinal: number, text: string, role: "human" | "assistant" = "human"): Turn =>
  mkTurn(ordinal, { role, items: [{ item: "Prose", text }] });

describe("foldText", () => {
  it("lower-cases, collapses whitespace runs and trims", () => {
    expect(foldText("  Hello \n\t  WORLD  ")).toBe("hello world");
    expect(foldText("")).toBe("");
  });
});

describe("buildIndex", () => {
  const turns = [prose(0, "alpha prompt"), tool(1, "run the build", "ok preview", "RAW-ONLY-NEEDLE line")];

  it("keeps tool output out unless includeTools", () => {
    const off = buildIndex(turns, { includeTools: false });
    expect(scan(off, "raw-only-needle").hits).toHaveLength(0);
    expect(scan(off, "run the build").hits).toHaveLength(0);
    expect(scan(off, "ok preview").hits).toHaveLength(0);
    expect(scan(off, "alpha").hits).toHaveLength(1);
    const on = buildIndex(turns, { includeTools: true });
    const raw = scan(on, "raw-only-needle").hits;
    expect(raw).toHaveLength(1);
    expect(raw[0]).toMatchObject({ field: "raw", ordinal: 1, itemIndex: 0, key: `${turns[1].id}:0:raw` });
    expect(scan(on, "run the build").hits[0].field).toBe("headline");
    expect(scan(on, "ok preview").hits[0].field).toBe("preview");
  });

  it("builds one folded concatenation per turn and skips sidechain and unshown items", () => {
    const side = mkTurn(2, { sidechain: true, items: [{ item: "Prose", text: "lantern in a sidechain" }] });
    // A redacted thinking block has no text and is never a row; a reminder is never a row either.
    const hidden = mkTurn(3, {
      role: "assistant",
      items: [
        { item: "Thinking", empty: true, len: 900, text: null },
        { item: "SystemReminder", preview: "lantern reminder" },
      ],
    });
    const idx = buildIndex([...turns, side, hidden], { includeTools: true });
    expect(idx.map((t) => t.ordinal)).toEqual([0, 1]);
    expect(idx[0].folded).toBe("alpha prompt");
    expect(scan(idx, "lantern").hits).toHaveLength(0);
  });

  it("CVRICH1: thinking with text is searched with the tool output, labelled as thinking, under the row's own key", () => {
    const thinking = mkTurn(3, {
      role: "assistant",
      items: [
        { item: "Prose", text: "the answer" },
        { item: "Thinking", empty: false, len: 31, text: "Weigh the plans.\nA lantern thought." },
      ],
    });
    const off = buildIndex([...turns, thinking], { includeTools: false });
    expect(scan(off, "lantern").hits).toHaveLength(0);
    const on = buildIndex([...turns, thinking], { includeTools: true });
    const hits = scan(on, "lantern thought").hits;
    expect(hits).toHaveLength(1);
    expect(hits[0]).toMatchObject({ field: "thinking", ordinal: 3, itemIndex: 1, key: `${thinking.id}:1`, excerpt: "Weigh the plans. A lantern thought." });
    // The answer of the same turn stays a plain text hit.
    expect(scan(on, "the answer").hits[0]).toMatchObject({ field: "text", key: `${thinking.id}:0` });
  });

  it("a second build folds only the turn that changed", () => {
    // Folding a turn reads its items; a turn folded before is not read again.
    const reads = [0, 0, 0];
    const counted = (t: Turn, i: number): Turn => {
      const { items } = t;
      return Object.defineProperty({ ...t }, "items", {
        enumerable: true,
        get: () => {
          reads[i] += 1;
          return items;
        },
      });
    };
    const a = counted(prose(0, "alpha prompt"), 0);
    const b = counted(tool(1, "run the build", "ok", "a lantern line"), 1);
    const first = buildIndex([a, b], { includeTools: true });
    expect(reads.every((n, i) => (i < 2 ? n > 0 : n === 0))).toBe(true);
    const before = [...reads];
    const grown = counted(tool(2, "run the tests", "ok", "a lantern too"), 2);
    const second = buildIndex([a, b, grown], { includeTools: true });
    expect(reads.slice(0, 2)).toEqual(before.slice(0, 2));
    expect(reads[2]).toBeGreaterThan(0);
    expect(second.slice(0, 2)).toEqual(first);
    expect(scan(second, "lantern").hits.map((h) => h.ordinal)).toEqual([1, 2]);
    // The two opt-ins do not share an index.
    expect(scan(buildIndex([a, b, grown], { includeTools: false }), "lantern").hits).toHaveLength(0);
  });

  it("needs nothing the lean shape leaves off", () => {
    const full = tool(1, "run the build", "ok preview", "RAW-ONLY-NEEDLE line");
    const lean = JSON.parse(JSON.stringify(full)) as Record<string, unknown> & { items: Array<Record<string, unknown>> };
    delete lean.raw_lines;
    delete lean.items[0].input_view;
    expect(buildIndex([lean as unknown as Turn], { includeTools: true })).toEqual(buildIndex([full], { includeTools: true }));
  });

  it("is ordinal ordered whatever the input order", () => {
    const idx = buildIndex([prose(5, "needle b"), prose(2, "needle a")], { includeTools: false });
    expect(scan(idx, "needle").hits.map((h) => h.ordinal)).toEqual([2, 5]);
  });
});

describe("a message between two sessions", () => {
  it("is found by its text, without the tool output too", () => {
    const t = mkTurn(1, { role: "assistant", items: [{ item: "PeerMessage", sent: false, name: "Garden path", text: "The path is open", at: null, msg_id: null }] });
    expect(scan(buildIndex([t], { includeTools: false }), "path is open").hits.map((h) => h.key)).toEqual([`${t.id}:0`]);
  });
});

describe("scan", () => {
  it("folds the query like the text and reports the first occurrence per run", () => {
    const idx = buildIndex([prose(0, "Alpha   BETA\ngamma beta")], { includeTools: false });
    const r = scan(idx, "  alpha beta ");
    expect(r.hits).toHaveLength(1);
    expect(r.hits[0].excerpt).toBe("Alpha BETA gamma beta");
    expect(scan(idx, "").hits).toHaveLength(0);
  });

  it("caps at 200 and says so", () => {
    const many = Array.from({ length: SCAN_CAP + 30 }, (_, i) => prose(i, `needle ${i}`));
    const r = scan(buildIndex(many, { includeTools: false }), "needle");
    expect(r.hits).toHaveLength(SCAN_CAP);
    expect(r.capped).toBe(true);
    const few = scan(buildIndex(many.slice(0, 5), { includeTools: false }), "needle");
    expect(few.capped).toBe(false);
  });

  it("the two groups are separate lists: the same turn is in both and neither shrinks the other", () => {
    const t = tool(1, "needle headline", "p", "x");
    const p = prose(0, "needle in a prompt");
    const withTools = buildIndex([p, t], { includeTools: true });
    const without = buildIndex([p, t], { includeTools: false });
    expect(scan(without, "needle").hits.map((h) => h.ordinal)).toEqual([0]);
    expect(scan(withTools, "needle").hits.map((h) => h.ordinal)).toEqual([0, 1]);
  });
});

describe("excerptAround", () => {
  it("returns short text whole and windows long text around the match", () => {
    expect(excerptAround("short text", 2, 3)).toBe("short text");
    const long = `${"a".repeat(200)}NEEDLE${"b".repeat(200)}`;
    const e = excerptAround(long, 200, 6);
    expect(e).toContain("NEEDLE");
    expect(e.startsWith("…")).toBe(true);
    expect(e.endsWith("…")).toBe(true);
    expect(e.length).toBeLessThanOrEqual(122);
  });
});

describe("hitKeyFor", () => {
  it("equals the list's literal keys", () => {
    const t = tool(1, "headline word", "preview word", "raw word");
    expect(t.id).toBe("t-000000000001");
    expect(hitKeyFor(t, "headline word")).toBe("t-000000000001:0");
    expect(hitKeyFor(t, "preview word")).toBe("t-000000000001:0:r");
    expect(hitKeyFor(t, "raw word")).toBe("t-000000000001:0:raw");
    expect(hitKeyFor(t, "absent")).toBeNull();
    expect(hitKeyFor(t, "")).toBeNull();
  });

  it("prefers a prompt/answer run over tool output and names the item index", () => {
    const t = mkTurn(4, {
      role: "assistant",
      items: [
        { item: "Prose", text: "first" },
        { item: "Prose", text: "the needle is here" },
      ],
    });
    expect(hitKeyFor(t, "needle")).toBe("t-000000000004:1");
  });

  it("falls back to a thinking block when no prompt or answer run matches", () => {
    const t = mkTurn(4, {
      role: "assistant",
      items: [
        { item: "Thinking", empty: false, len: 20, text: "the needle, privately" },
        { item: "Prose", text: "the needle, aloud" },
      ],
    });
    expect(hitKeyFor(t, "aloud")).toBe("t-000000000004:1");
    expect(hitKeyFor(t, "needle")).toBe("t-000000000004:1");
    expect(hitKeyFor(t, "privately")).toBe("t-000000000004:0");
  });
});

describe("coverageCaption", () => {
  it("states N of M plainly", () => {
    expect(coverageCaption(60, 100)).toBe("Tool output and other text (60 of 100 turns loaded)");
    expect(coverageCaption(100, 100)).toBe("Tool output and other text (100 of 100 turns loaded)");
  });
});

describe("step", () => {
  it("wraps both ways and is -1 when empty", () => {
    expect(step(0, -1, 1)).toBe(-1);
    expect(step(3, -1, 1)).toBe(0);
    expect(step(3, -1, -1)).toBe(2);
    expect(step(3, 2, 1)).toBe(0);
    expect(step(3, 0, -1)).toBe(2);
  });
});
