import { describe, expect, it } from "vitest";
import { badgeCount, boardAsOf, flattenAsks, freshness, isNoSlate, ownPosts, ownPostsDetailed, sessionShort, splitAsks } from "./boardRows";
import { SID, board, card, who } from "./boardRows.testkit";

describe("sessionShort mirrors the server rule", () => {
  it("takes the first four chars of an ordinary id", () => {
    expect(sessionShort(SID)).toBe("8f2a");
    expect(sessionShort("8f2a5b7c99")).toBe("8f2a");
  });
  it("takes the last four of a UUIDv7", () => {
    expect(sessionShort("01a025fd-51eb-7cd3-86f2-95261769cb14")).toBe("cb14");
    expect(sessionShort("01a025fd-6a00-7e11-9d0a-0123456789ab")).toBe("89ab");
  });
  it("a 7 in the version slot of a non-UUID shape is not v7, and empty is ?", () => {
    expect(sessionShort("01a025fd-51eb-7cd3-86f2-zzzz")).toBe("01a0");
    expect(sessionShort("")).toBe("?");
    expect(sessionShort(undefined)).toBe("?");
  });
});

describe("splitAsks", () => {
  const asks = [
    card(1, "ask", { to: "claude" }),
    card(2, "ask", { to: "you", answers: 1 }),
    card(3, "ask", { to: "you" }),
    card(4, "ask"),
    card(5, "ask", { to: "claude", answers: 2 }),
    card(6, "ask", { to: "you" }),
  ];
  it("puts open asks to the operator first, then other open, answered muted last", () => {
    const g = splitAsks(asks);
    expect(g.forYou.map((c) => c.seq)).toEqual([6, 3]);
    expect(g.other.map((c) => c.seq)).toEqual([4, 1]);
    expect(g.answered.map((c) => c.seq)).toEqual([2, 5]);
    expect(flattenAsks(g).map((c) => c.seq)).toEqual([6, 3, 4, 1, 2, 5]);
  });
});

describe("ownPosts", () => {
  const b = board({
    now: [card(1, "now", { who: who({ session_short: "8f2a" }) })],
    ask: [card(2, "ask", { who: who({ session_short: "8f2a", origin: "human", harness: "spa" }) })],
    take: [card(3, "take", { who: who({ session_short: "1111" }) }), card(4, "take", { who: who({ session_short: "8f2a" }) })],
  });
  it("keeps this session's agent posts, newest first, and drops human and other sessions", () => {
    expect(ownPosts(b, SID).map((c) => c.seq)).toEqual([4, 1]);
  });
  it("is empty without a sid", () => {
    expect(ownPosts(b, undefined)).toEqual([]);
  });
  it("two sessions with the same short but different harnesses never collide when the harness is given", () => {
    const c = board({
      take: [
        card(1, "take", { who: who({ session_short: "8f2a", harness: "claude" }) }),
        card(2, "take", { who: who({ session_short: "8f2a", harness: "omp" }) }),
      ],
    });
    expect(ownPosts(c, SID, "claude").map((x) => x.seq)).toEqual([1]);
    expect(ownPosts(c, SID, "omp").map((x) => x.seq)).toEqual([2]);
    // Harness omitted: today's behaviour (short only).
    expect(ownPosts(c, SID).map((x) => x.seq)).toEqual([2, 1]);
  });
  it("only an EMPTY harness on either side is unknown (match by short only); a differing non-empty card harness still excludes", () => {
    const c = board({
      take: [
        card(1, "take", { who: who({ session_short: "8f2a", harness: "" }) }),
        card(2, "take", { who: who({ session_short: "8f2a", harness: "omp" }) }),
      ],
    });
    // Empty terminal harness: short only.
    expect(ownPosts(c, SID, "").map((x) => x.seq)).toEqual([2, 1]);
    // Empty card harness with a known terminal harness is kept; a differing one still excludes.
    expect(ownPosts(c, SID, "claude").map((x) => x.seq)).toEqual([1]);
  });
});

describe("ownPosts with the full session id (BOARDID)", () => {
  const A = "8f2a1111-2222-4333-8444-555566667777";
  const B = "8f2a9999-2222-4333-8444-555566667777";
  const mk = (id: string | undefined, over: Record<string, string> = {}) => who({ session_short: "8f2a", ...(id ? { session_id: id } : {}), ...over });

  it("two same-harness sessions with a colliding short are told apart by the full id", () => {
    const b = board({
      take: [card(1, "take", { who: mk(A) }), card(2, "take", { who: mk(B) })],
      now: [card(3, "now", { who: mk(B) })],
    });
    expect(ownPostsDetailed(b, A, "claude")).toEqual([{ card: b.sections.take[0], exact: true }]);
    expect(ownPosts(b, B, "claude").map((c) => c.seq)).toEqual([3, 2]);
  });

  it("a card with a different full id is never own even when short and harness match", () => {
    const b = board({ take: [card(1, "take", { who: mk(B) })] });
    expect(ownPosts(b, A, "claude")).toEqual([]);
    expect(ownPosts(b, A)).toEqual([]);
  });

  it("cards without a full id fall back to the short and are flagged non-exact; mixed boards keep both", () => {
    const b = board({
      take: [card(1, "take", { who: mk(undefined) }), card(2, "take", { who: mk(A) }), card(3, "take", { who: mk(B) })],
    });
    expect(ownPostsDetailed(b, A, "claude").map((o) => [o.card.seq, o.exact])).toEqual([
      [2, true],
      [1, false],
    ]);
  });

  it("the full id match is case-sensitive and never matches a human post", () => {
    const b = board({
      take: [card(1, "take", { who: mk(A.toUpperCase()) }), card(2, "take", { who: mk(A, { origin: "human", harness: "spa" }) })],
    });
    expect(ownPosts(b, A, "claude")).toEqual([]);
  });
});

describe("badgeCount", () => {
  it("counts only open asks addressed to the operator", () => {
    const b = board({
      ask: [card(1, "ask", { to: "you" }), card(2, "ask", { to: "you", answers: 1 }), card(3, "ask", { to: "claude" }), card(4, "ask")],
      take: [card(5, "take", { to: "you" })],
      warn: [card(6, "warn")],
    });
    expect(badgeCount(b)).toBe(1);
    expect(badgeCount(undefined)).toBe(0);
    expect(badgeCount(board())).toBe(0);
  });
});

describe("freshness words", () => {
  it("names the newest card's age, or no posts", () => {
    expect(freshness([])).toBe("no posts");
    expect(freshness([card(1, "take", { age_secs: 600 }), card(2, "take", { age_secs: 240 })])).toBe("newest 4m ago");
    expect(freshness([card(1, "take", { age_secs: 30 })])).toBe("newest 30s ago");
    expect(freshness([card(1, "take", { age_secs: -5 })])).toBe("age unknown");
  });
  it("words the head seq", () => {
    expect(boardAsOf(board({}, 42))).toBe("board as of seq 42");
  });
});

describe("isNoSlate", () => {
  it("recognises the 404 problem and nothing else", () => {
    expect(isNoSlate("SlateApiError: Not Found: slate-unknown: no slate \"x\"")).toBe(true);
    expect(isNoSlate("404 Not Found")).toBe(false);
    expect(isNoSlate("Error: upstream said 404 for slate-unknownish")).toBe(true);
    expect(isNoSlate("Bad Gateway: proxy returned 404")).toBe(false);
    expect(isNoSlate("TypeError: Failed to fetch")).toBe(false);
    expect(isNoSlate(null)).toBe(false);
  });
});
