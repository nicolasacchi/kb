import { describe, expect, it } from "vitest";
import {
  COLUMN_IDS,
  COLUMN_NAMES,
  GENERAL_LANE,
  attentionCount,
  columnsOf,
  lanesOf,
  moveCursor,
  nowRows,
  orderCards,
  orderSlates,
  readingOrder,
  seenChipFor,
  seenLabel,
  seenTitle,
  questionsForYou,
  splitQuiet,
  takesBySession,
  QUIET_AFTER_SECS,
  warnRows,
  SEEN_KINDS,
} from "./slateLanes";
import type {
  SlateBoardCard,
  SlateBoardSections,
  SlateCounts,
  SlateKind,
  SlateSummary,
} from "../api/slateTypes";

function card(
  seq: number,
  over: Partial<SlateBoardCard> & { kind?: SlateKind } = {},
): SlateBoardCard {
  return {
    seq,
    id: `e_${seq}`,
    kind: over.kind ?? "found",
    line: `line ${seq}`,
    who: {
      origin: "agent",
      harness: "claude",
      session_short: "4b7e",
      tag: "claude/4b7e",
    },
    age_secs: 60,
    tier: "folded",
    marks: 0,
    pinned: false,
    contested: false,
    body: null,
    marks_by: [],
    has_sketch: false,
    ...over,
  } as SlateBoardCard;
}

const EMPTY_SECTIONS: SlateBoardSections = {
  now: [],
  warn: [],
  hand: [],
  ask: [],
  take: [],
  found_idea: [],
  tried: [],
};

function counts(over: Partial<SlateCounts> = {}): SlateCounts {
  return {
    now: 0,
    warn: 0,
    hand_unack: 0,
    ask_open: 0,
    take_live: 0,
    take_stale: 0,
    take_contested: 0,
    found: 0,
    idea: 0,
    tried: 0,
    ...over,
  };
}

describe("orderCards — pinned, then marks descending, then newest first", () => {
  it("is the digest's own order", () => {
    const cards = [
      card(10),
      card(20, { marks: 3 }),
      card(30, { pinned: true }),
      card(40, { marks: 1 }),
      card(50),
      card(60, { pinned: true, marks: 9 }),
    ];
    expect(orderCards(cards).map((c) => c.seq)).toEqual([60, 30, 20, 40, 50, 10]);
  });

  it("puts a pinned card first even with zero marks and the oldest seq", () => {
    const cards = [card(99, { marks: 5 }), card(1, { pinned: true })];
    expect(orderCards(cards)[0].seq).toBe(1);
  });

  it("never mutates its input", () => {
    const cards = [card(1), card(2)];
    const copy = cards.map((c) => c.seq);
    orderCards(cards);
    expect(cards.map((c) => c.seq)).toEqual(copy);
  });

  it("is total on an empty list", () => {
    expect(orderCards([])).toEqual([]);
  });
});

describe("columnsOf — five columns, named, always present", () => {
  it("emits exactly the five section columns in reading order", () => {
    const cols = columnsOf(EMPTY_SECTIONS);
    expect(cols.map((c) => c.id)).toEqual([
      "hand",
      "ask",
      "take",
      "found_idea",
      "tried",
    ]);
    expect(cols.map((c) => c.name)).toEqual(COLUMN_IDS.map((id) => COLUMN_NAMES[id]));
  });

  it("renders an EMPTY column rather than dropping it (the layout must not move)", () => {
    const cols = columnsOf(undefined);
    expect(cols).toHaveLength(5);
    expect(cols.every((c) => c.cards.length === 0)).toBe(true);
  });

  it("orders each column's cards", () => {
    const cols = columnsOf({
      ...EMPTY_SECTIONS,
      found_idea: [card(1), card(2, { pinned: true }), card(3, { marks: 2 })],
    });
    const fi = cols.find((c) => c.id === "found_idea")!;
    expect(fi.cards.map((c) => c.seq)).toEqual([2, 3, 1]);
  });

  it("NOW and WARN are the band, never a column", () => {
    expect(COLUMN_IDS).not.toContain("now" as never);
    expect(COLUMN_IDS).not.toContain("warn" as never);
  });
});

describe("lanesOf — swimlanes, general lane included", () => {
  const sections: SlateBoardSections = {
    ...EMPTY_SECTIONS,
    found_idea: [
      card(1, { topic: "v7" }),
      card(2, { topic: "perf" }),
      card(3),
      card(4, { topic: "v7" }),
    ],
    ask: [card(5, { kind: "ask", topic: "perf" })],
  };

  it("makes one lane per topic in the board's topic order, general LAST", () => {
    const lanes = lanesOf(sections, ["v7", "perf"]);
    expect(lanes.map((l) => l.label)).toEqual(["v7", "perf", GENERAL_LANE]);
    expect(lanes[lanes.length - 1].topic).toBeNull();
  });

  it("gives every lane the same five columns, filtered to its own cards", () => {
    const lanes = lanesOf(sections, ["v7", "perf"]);
    const v7 = lanes[0];
    expect(v7.columns.map((c) => c.id)).toEqual([...COLUMN_IDS]);
    expect(v7.columns.find((c) => c.id === "found_idea")!.cards.map((c) => c.seq)).toEqual([4, 1]);
    expect(v7.total).toBe(2);
    const perf = lanes[1];
    expect(perf.total).toBe(2);
  });

  it("picks up a topic that only exists on a card, after the reported ones", () => {
    const lanes = lanesOf(
      { ...EMPTY_SECTIONS, found_idea: [card(1, { topic: "ghost" })] },
      ["v7"],
    );
    expect(lanes.map((l) => l.label)).toEqual(["v7", "ghost"]);
  });

  it("drops an EMPTY general lane, but always renders at least one lane", () => {
    const lanes = lanesOf({ ...EMPTY_SECTIONS, found_idea: [card(1, { topic: "v7" })] }, ["v7"]);
    expect(lanes.map((l) => l.label)).toEqual(["v7"]);
    expect(lanesOf(EMPTY_SECTIONS, []).map((l) => l.label)).toEqual([GENERAL_LANE]);
  });
});

describe("nowRows / warnRows — the band", () => {
  it("orders NOW rows by the board's topic order with general last", () => {
    const rows = nowRows(
      {
        ...EMPTY_SECTIONS,
        now: [
          card(10, { kind: "now" }),
          card(20, { kind: "now", topic: "perf" }),
          card(30, { kind: "now", topic: "v7" }),
        ],
      },
      ["v7", "perf"],
    );
    expect(rows.map((r) => r.label)).toEqual(["v7", "perf", GENERAL_LANE]);
  });

  it("labels an untopicked NOW with the general lane's dash", () => {
    const rows = nowRows({ ...EMPTY_SECTIONS, now: [card(1, { kind: "now" })] });
    expect(rows[0].label).toBe(GENERAL_LANE);
    expect(rows[0].topic).toBeNull();
  });

  it("returns warn rows ordered and never truncated (a warn never ages out)", () => {
    const warns = warnRows({
      ...EMPTY_SECTIONS,
      warn: [card(1, { kind: "warn" }), card(2, { kind: "warn", pinned: true })],
    });
    expect(warns.map((c) => c.seq)).toEqual([2, 1]);
  });

  it("is total on undefined sections", () => {
    expect(nowRows(undefined)).toEqual([]);
    expect(warnRows(undefined)).toEqual([]);
  });
});

describe("attentionCount — the four terms, and only the four", () => {
  it("sums unacked hands + open asks + contested takes + stale takes", () => {
    expect(
      attentionCount(
        counts({ hand_unack: 2, ask_open: 3, take_contested: 1, take_stale: 4 }),
      ),
    ).toBe(10);
  });

  it("ignores every OTHER count — a busy board with nothing to attend to is 0", () => {
    expect(
      attentionCount(
        counts({ now: 9, warn: 9, take_live: 9, found: 9, idea: 9, tried: 9 }),
      ),
    ).toBe(0);
  });

  it("is 0 (never null, never NaN) when the counts are missing", () => {
    expect(attentionCount(undefined)).toBe(0);
    expect(attentionCount({} as SlateCounts)).toBe(0);
  });

});

const slate = (slug: string, over: Partial<SlateSummary> = {}): SlateSummary =>
  ({
    slug,
    head_seq: 1,
    generation: 1,
    updated_unix: 0,
    closed: false,
    topics: [],
    counts: counts(),
    ...over,
  }) as SlateSummary;

describe("questionsForYou — the nav badge counts only the operator's questions", () => {
  it("is 0 for 16 open asks that are not addressed to the operator", () => {
    const slates = [
      slate("a", { ask_for_you: 0, counts: counts({ ask_open: 10, hand_unack: 3 }) }),
      slate("b", { ask_for_you: 0, counts: counts({ ask_open: 6, take_stale: 2, take_contested: 1 }) }),
    ];
    expect(questionsForYou(slates)).toBe(0);
  });

  it("counts two addressed ones", () => {
    expect(questionsForYou([slate("a", { ask_for_you: 1 }), slate("b", { ask_for_you: 1 })])).toBe(2);
  });

  it("counts a closed slate and a missing ask_for_you as 0, and is 0 while loading", () => {
    expect(
      questionsForYou([
        slate("shut", { closed: true, ask_for_you: 4 }),
        slate("old-daemon", { counts: counts({ ask_open: 5 }) }),
      ]),
    ).toBe(0);
    expect(questionsForYou(undefined)).toBe(0);
    expect(questionsForYou([])).toBe(0);
  });
});

describe("orderSlates — questions first, then newest, closed last", () => {
  it("ranks by question, then recency, then slug", () => {
    const rows = orderSlates([
      slate("c", { updated_unix: 10 }),
      slate("a", { updated_unix: 1, ask_for_you: 1 }),
      slate("b", { updated_unix: 20, counts: counts({ hand_unack: 9 }) }),
      slate("d", { updated_unix: 5, ask_for_you: 7 }),
      slate("e", { updated_unix: 10 }),
    ]);
    expect(rows.map((r) => r.slug)).toEqual(["d", "a", "b", "c", "e"]);
  });

  it("sinks a closed slate below every open one, however new", () => {
    const rows = orderSlates([
      slate("closed", { closed: true, updated_unix: 99, ask_for_you: 9 }),
      slate("open"),
    ]);
    expect(rows.map((r) => r.slug)).toEqual(["open", "closed"]);
  });

  it("is total on undefined", () => {
    expect(orderSlates(undefined)).toEqual([]);
  });
});

describe("splitQuiet — 14 days without a post", () => {
  const nowSecs = 1_800_000_000;
  const at = (slug: string, age: number, over: Partial<SlateSummary> = {}) =>
    slate(slug, { updated_unix: nowSecs - age, ...over });

  it("splits at 14 days", () => {
    const { shown, quiet } = splitQuiet(
      [at("fresh", QUIET_AFTER_SECS - 1), at("old", QUIET_AFTER_SECS)],
      nowSecs * 1000,
    );
    expect(QUIET_AFTER_SECS).toBe(14 * 86_400);
    expect(shown.map((s) => s.slug)).toEqual(["fresh"]);
    expect(quiet.map((s) => s.slug)).toEqual(["old"]);
  });

  it("never hides a quiet slate with a question for the operator", () => {
    const { shown, quiet } = splitQuiet(
      [at("asks", 90 * 86_400, { ask_for_you: 1 }), at("old", 90 * 86_400)],
      nowSecs * 1000,
    );
    expect(shown.map((s) => s.slug)).toEqual(["asks"]);
    expect(quiet.map((s) => s.slug)).toEqual(["old"]);
  });

  it("shows the newest 5 when all are quiet", () => {
    const rows = orderSlates(
      [1, 2, 3, 4, 5, 6, 7].map((n) => at(`s${n}`, (20 + n) * 86_400)),
    );
    const { shown, quiet } = splitQuiet(rows, nowSecs * 1000);
    expect(shown.map((s) => s.slug)).toEqual(["s1", "s2", "s3", "s4", "s5"]);
    expect(quiet.map((s) => s.slug)).toEqual(["s6", "s7"]);
  });
});

describe("takesBySession — exact session id only", () => {
  const take = (seq: number, session_id: string, age_secs: number, subject?: string) => ({
    seq,
    session_id,
    age_secs,
    line: `line ${seq}`,
    ...(subject ? { subject } : {}),
  });

  it("keeps the newest take across slates and counts the others", () => {
    const map = takesBySession(
      [
        slate("one", { live_takes: [take(1, "sid-a", 500, "old"), take(2, "sid-b", 30)] }),
        slate("two", { live_takes: [take(3, "sid-a", 60, "new"), take(4, "sid-a", 900, "older")] }),
      ],
      10_000_000,
    );
    expect(map.get("sid-a")).toEqual({ subject: "new", slug: "two", atUnix: 9940, more: 2 });
    expect(map.get("sid-b")).toEqual({ subject: "line 2", slug: "one", atUnix: 9970, more: 0 });
    expect(map.get("sid-")).toBeUndefined();
  });

  it("is empty while loading and on an older daemon", () => {
    expect(takesBySession(undefined, 0).size).toBe(0);
    expect(takesBySession([slate("x")], 0).size).toBe(0);
  });
});

describe("readingOrder + moveCursor — the j/k walk", () => {
  const sections: SlateBoardSections = {
    ...EMPTY_SECTIONS,
    now: [card(1, { kind: "now" })],
    warn: [card(2, { kind: "warn" })],
    hand: [card(3, { kind: "hand" })],
    ask: [card(4, { kind: "ask" })],
    take: [card(5, { kind: "take" })],
    found_idea: [card(6)],
    tried: [card(7, { kind: "tried" })],
  };

  it("walks the band then each column left to right", () => {
    expect(readingOrder(sections, []).map((c) => c.seq)).toEqual([1, 2, 3, 4, 5, 6, 7]);
  });

  it("covers every card exactly once in swimlane mode too", () => {
    const swim = readingOrder(sections, [], true).map((c) => c.seq).sort((a, b) => a - b);
    expect(swim).toEqual([1, 2, 3, 4, 5, 6, 7]);
  });

  it("clamps at both ends instead of wrapping", () => {
    const order = readingOrder(sections, []);
    expect(moveCursor(order, null, 1)).toBe(1);
    expect(moveCursor(order, null, -1)).toBe(7);
    expect(moveCursor(order, 1, -1)).toBe(1);
    expect(moveCursor(order, 7, 1)).toBe(7);
    expect(moveCursor(order, 4, 1)).toBe(5);
    expect(moveCursor(order, 4, -1)).toBe(3);
  });

  it("recovers to the first card when the cursor's card has left the board", () => {
    expect(moveCursor(readingOrder(sections, []), 999, 1)).toBe(1);
  });

  it("is null on an empty board", () => {
    expect(moveCursor([], null, 1)).toBeNull();
    expect(moveCursor([], 3, 1)).toBeNull();
  });
});

// ── D27 · seen chips ─────────────────────────────────────────────────────

describe("seenLabel", () => {
  it("counts the served sessions", () => {
    expect(seenLabel(["codex/8f2a"])).toBe("seen by 1");
    expect(seenLabel(["codex/8f2a", "claude/4b7e"])).toBe("seen by 2");
  });

  it("never flashes a confident zero", () => {
    expect(seenLabel([])).toBeNull();
    expect(seenLabel(undefined)).toBeNull();
    expect(seenLabel(null)).toBeNull();
  });

  it("says SERVED on hover — a cursor is attribution, not a read receipt", () => {
    expect(seenTitle(["codex/8f2a", "claude/4b7e"])).toBe(
      "served to codex/8f2a, claude/4b7e",
    );
    expect(seenTitle([])).toBeUndefined();
  });
});

describe("seenChipFor", () => {
  const seen = ["codex/8f2a", "claude/4b7e"];

  it("chips a whole-tier hand with the count and the hover list", () => {
    expect(
      seenChipFor(card(9, { kind: "hand", tier: "whole", seen_by: seen })),
    ).toEqual({ label: "seen by 2", title: "served to codex/8f2a, claude/4b7e" });
  });

  it("chips exactly the three kinds the digest chips (never a WARN)", () => {
    // kb-core's `item_text` gates on NOW/HAND/ASK at whole tier
    // (`seen_by_renders_on_three_kinds_at_whole_tier_only`); the board is a
    // second presenter over the same projection, so it gates identically.
    expect([...SEEN_KINDS]).toEqual(["now", "hand", "ask"]);
    for (const kind of SEEN_KINDS) {
      expect(
        seenChipFor(card(1, { kind, tier: "whole", seen_by: seen })),
        kind,
      ).not.toBeNull();
    }
    for (const kind of ["warn", "take", "found", "idea", "tried"] as const) {
      expect(
        seenChipFor(card(1, { kind, tier: "whole", seen_by: seen })),
        kind,
      ).toBeNull();
    }
  });

  it("never chips a folded card, and never an unserved one", () => {
    expect(
      seenChipFor(card(2, { kind: "ask", tier: "folded", seen_by: seen })),
    ).toBeNull();
    expect(seenChipFor(card(3, { kind: "ask", tier: "whole", seen_by: [] }))).toBeNull();
    expect(seenChipFor(card(4, { kind: "ask", tier: "whole" }))).toBeNull();
  });
});

describe("sessions_served is not a rank term", () => {
  const row = (slug: string, served: number | undefined): SlateSummary =>
    ({
      slug,
      head_seq: 1,
      generation: 1,
      updated_unix: 0,
      closed: false,
      topics: [],
      counts: counts({ hand_unack: 1 }),
      sessions_served: served,
    }) as SlateSummary;

  it("orderSlates ignores it entirely (question/recency/slug only)", () => {
    expect(orderSlates([row("a", 0), row("b", 99)]).map((r) => r.slug)).toEqual([
      "a",
      "b",
    ]);
    expect(
      orderSlates([row("b", 99), row("a", undefined)]).map((r) => r.slug),
    ).toEqual(["a", "b"]);
  });
});
