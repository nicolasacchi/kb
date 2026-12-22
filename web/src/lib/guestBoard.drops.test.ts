// GSPA2 - the pure helpers of the drops: how a body is made safe to read, the audience sentence, the tags, the frozen
// order of the rows. Each test names the property; the PR body names the production line whose removal breaks it.
import { describe, expect, it } from "vitest";
import type { GuestDrop } from "../api/guest";
import {
  cleanBody,
  decidedText,
  dropAudienceLine,
  dropKeyNote,
  keepDropOrder,
  mergeFrozen,
  NOT_ADMITTED_TEXT,
  notAdmittedText,
  parseDropTags,
  restorable,
  unfinishedText,
} from "./guestBoard";

const NOW = 1_800_000_000;

function drop(id: string, over: Partial<GuestDrop> = {}): GuestDrop {
  return {
    id,
    grant: "abcd1234",
    grant_label: "acme",
    state: "pending",
    created: NOW,
    bytes: 1,
    sha256: "a".repeat(64),
    decided: null,
    promoted: null,
    rejected_via_api: false,
    grant_state: "live",
    ...over,
  };
}

describe("cleanBody", () => {
  it("keeps line breaks and tabs, so the source reads as it was written", () => {
    expect(cleanBody("a\nb\tc\n\nd")).toBe("a\nb\tc\n\nd");
  });
  it("makes every other control, bidi and invisible character visible", () => {
    expect(cleanBody("x\u202ey\u0000z\u200bw\u00adv\u3164")).toBe("x\\u{202e}y\\u{0}z\\u{200b}w\\u{ad}v\\u{3164}");
  });
  it("leaves accents, CJK and emoji alone", () => {
    expect(cleanBody("caffè 日本 🙂")).toBe("caffè 日本 🙂");
  });
});

describe("notAdmittedText", () => {
  it("is the same sentence GSPA1's Resume caption already is, with the verb of the control", () => {
    expect(notAdmittedText("Resume")).toBe(NOT_ADMITTED_TEXT);
    expect(notAdmittedText("Promote")).toBe("Promote needs this browser session; a token-authenticated client cannot widen access.");
  });
});

describe("dropAudienceLine", () => {
  it("is nothing for a corpus nobody else can read", () => {
    expect(dropAudienceLine([])).toBeNull();
  });
  it("names reader links, guest keys, or both", () => {
    expect(dropAudienceLine(["reader"])).toBe("This corpus is also open to reader links: whoever holds one will be able to read this text.");
    expect(dropAudienceLine(["guest"])).toBe("This corpus is also open to guest keys: whoever holds one will be able to read this text.");
    expect(dropAudienceLine(["reader", "guest"])).toBe(
      "This corpus is also open to reader links and to guest keys: whoever holds one will be able to read this text.",
    );
  });
  it("shows a boundary this board does not know by name, made safe", () => {
    expect(dropAudienceLine(["x\u202ey"])).toContain("x\\u{202e}y");
  });
});

describe("parseDropTags", () => {
  it("trims, drops empties and keeps at most eight", () => {
    expect(parseDropTags(" a, b ,, c ")).toEqual({ tags: ["a", "b", "c"], tooMany: false });
    const r = parseDropTags("1,2,3,4,5,6,7,8,9");
    expect(r.tags).toHaveLength(8);
    expect(r.tooMany).toBe(true);
    expect(parseDropTags("")).toEqual({ tags: [], tooMany: false });
  });
});

describe("keepDropOrder", () => {
  it("puts the drop that has waited longest first on a first read", () => {
    const fresh = [drop("d-33333333", { created: 300 }), drop("d-11111111", { created: 100 }), drop("d-22222222", { created: 200 })];
    expect(keepDropOrder([], fresh)).toEqual(["d-11111111", "d-22222222", "d-33333333"]);
  });
  it("never moves an id that is already on screen, never drops one that is gone, and appends new ones last", () => {
    const prev = ["d-11111111", "d-22222222", "d-33333333"];
    const fresh = [drop("d-33333333", { created: 50 }), drop("d-44444444", { created: 10 })];
    expect(keepDropOrder(prev, fresh)).toEqual(["d-11111111", "d-22222222", "d-33333333", "d-44444444"]);
  });
});

describe("mergeFrozen", () => {
  it("takes everything at first", () => {
    expect(mergeFrozen([], ["a", "b"])).toEqual({ shown: ["a", "b"], newer: 0 });
  });
  it("counts a newer id and does not show it", () => {
    expect(mergeFrozen(["b", "c"], ["a", "b", "c"])).toEqual({ shown: ["b", "c"], newer: 1 });
  });
  it("appends an older page that arrived below what is shown", () => {
    expect(mergeFrozen(["a", "b"], ["a", "b", "c", "d"])).toEqual({ shown: ["a", "b", "c", "d"], newer: 0 });
  });
  it("never lets an id leave what is shown", () => {
    expect(mergeFrozen(["a", "b", "c"], ["a", "c"])).toEqual({ shown: ["a", "b", "c"], newer: 0 });
  });
});

describe("restorable", () => {
  it("is true for a rejected drop for 30 days after the decision, and for nothing else", () => {
    const rejected = (ago: number) => drop("d-11111111", { state: "rejected", decided: { at: NOW - ago, by: "nik", via: "spa" } });
    expect(restorable(rejected(86400), NOW * 1000)).toBe(true);
    expect(restorable(rejected(31 * 86400), NOW * 1000)).toBe(false);
    expect(restorable(drop("d-11111111", { state: "withdrawn", decided: { at: NOW - 60, by: "abcd1234", via: "guest" } }), NOW * 1000)).toBe(false);
    expect(restorable(drop("d-11111111", { state: "promoted", decided: { at: NOW - 60, by: "nik", via: "spa" } }), NOW * 1000)).toBe(false);
  });
});

describe("decidedText", () => {
  it("says who decided, how long ago, and a reject that did not come from the page says so", () => {
    const base = { decided: { at: NOW - 7200, by: "nik", via: "spa" } };
    expect(decidedText({ state: "promoted", rejected_via_api: false, ...base }, NOW * 1000)).toBe("Promoted 2 h ago by nik");
    expect(decidedText({ state: "rejected", rejected_via_api: false, ...base }, NOW * 1000)).toBe("Rejected 2 h ago by nik");
    expect(decidedText({ state: "rejected", rejected_via_api: true, ...base }, NOW * 1000)).toBe(
      "Rejected 2 h ago by nik from a script, not from this page",
    );
    expect(decidedText({ state: "withdrawn", rejected_via_api: false, ...base }, NOW * 1000)).toBe("Withdrawn by the agent 2 h ago");
  });
});

describe("the sentences about a drop's key and an unfinished promote", () => {
  it("says what happened to the key, and nothing for a live one", () => {
    expect(dropKeyNote("live")).toBeNull();
    expect(dropKeyNote("revoked")).toBe("This key was revoked after it filed this.");
    expect(dropKeyNote("expired")).toContain("expired");
    expect(dropKeyNote("unknown")).toContain("no longer knows");
  });
  it("names the file an earlier promote wrote", () => {
    expect(unfinishedText({ kb: "docs", rel: "captures/x.md" })).toBe(
      "An earlier promote wrote this text to docs/captures/x.md and did not finish. Promote it there to finish, or delete that file.",
    );
  });
});
