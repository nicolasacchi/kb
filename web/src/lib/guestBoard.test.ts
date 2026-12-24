// GSPA1 - the Guests board's pure derivations and its words.
import { describe, expect, it } from "vitest";
import type { GuestAccessRow, GuestActRow, GuestGrant } from "../api/guest";
import {
  ACT_KINDS,
  ACT_LABELS,
  actSentence,
  agoText,
  bytesText,
  CALL_VERBS,
  callsKnown,
  callTarget,
  cardControl,
  cleanText,
  collapseCalls,
  dropsWaitText,
  endsText,
  filterLabel,
  grantChip,
  inText,
  issueCommand,
  keepOrder,
  keyTitle,
  labelResolver,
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
  sessionProjects,
  sessionRef,
  sessionsReach,
  sessionsTierLine,
  VERB_LABELS,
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

  it("a query that was not kept says how long it was; one that was only withheld says so instead", () => {
    expect(notKeptText(12)).toBe("a query of 12 characters (not kept)");
    expect(notKeptText(12, true)).toBe("a query of 12 characters (not kept)");
    expect(notKeptText(undefined)).toBe("a search");
    expect(notKeptText(12, false)).toBe("a query of 12 characters (text not shown to this browser)");
    expect(notKeptText(undefined, false)).toBe("a search (text not shown to this browser)");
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

  // The daemon puts EVERY corpus a key names and cannot reach in its top-level `blocked` list, with the reason, so a
  // corpus removed from the config reads with that reason: there is no "not in the ceiling" case on the wire.
  it("a corpus the key names but cannot reach carries the reason from the daemon's blocked list, and only that", () => {
    const g = grant({ kbs: { granted: ["docs", "private", "old"], effective: ["docs"], blocked: ["private", "old"] } });
    const rows = reachRows(g, [
      { kb: "private", why: "personal corpus" },
      { kb: "old", why: "not a configured corpus" },
    ]);
    expect(rows).toEqual([
      { name: "docs", reaches: true, why: null },
      { name: "private", reaches: false, why: "personal corpus" },
      { name: "old", reaches: false, why: "not a configured corpus" },
    ]);
    // A name the daemon listed nowhere is still shown as unreachable, never as reachable and never invented.
    const lone = reachRows(grant({ kbs: { granted: ["x"], effective: [], blocked: [] } }), []);
    expect(lone).toEqual([{ name: "x", reaches: false, why: "the daemon gave no reason" }]);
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

describe("cleanText: every string the board prints that it did not write itself", () => {
  it("makes control characters, every bidi control and the characters that draw as nothing visible", () => {
    const bidi = [0x061c, 0x200e, 0x200f, 0x202a, 0x202b, 0x202c, 0x202d, 0x202e, 0x2066, 0x2067, 0x2068, 0x2069];
    for (const cp of bidi) {
      const out = cleanText(`a${String.fromCodePoint(cp)}b`);
      expect(out, cp.toString(16)).toBe(`a\\u{${cp.toString(16)}}b`);
    }
    for (const cp of [0x00ad, 0x3164, 0x115f, 0x1160, 0x17b4, 0x17b5, 0x180e, 0xffa0, 0x034f, 0x0007, 0x200b, 0xfeff]) {
      expect(cleanText(String.fromCodePoint(cp)), cp.toString(16)).toBe(`\\u{${cp.toString(16)}}`);
    }
  });
  it("keeps ordinary text, accents and emoji as they are, and is idempotent", () => {
    expect(cleanText("acme-bot")).toBe("acme-bot");
    expect(cleanText("caf\u00e9 \u{1f600}")).toBe("caf\u00e9 \u{1f600}");
    const once = cleanText("x\u202ey\u00adz");
    expect(cleanText(once)).toBe(once);
  });
  it("two labels that differ only by an invisible character no longer look alike", () => {
    expect(cleanText("bot")).not.toBe(cleanText("bo\u00adt"));
    expect(cleanText("bot")).not.toBe(cleanText("bot\u3164"));
  });
});

describe("keepOrder: the cards are ordered once per visit", () => {
  const live = (id: string) => grant({ id });
  const paused = (id: string) => grant({ id, effective_paused: true, paused: { at: 1, by: "nik", via: "spa", why: "manual" } });
  it("the first call is orderGrants: live, then paused, then ended", () => {
    const gs = [paused("p1"), live("h"), paused("p2")];
    expect(keepOrder([], gs).ids).toEqual(orderGrants(gs).map((g) => g.id));
    expect(keepOrder([], gs).ids).toEqual(["h", "p1", "p2"]);
  });
  it("a key that changes state keeps its place; a new key goes last; a gone key is dropped", () => {
    const first = keepOrder([], [paused("p1"), live("h"), paused("p2")]);
    // h spends its budget and is paused: orderGrants alone would now put it after p1.
    const after = [paused("p1"), paused("h"), paused("p2")];
    expect(orderGrants(after).map((g) => g.id)).toEqual(["p1", "h", "p2"]);
    expect(keepOrder(first.ids, after).ids).toEqual(["h", "p1", "p2"]);
    const grown = keepOrder(first.ids, [...after, live("new"), paused("late")]);
    expect(grown.ids).toEqual(["h", "p1", "p2", "new", "late"]);
    expect(keepOrder(grown.ids, [live("new"), paused("p1")]).ids).toEqual(["p1", "new"]);
    expect(grown.grants.map((g) => g.id)).toEqual(grown.ids);
  });
});

describe("key names", () => {
  it("a label is cleaned, and shown with its id only when another key has the same label", () => {
    const a = grant({ id: "aaaaaaaa", label: "bot" });
    const b = grant({ id: "bbbbbbbb", label: "bot" });
    const c = grant({ id: "cccccccc", label: "other" });
    expect(keyTitle(a, [a, b, c])).toBe("bot (aaaaaaaa)");
    expect(keyTitle(b, [a, b, c])).toBe("bot (bbbbbbbb)");
    expect(keyTitle(c, [a, b, c])).toBe("other");
    const soft = grant({ id: "dddddddd", label: "bo\u00adt" });
    expect(keyTitle(soft, [a, soft])).toBe("bo\\u{ad}t");
    expect(keyTitle(grant({ id: "eeeeeeee", label: "x\u202ey" }), [])).toBe("x\\u{202e}y");
  });
  it("the resolver turns an id into the cleaned name, and a sentence never carries a raw bidi control", () => {
    const g = grant({ id: "abcd1234", label: "evil\u202egnp" });
    const labelOf = labelResolver([g]);
    expect(labelOf("abcd1234")).toBe("evil\\u{202e}gnp");
    expect(labelOf("zzzz\u202e")).toBe("zzzz\\u{202e}");
    const act: GuestActRow = { seq: 1, at: NOW_S, kind: "paused", by: "nik", via: "spa", grant: "abcd1234" };
    expect(actSentence(act, labelOf)).not.toMatch(/[\u202a-\u202e]/u);
    expect(actSentence(act, (id) => id.replace("abcd1234", "evil\u202egnp"))).not.toMatch(/[\u202a-\u202e]/u);
  });
});

describe("the filters speak in words", () => {
  it("every call verb the server sends, including unknown, and every act kind has a label that is not the machine word", () => {
    expect(CALL_VERBS).toContain("unknown");
    expect(VERB_LABELS.unknown).toBe("Unknown call");
    for (const v of CALL_VERBS) expect(VERB_LABELS[v], v).toBeTruthy();
    for (const k of ACT_KINDS) {
      expect(ACT_LABELS[k], k).toBeTruthy();
      expect(filterLabel("decisions", k), k).not.toContain("-");
    }
    for (const k of ACT_KINDS) expect(filterLabel("decisions", k).toLowerCase(), k).not.toContain("grant");
    expect(filterLabel("calls", "read")).toBe("Read");
    expect(filterLabel("calls", "from\u202ethe-future")).toBe("from\\u{202e}the-future");
  });
});

describe("what the board does not know", () => {
  it("the call log is unknown when its head is null, and then 'last call' says so instead of 'no calls'", () => {
    expect(callsKnown({ head_seq: { acts: 1, access: 5 } })).toBe(true);
    expect(callsKnown({ head_seq: { acts: 1, access: null } })).toBe(false);
    expect(lastCallText(grant(), NOW_S - 86400, NOW, false)).toBe("not known: the call log cannot be read");
    expect(lastCallText(grant({ last_call_at: NOW_S - 60 }), NOW_S - 86400, NOW, false)).toBe("not known: the call log cannot be read");
  });
  it("waiting drops read as a number in words", () => {
    expect(dropsWaitText(0)).toBe("0 drops wait for you");
    expect(dropsWaitText(1)).toBe("1 drop waits for you");
    expect(dropsWaitText(2)).toBe("2 drops wait for you");
  });
});

describe("collapseCalls: a run is one document, one key, one network", () => {
  it("reads of one document from two networks stay two rows, and a run keeps the time of its oldest read", () => {
    expect(collapseCalls([call(5), call(4, { net: "198.51.100.0/24" })])).toHaveLength(2);
    const run = collapseCalls([call(5), call(4), call(3), call(2)]);
    expect(run).toHaveLength(1);
    expect(run[0].oldest_at).toBe(NOW_S - 2);
    expect(run[0].row.at).toBe(NOW_S - 5);
  });
});

describe("GSESSUI: the right to follow sessions", () => {
  const tier = { enabled: true, projects: ["alpha", "beta"] };

  it("a key with the right and a listed tier gets the warning line naming the projects; breaks if the line drops the names or the tone", () => {
    expect(sessionsReach(grant({ sessions: true }), tier)).toEqual({
      tone: "warn",
      text: "Your sessions in progress: alpha, beta. It reads the whole conversation.",
    });
  });

  it("a key without the right, or an older daemon that sends no field, says nothing; breaks if absent is read as true", () => {
    expect(sessionsReach(grant({ sessions: false }), tier)).toBeNull();
    expect(sessionsReach(grant(), tier)).toBeNull();
    expect(sessionsReach(grant(), undefined)).toBeNull();
  });

  it("a key with the right while the tier lists no project says so quietly; breaks if it keeps the warning or names nothing", () => {
    const quiet = { tone: "quiet", text: "Allowed to follow sessions, but no project is listed." };
    expect(sessionsReach(grant({ sessions: true }), { enabled: false, projects: [] })).toEqual(quiet);
    expect(sessionsReach(grant({ sessions: true }), { enabled: true, projects: [] })).toEqual(quiet);
    expect(sessionsReach(grant({ sessions: true }), undefined)).toEqual(quiet);
  });

  it("project names go through cleanText; breaks if a bidi control reaches the line raw", () => {
    expect(sessionProjects({ enabled: true, projects: ["al\u202epha"] })).toEqual(["al\\u{202e}pha"]);
  });

  it("the tier line exists only while a project is listed; breaks if it shows for an off tier or an older daemon", () => {
    expect(sessionsTierLine(tier)).toBe("Keys may be given your sessions in progress in: alpha, beta.");
    expect(sessionsTierLine({ enabled: false, projects: ["alpha"] })).toBeNull();
    expect(sessionsTierLine({ enabled: true, projects: [] })).toBeNull();
    expect(sessionsTierLine(undefined)).toBeNull();
  });

  it("both verbs are in the filter with words; breaks if either is missing from CALL_VERBS or VERB_LABELS", () => {
    expect(CALL_VERBS).toContain("sessions");
    expect(CALL_VERBS).toContain("session");
    expect(filterLabel("calls", "sessions")).toBe("List your sessions");
    expect(filterLabel("calls", "session")).toBe("Read a session");
  });

  it("a session row shows the project and the first 8 characters, and links only for a plain id; breaks if the id is put in a path raw", () => {
    const row = call(1, { verb: "session", kb: undefined, doc: "0123456789abcdef", rel: "alpha" });
    expect(sessionRef(row)).toEqual({ project: "alpha", short: "01234567", href: "/sessions/0123456789abcdef" });
    expect(sessionRef(call(1, { verb: "session", kb: undefined, doc: "../x?y", rel: "alpha" }))?.href).toBeNull();
    expect(sessionRef(call(1, { verb: "read" }))).toBeNull();
  });

  it("consecutive reads of one session by one key fold, another session or a document read does not; breaks if session rows are never folded or fold across ids", () => {
    const s = (seq: number, over: Partial<GuestAccessRow> = {}) => call(seq, { verb: "session", kb: undefined, doc: "s-1", rel: "alpha", ...over });
    expect(collapseCalls([s(3), s(2), s(1)])).toHaveLength(1);
    expect(collapseCalls([s(3), s(2, { doc: "s-2" })])).toHaveLength(2);
    expect(collapseCalls([s(3), s(2, { grant: "ffff0000" })])).toHaveLength(2);
    expect(collapseCalls([s(3), s(2, { verb: "read", kb: "docs", doc: "s-1" })])).toHaveLength(2);
    expect(collapseCalls([s(3, { verb: "sessions", doc: undefined }), s(2, { verb: "sessions", doc: undefined })])).toHaveLength(2);
  });
});
