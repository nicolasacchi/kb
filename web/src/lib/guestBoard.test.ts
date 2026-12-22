// GSPA1 - the Guests board's pure derivations and its words.
import { describe, expect, it } from "vitest";
import type { GuestAccessRow, GuestActRow, GuestGrant } from "../api/guest";
import {
  actSentence,
  agoText,
  bytesText,
  callTarget,
  cardControl,
  collapseCalls,
  endsText,
  grantChip,
  inText,
  issueCommand,
  lastCallText,
  meterPct,
  newerCount,
  notKeptText,
  NOT_ADMITTED_TEXT,
  orderGrants,
  pauseLine,
  pauseWhyText,
  reachRows,
  refusedNotice,
  revokeCommand,
} from "./guestBoard";

const NOW_S = 1_800_000_000;
const NOW = NOW_S * 1000;

function grant(over: Partial<GuestGrant> = {}): GuestGrant {
  return {
    id: "abcd1234",
    label: "acme-bot",
    created: NOW_S - 86400,
    expires: NOW_S + 12 * 86400 + 3600,
    state: "live",
    paused: null,
    effective_paused: false,
    drop: false,
    kbs: { granted: ["docs"], effective: ["docs"], blocked: [] },
    last_call_at: null,
    stats24h: { calls: 0, reads: 0, searches: 0, lists: 0, refusals: 0, throttled: 0, bytes_out: 0, distinct_docs: 0 },
    budget: { bytes: { cap: 100, used: 0 }, docs: { cap: 10, used: 0 } },
    networks: [],
    pending_drops: 0,
    ...over,
  };
}

function call(seq: number, over: Partial<GuestAccessRow> = {}): GuestAccessRow {
  return { seq, at: NOW_S - seq, grant: "abcd1234", verb: "read", net: "203.0.113.0/24", bytes_out: 100, status: 200, kb: "docs", doc: "d1", ...over };
}

describe("collapseCalls", () => {
  it("folds consecutive reads of one document by one key into one row with a count and a size sum", () => {
    const runs = collapseCalls([call(5), call(4), call(3)]);
    expect(runs).toHaveLength(1);
    expect(runs[0].count).toBe(3);
    expect(runs[0].bytes_out).toBe(300);
    expect(runs[0].row.seq).toBe(5);
    expect(runs[0].oldest_at).toBe(NOW_S - 3);
  });

  it("keeps a different document, a different key, a different status and a non-read apart", () => {
    expect(collapseCalls([call(5), call(4, { doc: "d2" })])).toHaveLength(2);
    expect(collapseCalls([call(5), call(4, { grant: "ffff0000" })])).toHaveLength(2);
    expect(collapseCalls([call(5), call(4, { status: 404 })])).toHaveLength(2);
    expect(collapseCalls([call(5, { verb: "search" }), call(4, { verb: "search" })])).toHaveLength(2);
  });

  it("does not fold reads that name no document, and only folds neighbours", () => {
    expect(collapseCalls([call(5, { doc: undefined }), call(4, { doc: undefined })])).toHaveLength(2);
    // read A, read B, read A again: the second A is not adjacent to the first.
    expect(collapseCalls([call(5), call(4, { doc: "d2" }), call(3)])).toHaveLength(3);
  });
});

describe("newerCount", () => {
  it("is how far the overview's head is ahead of the head the feed was loaded at", () => {
    expect(newerCount(130, 120)).toBe(10);
  });
  it("is zero when the feed is current, ahead, or either head is unknown", () => {
    expect(newerCount(120, 120)).toBe(0);
    expect(newerCount(100, 120)).toBe(0);
    expect(newerCount(null, 120)).toBe(0);
    expect(newerCount(130, undefined)).toBe(0);
  });
});

describe("words", () => {
  it("says a pause as a sentence: the daemon's budget words, the operator's hand, an unknown word as it is", () => {
    expect(pauseLine({ at: 1, by: "daemon", via: "daemon", why: "budget-docs" })).toBe(
      "paused by the daemon: daily document budget reached",
    );
    expect(pauseWhyText("budget-bytes")).toBe("daily data budget reached");
    expect(pauseWhyText("manual")).toBe("stopped by hand");
    expect(pauseWhyText("a-new-word")).toBe("a-new-word");
    expect(pauseLine({ at: 1, by: "nik", via: "spa", why: "manual" })).toBe("paused by nik: stopped by hand");
  });

  it("makes control characters in a daemon-sent word visible", () => {
    expect(pauseWhyText("x\u202ey")).toBe("x\\u{202e}y");
  });

  it("last call: an age, else 'no calls since the log began', never the word online", () => {
    expect(lastCallText(grant({ last_call_at: NOW_S - 180 }), NOW_S - 86400, NOW)).toBe("last call 3 min ago");
    const none = lastCallText(grant(), NOW_S - 86400, NOW);
    expect(none.startsWith("no calls since the log began ")).toBe(true);
    expect(lastCallText(grant(), null, NOW)).toBe("no calls recorded yet");
    for (const t of [none, agoText(NOW_S - 5, NOW), inText(NOW_S + 5, NOW), endsText(grant(), NOW)]) {
      expect(t.toLowerCase()).not.toContain("online");
    }
  });

  it("ages and countdowns", () => {
    expect(agoText(NOW_S - 30, NOW)).toBe("just now");
    expect(agoText(NOW_S - 3 * 3600, NOW)).toBe("3 h ago");
    expect(agoText(NOW_S - 2 * 86400, NOW)).toBe("2 days ago");
    expect(inText(NOW_S + 12 * 86400 + 5, NOW)).toBe("in 12 days");
    expect(inText(NOW_S + 3 * 3600 + 5, NOW)).toBe("in 3 hours");
    expect(inText(NOW_S + 10, NOW)).toBe("in under a minute");
  });

  it("ends: a live key says when and in how long; an ended key says it ended", () => {
    expect(endsText(grant(), NOW)).toContain("in 12 days");
    expect(endsText(grant({ state: "expired" }), NOW).startsWith("ended ")).toBe(true);
    expect(endsText(grant({ state: "revoked" }), NOW)).toContain("revoked");
  });

  it("sizes and meters", () => {
    expect(bytesText(512)).toBe("512 B");
    expect(bytesText(1536)).toBe("1.5 KB");
    expect(bytesText(16 * 1024 * 1024)).toBe("16 MB");
    expect(meterPct(50, 200)).toBe(25);
    expect(meterPct(500, 200)).toBe(100);
    expect(meterPct(0, 0)).toBe(0);
    expect(meterPct(1, 0)).toBe(100);
  });

  it("a query that was not kept says how long it was", () => {
    expect(notKeptText(12)).toBe("a query of 12 characters (not kept)");
    expect(notKeptText(undefined)).toBe("a search");
  });

  it("the refused-traffic notice is absent at zero and says all three numbers otherwise", () => {
    expect(refusedNotice({ failures: 0, throttled: 0, dead_presentations: 0, since: NOW_S }, NOW)).toBeNull();
    const t = refusedNotice({ failures: 4, throttled: 2, dead_presentations: 1, since: NOW_S }, NOW);
    expect(t).toMatch(/^4 refused, 2 throttled, 1 with a dead key, since /);
  });
});

describe("keys", () => {
  it("orders live keys first, then paused, then ended, keeping the daemon's order inside a group", () => {
    const a = grant({ id: "aaaaaaaa", state: "expired" });
    const b = grant({ id: "bbbbbbbb", effective_paused: true });
    const c = grant({ id: "cccccccc" });
    const d = grant({ id: "dddddddd" });
    expect(orderGrants([a, b, c, d]).map((g) => g.id)).toEqual(["cccccccc", "dddddddd", "bbbbbbbb", "aaaaaaaa"]);
    expect(grantChip(b)).toBe("paused");
    expect(grantChip(grant({ state: "not-yet" }))).toBe("not yet");
  });

  it("a corpus the key names but cannot reach carries the daemon's reason, or 'not in the ceiling'", () => {
    const g = grant({ kbs: { granted: ["docs", "private", "old"], effective: ["docs"], blocked: ["private"] } });
    const rows = reachRows(g, [{ kb: "private", why: "personal corpus" }]);
    expect(rows).toEqual([
      { name: "docs", reaches: true, why: null },
      { name: "private", reaches: false, why: "personal corpus" },
      { name: "old", reaches: false, why: "not in the ceiling" },
    ]);
  });

  it("the revoke and issue lines are built only from names that are safe to paste into a shell", () => {
    expect(revokeCommand("abcd1234")).toBe("kb guest revoke abcd1234");
    expect(revokeCommand("abcd1234; rm -rf /")).toBeNull();
    expect(issueCommand(["docs", "notes"])).toBe("kb guest issue --label <name> --kb docs,notes");
    expect(issueCommand(["docs;x"])).toBe("kb guest issue --label <name> --kb a,b");
    expect(issueCommand([])).toBe("kb guest issue --label <name> --kb a,b");
  });
});

describe("cardControl: Resume is the only widening control", () => {
  const o = { ledger_unreadable: null };
  it("a live key that is running offers Pause, enabled whether or not the session is admitted", () => {
    expect(cardControl(grant(), o, false)).toEqual({ kind: "pause", disabled: false, caption: null });
    expect(cardControl(grant(), o, true).kind).toBe("pause");
  });
  it("a key with its own pause offers Resume, disabled with the caption unless admitted", () => {
    const g = grant({ effective_paused: true, paused: { at: 1, by: "nik", via: "spa", why: "manual" } });
    expect(cardControl(g, o, false)).toEqual({ kind: "resume", disabled: true, caption: NOT_ADMITTED_TEXT });
    expect(cardControl(g, o, true)).toEqual({ kind: "resume", disabled: false, caption: null });
  });
  it("a key paused only by the global pause cannot be resumed from its card", () => {
    const c = cardControl(grant({ effective_paused: true }), o, true);
    expect(c.kind).toBe("resume");
    expect(c.disabled).toBe(true);
    expect(c.caption).toContain("Resume all");
  });
  it("an unreadable ledger disables the card, and an ended key has no button", () => {
    expect(cardControl(grant(), { ledger_unreadable: "bad line" }, true).disabled).toBe(true);
    expect(cardControl(grant({ state: "revoked" }), o, true).kind).toBe("none");
  });
});

describe("actSentence", () => {
  const labelOf = (id: string) => (id === "abcd1234" ? "acme-bot" : id);
  const act = (over: Partial<GuestActRow>): GuestActRow => ({ seq: 1, at: NOW_S, kind: "paused", by: "nik", via: "spa", ...over });
  it("names who did what to which key, and why", () => {
    expect(actSentence(act({ grant: "abcd1234", why: "manual" }), labelOf)).toBe("nik paused acme-bot (stopped by hand, on the board)");
    expect(actSentence(act({ kind: "resumed", grant: "*", via: "api" }), labelOf)).toBe("nik resumed every key (by a script)");
    expect(actSentence(act({ by: "daemon", via: "daemon", grant: "abcd1234", why: "budget-docs" }), labelOf)).toBe(
      "the daemon paused acme-bot (daily document budget reached)",
    );
  });
  it("an act kind this board does not know is shown, not hidden", () => {
    expect(actSentence(act({ kind: "from-the-future" }), labelOf)).toContain("from-the-future");
  });
});

describe("callTarget", () => {
  it("is corpus/document, the corpus alone, or nothing", () => {
    expect(callTarget(call(1, { rel: "notes/a.md" }))).toBe("docs/notes/a.md");
    expect(callTarget(call(1, { rel: undefined }))).toBe("docs/d1");
    expect(callTarget(call(1, { doc: undefined, rel: undefined }))).toBe("docs");
    expect(callTarget(call(1, { kb: undefined, doc: undefined, rel: undefined }))).toBe("");
  });
});
