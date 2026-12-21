// SUBAG - the merge of child sessions and sidecar rows into cards, the transcript hrefs and the
// count texts. Every name and id is invented.

import { describe, expect, it } from "vitest";
import {
  compactCount,
  countLabel,
  mergeSubagents,
  sessionTranscriptHref,
  sidecarTranscriptHref,
  type SubagentChild,
  type SubagentSidecar,
} from "./convSubagents";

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
