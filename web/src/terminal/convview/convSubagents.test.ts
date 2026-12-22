// SUBAG - the merge of child sessions and sidecar rows into cards, the transcript hrefs, where a
// card's turns are read from and the count texts. Every name and id is invented.

import { describe, expect, it } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import {
  cardDigest,
  compactCount,
  countLabel,
  mergeSubagents,
  ownTurns,
  sessionTranscriptHref,
  sidecarAgentId,
  sidecarTranscriptHref,
  stableCardIds,
  turnsSource,
  type SubagentChild,
  type SubagentSidecar,
} from "./convSubagents";
import { groupTurns } from "./convKinds";
import { mkTurn } from "./convTurnsFixture.testutil";

const child = (id: string, name: string, over: Partial<SubagentChild> = {}): SubagentChild => ({
  session_id: id,
  display_name: name,
  tool_calls: 4,
  error_count: 0,
  ...over,
});

const sidecar = (agent: string, over: Partial<SubagentSidecar> = {}): SubagentSidecar => ({
  agent_id: agent,
  files: 2,
  tokens: 1500,
  tool_calls: 9,
  errors: 0,
  ...over,
});

describe("mergeSubagents", () => {
  it("nothing served is no cards", () => {
    expect(mergeSubagents(undefined, undefined)).toEqual([]);
    expect(mergeSubagents([], [])).toEqual([]);
  });

  it("a child session alone opens its own session and has no token or file figure", () => {
    expect(mergeSubagents([child("child-1", "Scout", { tool_calls: 7, error_count: 2 })], undefined)).toEqual([
      { key: "s:child-1", name: "Scout", toolCalls: 7, errors: 2, tokens: null, files: null, open: { kind: "session", sessionId: "child-1" } },
    ]);
  });

  it("a child row without an error count reads as zero errors", () => {
    const row: SubagentChild = { session_id: "child-1", display_name: "Scout", tool_calls: 1 };
    expect(mergeSubagents([row], [])[0].errors).toBe(0);
  });

  it("a sidecar row alone opens the sidecar text and carries its own figures", () => {
    expect(mergeSubagents(undefined, [sidecar("agent-a1", { files: 3, tokens: 42_000, tool_calls: 11, errors: 1 })])).toEqual([
      { key: "a:0:agent-a1", name: "agent-a1", toolCalls: 11, errors: 1, tokens: 42_000, files: 3, open: { kind: "sidecar" } },
    ]);
  });

  it("a child and a sidecar row with the same name are one card that opens the session", () => {
    const cards = mergeSubagents([child("child-1", "scout", { tool_calls: 4, error_count: 1 })], [sidecar("scout", { tokens: 900, files: 5, errors: 3 })]);
    expect(cards).toEqual([
      { key: "s:child-1", name: "scout", toolCalls: 4, errors: 1, tokens: 900, files: 5, open: { kind: "session", sessionId: "child-1" } },
    ]);
  });

  it("a merged card takes the sidecar's error count when the child row has none", () => {
    const row: SubagentChild = { session_id: "child-1", display_name: "scout", tool_calls: 4 };
    expect(mergeSubagents([row], [sidecar("scout", { errors: 3 })])[0].errors).toBe(3);
  });

  it("names compare without case and surrounding whitespace", () => {
    const cards = mergeSubagents([child("child-1", "  Scout ")], [sidecar("SCOUT\t")]);
    expect(cards).toHaveLength(1);
    expect(cards[0].name).toBe("Scout");
    expect(cards[0].open).toEqual({ kind: "session", sessionId: "child-1" });
  });

  it("different names stay separate cards", () => {
    const cards = mergeSubagents([child("child-1", "scout")], [sidecar("scout-2")]);
    expect(cards.map((c) => c.open.kind)).toEqual(["session", "sidecar"]);
  });

  it("orders children first as served, then the sidecar rows no child claimed", () => {
    const cards = mergeSubagents(
      [child("child-b", "builder"), child("child-a", "auditor")],
      [sidecar("xray"), sidecar("auditor"), sidecar("yak")],
    );
    expect(cards.map((c) => c.name)).toEqual(["builder", "auditor", "xray", "yak"]);
    expect(cards.map((c) => c.key)).toEqual(["s:child-b", "s:child-a", "a:0:xray", "a:2:yak"]);
  });

  it("a sidecar row is claimed once: a second child of the same name keeps its own card", () => {
    const cards = mergeSubagents([child("child-1", "scout"), child("child-2", "scout")], [sidecar("scout")]);
    expect(cards).toHaveLength(2);
    expect(cards.map((c) => c.tokens)).toEqual([1500, null]);
  });

  it("a second sidecar row of the same name stays its own card", () => {
    const cards = mergeSubagents([child("child-1", "scout")], [sidecar("scout"), sidecar("scout", { tokens: 7 })]);
    expect(cards.map((c) => c.open.kind)).toEqual(["session", "sidecar"]);
    expect(cards[1].tokens).toBe(7);
  });

  it("empty names never merge and fall back to a readable name", () => {
    const cards = mergeSubagents([child("child-1", "  ")], [sidecar("")]);
    expect(cards.map((c) => c.name)).toEqual(["child-1", "subagent"]);
    expect(cards.map((c) => c.open.kind)).toEqual(["session", "sidecar"]);
  });
});

describe("where a card's turns are read from", () => {
  it("a sidecar card's key gives back the row's agent_id, verbatim", () => {
    const cards = mergeSubagents(undefined, [sidecar("agent-a1"), sidecar("team:lead 2"), sidecar(" padded ")]);
    expect(cards.map((c) => sidecarAgentId(c.key))).toEqual(["agent-a1", "team:lead 2", " padded "]);
  });

  it("a session card's key carries no agent_id", () => {
    const [card] = mergeSubagents([child("child-1", "Scout")], undefined);
    expect(sidecarAgentId(card.key)).toBeNull();
    expect(sidecarAgentId("a:x:scout")).toBeNull();
  });

  it("a sidecar card reads this session's capture, by agent_id", () => {
    const [card] = mergeSubagents(undefined, [sidecar("agent-a1")]);
    expect(turnsSource(card, "parent-1")).toEqual({ sessionId: "parent-1", agent: "agent-a1" });
  });

  it("a sidecar card has no source while this session is not known, or when its row has no agent_id", () => {
    const [named, unnamed] = mergeSubagents(undefined, [sidecar("agent-a1"), sidecar("")]);
    expect(turnsSource(named, undefined)).toBeNull();
    expect(turnsSource(named, "")).toBeNull();
    expect(turnsSource(unnamed, "parent-1")).toBeNull();
  });

  it("a session card reads the subagent's own session, whatever this session is", () => {
    const [card] = mergeSubagents([child("child-1", "scout")], [sidecar("scout")]);
    expect(turnsSource(card, "parent-1")).toEqual({ sessionId: "child-1", agent: null });
    expect(turnsSource(card, undefined)).toEqual({ sessionId: "child-1", agent: null });
  });
});

describe("what stays with a card across a rows update", () => {
  it("a sidecar card keeps its id when a row is served before it, though its key moves", () => {
    const before = mergeSubagents(undefined, [sidecar("builder")]);
    const after = mergeSubagents(undefined, [sidecar("auditor"), sidecar("builder")]);
    expect(before[0].key).not.toBe(after[1].key);
    expect(stableCardIds(before)).toEqual(["a:builder"]);
    expect(stableCardIds(after)).toEqual(["a:auditor", "a:builder"]);
  });

  it("a session card's id is its session, wherever it is served", () => {
    const cards = mergeSubagents([child("child-2", "auditor"), child("child-1", "scout")], [sidecar("builder")]);
    expect(stableCardIds(cards)).toEqual(["s:child-2", "s:child-1", "a:builder"]);
  });

  it("every card has an id of its own: rows that share an agent_id are told apart by their order", () => {
    const cards = mergeSubagents(undefined, [sidecar("scout"), sidecar("builder"), sidecar("scout"), sidecar("")]);
    const ids = stableCardIds(cards);
    expect(new Set(ids).size).toBe(4);
    expect(ids[0]).toBe("a:scout");
    expect(ids[1]).toBe("a:builder");
    // A row served before the pair leaves both where they were.
    const shifted = stableCardIds(mergeSubagents(undefined, [sidecar("auditor"), sidecar("scout"), sidecar("builder"), sidecar("scout")]));
    expect(shifted.slice(1)).toEqual(ids.slice(0, 3));
  });

  it("the digest moves with any figure of the row and with nothing else", () => {
    const [card] = mergeSubagents(undefined, [sidecar("builder", { files: 2, tokens: 1500, tool_calls: 9, errors: 0 })]);
    const [moved] = mergeSubagents(undefined, [sidecar("auditor"), sidecar("builder", { files: 2, tokens: 1500, tool_calls: 9, errors: 0 })]).slice(1);
    expect(cardDigest(moved)).toBe(cardDigest(card));
    const digests = [
      cardDigest(card),
      cardDigest({ ...card, toolCalls: 10 }),
      cardDigest({ ...card, errors: 1 }),
      cardDigest({ ...card, tokens: 1501 }),
      cardDigest({ ...card, files: 3 }),
      cardDigest({ ...card, tokens: null }),
      cardDigest({ ...card, files: null }),
    ];
    expect(new Set(digests).size).toBe(digests.length);
    // Figures do not run into each other.
    expect(cardDigest({ ...card, toolCalls: 1, errors: 23 })).not.toBe(cardDigest({ ...card, toolCalls: 12, errors: 3 }));
  });
});

describe("ownTurns", () => {
  const side = (ordinal: number, over: Partial<Turn> = {}): Turn => mkTurn(ordinal, { sidechain: true, agent_id: "agent-a1", ...over });

  it("a sidecar's turns, all marked as a sidechain, are every one of them a turn of the list", () => {
    const stored = [side(0), side(1, { role: "assistant" }), side(2, { role: "assistant" })];
    // As served, the turn list hides them all.
    expect(groupTurns(stored)).toMatchObject({ blocks: [], hiddenSubagentTurns: 3, visibleTurns: 0 });
    const own = ownTurns(stored);
    const grouped = groupTurns(own);
    expect(grouped.hiddenSubagentTurns).toBe(0);
    expect(grouped.visibleTurns).toBe(3);
    expect(grouped.blocks).toHaveLength(1);
    expect(grouped.blocks[0].human?.id).toBe(stored[0].id);
    expect(grouped.blocks[0].assistants.map((t) => t.id)).toEqual([stored[1].id, stored[2].id]);
  });

  it("changes only the mark, never the stored turn, and keeps an unmarked turn as it is", () => {
    const marked = side(0);
    const plain = mkTurn(1);
    const [a, b] = ownTurns([marked, plain]);
    expect(a).toEqual({ ...marked, sidechain: false });
    expect(marked.sidechain).toBe(true);
    expect(b).toBe(plain);
  });
});

// jsdom has no layout, so the sizes are pinned as source.
describe("convSubagents.css", () => {
  const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
  const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
  const css = nodeFs.readFileSync(dir + "convSubagents.css", "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  /** The declarations of the first rule whose selector list starts at `selector`. */
  const rule = (selector: string): string => {
    const at = css.indexOf(selector);
    expect(at, selector).toBeGreaterThanOrEqual(0);
    return css.slice(css.indexOf("{", at), css.indexOf("}", at));
  };

  it("the opened turns have a bounded height, and the main list's scroller scrolls inside it", () => {
    const turns = rule("\n.kb-convsub__turns {");
    expect(turns).toMatch(/max-height:\s*min\(/);
    expect(turns).toContain("display: flex");
    expect(turns).toContain("flex-direction: column");
  });

  it("the strip never takes the whole view, whatever its cards hold", () => {
    expect(rule("\n.kb-convsub {")).toMatch(/max-height:\s*\d+%/);
    expect(rule("\n.kb-convsub__list {")).toContain("overflow-y: auto");
    expect(rule("\n.kb-convsub__list[data-reading] {")).toMatch(/max-height:\s*min\(/);
  });

  it("a card whose turns are shown takes the full row", () => {
    expect(rule('\n.kb-convsub__card[data-turns="open"] {')).toContain("grid-column: 1 / -1");
  });

  it("on a phone the turns toggle is a touch target", () => {
    expect(rule(".kb-convview[data-phone] .kb-convsub__toggle")).toContain("min-height: var(--touch-min)");
  });

  it("on a phone a subagent's list pans as the main list does, without the main scroller's test id", () => {
    expect(rule(".kb-convview[data-phone] .kb-convsub__turns .kb-convview__scroll")).toContain("touch-action: pan-y");
    expect(css).not.toContain("convview-scroll");
  });
});

describe("transcript hrefs", () => {
  it("a session opens on its own session page, the id encoded", () => {
    expect(sessionTranscriptHref("0123abcd-0000-4000-8000-000000000001")).toBe("/sessions/0123abcd-0000-4000-8000-000000000001");
    expect(sessionTranscriptHref("a b/c")).toBe("/sessions/a%20b%2Fc");
  });

  it("a sidecar opens the raw view of the session's own page at the sidecar text", () => {
    expect(sidecarTranscriptHref("http://demo--abc123def456.artifacts.example.test")).toBe(
      "http://demo--abc123def456.artifacts.example.test/?raw=1#kb-session-sidecar-text",
    );
  });
});

describe("count texts", () => {
  it("compacts thousands and millions", () => {
    expect(compactCount(0)).toBe("0");
    expect(compactCount(999)).toBe("999");
    expect(compactCount(1500)).toBe("2k");
    expect(compactCount(45_200)).toBe("45k");
    expect(compactCount(1_234_567)).toBe("1.2M");
  });

  it("pluralises by count", () => {
    expect(countLabel(1, "tool call")).toBe("1 tool call");
    expect(countLabel(0, "tool call")).toBe("0 tool calls");
    expect(countLabel(3, "error")).toBe("3 errors");
  });
});
