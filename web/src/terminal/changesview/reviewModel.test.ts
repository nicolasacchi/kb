// @vitest-environment jsdom
//
// The parts of Review changes without a page: where a comment stands, the message, the address, what is kept.
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { TermChangedFile } from "../../api/generated/TermChangedFile";
import { classifyDiff, numberRows } from "../rail/changes/diffModel";
import { anchorOf, locate } from "./anchor";
import { DriveError } from "../phone/driveError";
import { failureWords, parseChanges } from "./changesApi";
import { changesOf, closeChanges, copyOf, openChanges, showCopy } from "./changesUrl";
import {
  beginComment,
  changeReview,
  flushReviews,
  isSeen,
  leaveComment,
  moveReview,
  resetReviewsForTest,
  REVIEW_DAYS,
  REVIEW_PREFIX,
  reviewOf,
  saveComment,
  setSeen,
  sweepReviews,
  typeComment,
  type ReviewComment,
} from "./reviewStore";
import { reviewText } from "./reviewText";
import { CHECK_MS, checkDue } from "./useChanges";
import { groupChanged } from "./FileList";

const rowsOf = (hunk: string, ...lines: string[]) => numberRows(classifyDiff([hunk, ...lines, ""].join("\n")));
const comment = (over: Partial<ReviewComment>): ReviewComment => ({ id: "1", base: "head", path: "a.ts", at: null, text: "why?", ...over });
const changed = (path: string, over: Partial<TermChangedFile> = {}): TermChangedFile => ({
  path,
  status: "modified",
  added: 1,
  removed: 0,
  binary: false,
  stamp: "1",
  ...over,
});

beforeEach(() => {
  localStorage.clear();
  resetReviewsForTest();
});

describe("where a comment stands", () => {
  const rows = rowsOf("@@ -10,3 +10,4 @@", " keep", "-old line", "+new line", "+}", " tail");

  it("numbers old and new lines each in their own text", () => {
    expect(rows.map((r) => [r.oldNo, r.newNo])).toEqual([
      [null, null],
      [10, 10],
      [11, null],
      [null, 11],
      [null, 12],
      [12, 13],
    ]);
    expect(anchorOf(rows, 4, 3)).toMatchObject({ side: "new", from: 11, to: 12 });
    expect(anchorOf(rows, 2, 2)).toMatchObject({ side: "old", from: 11, to: 11 });
    expect(anchorOf(rows, 0, 0)).toBeNull();
  });

  it("finds the lines at their new number, the nearest of several, also once they are committed", () => {
    const at = anchorOf(rows, 3, 3)!;
    const later = rowsOf("@@ -1,2 +1,2 @@", "+new line", " x").concat(rowsOf("@@ -20,2 +20,2 @@", " new line", "+y"));
    // It was line 11: line 20 is 9 away from that, line 1 is 10.
    expect(locate(later, at)).toEqual({ last: 4, from: 20, to: 20 });
  });

  it("does not guess: a changed line is gone, and a lone brace counts only at its own number", () => {
    expect(locate(rowsOf("@@ -10,1 +10,2 @@", " keep", "+new lines"), anchorOf(rows, 3, 3)!)).toBeNull();
    const brace = anchorOf(rows, 4, 4)!;
    expect(locate(rowsOf("@@ -30,1 +30,1 @@", "+}"), brace)).toBeNull();
    expect(locate(rowsOf("@@ -12,1 +12,1 @@", "+}"), brace)).toEqual({ last: 1, from: 12, to: 12 });
  });
});

describe("the message", () => {
  it("goes by file and line, quotes at most three lines, and names what is not the file as it is now", () => {
    const quote = ["+1", "+2", "+3", "+4"];
    const text = reviewText([
      comment({ id: "1", path: "b.ts", text: "whole" }),
      comment({ id: "2", at: { side: "new", from: 9, to: 12, quote }, text: "later" }),
      comment({ id: "3", at: { side: "old", from: 2, to: 2, quote: ["-gone"] }, text: "bring it back", changed: true }),
      comment({ id: "4", text: "", draft: "not finished" }),
    ]);
    expect(text).toBe(
      [
        "Please look at these points in the changes:",
        "1. a.ts:2 (removed, changed since)\n```\ngone\n```\nbring it back",
        "2. a.ts:9-12\n```\n1\n2\n3\n```\nlater",
        "3. b.ts (the whole file)\nwhole",
      ].join("\n\n"),
    );
  });

  it("a quoted fence does not end the quote; nothing finished is no message", () => {
    expect(reviewText([comment({ at: { side: "new", from: 1, to: 1, quote: ["+```js"] } })])).toContain("````\n```js\n````");
    expect(reviewText([comment({ text: "", draft: "x" })])).toBe("");
  });
});

describe("what is kept", () => {
  const reload = (): void => {
    flushReviews();
    resetReviewsForTest();
  };

  it("comments and drafts outlive a reload; a field left empty leaves nothing", () => {
    const saved = beginComment("t", "head", "a.ts", null);
    typeComment("t", saved, " done ");
    saveComment("t", saved);
    typeComment("t", saved, "done, or");
    leaveComment("t", saved);
    const empty = beginComment("t", "head", "a.ts", null);
    leaveComment("t", empty);
    beginComment("t", "head", "b.ts", null);
    reload();
    expect(reviewOf("t").comments).toEqual([comment({ id: saved, text: "done", draft: "done, or" })]);
  });

  it("a file is not seen any more once it was written again", () => {
    setSeen("t", "head", changed("a.ts"), true);
    reload();
    expect(isSeen(reviewOf("t"), "head", changed("a.ts"))).toBe(true);
    expect(isSeen(reviewOf("t"), "branch", changed("a.ts"))).toBe(false);
    expect(isSeen(reviewOf("t"), "head", changed("a.ts", { stamp: "2" }))).toBe(false);
  });

  it("goes along to the id of a restarted terminal", () => {
    const id = beginComment("old", "head", "a.ts", null);
    typeComment("old", id, "why?");
    saveComment("old", id);
    moveReview("old", "new");
    reload();
    expect(reviewOf("old").comments).toEqual([]);
    expect(reviewOf("new").comments).toEqual([comment({ id })]);
  });

  it("unreadable storage is an empty review, and only an old review is swept", () => {
    localStorage.setItem(`${REVIEW_PREFIX}bad`, "{");
    expect(reviewOf("bad").comments).toEqual([]);
    localStorage.setItem("other", "x");
    changeReview("t", (r) => ({ ...r, comments: [comment({})] }));
    sweepReviews(Date.now(), "shown");
    expect(localStorage.getItem(`${REVIEW_PREFIX}t`)).not.toBeNull();
    expect(localStorage.getItem(`${REVIEW_PREFIX}bad`)).toBeNull();
    const later = Date.now() + (REVIEW_DAYS + 1) * 86_400_000;
    sweepReviews(later, "t");
    expect(localStorage.getItem(`${REVIEW_PREFIX}t`)).not.toBeNull();
    sweepReviews(later, "shown");
    expect(localStorage.getItem(`${REVIEW_PREFIX}t`)).toBeNull();
    expect(localStorage.getItem("other")).toBe("x");
  });
});

describe("comments in several copies", () => {
  const copy = { id: "00000000000000bb", name: "login-page", folder: "/w/login-page" };

  it("the message names each folder once, the session's own first", () => {
    const text = reviewText([comment({ id: "1", copy }), comment({ id: "2", copy, path: "b.ts" }), comment({ id: "3" })]);
    expect(text.split("\n\n").slice(1)).toEqual([
      "In the folder this session started in:",
      "1. a.ts (the whole file)\nwhy?",
      "In the folder /w/login-page:",
      "2. a.ts (the whole file)\nwhy?",
      "3. b.ts (the whole file)\nwhy?",
    ]);
  });

  it("a comment keeps its copy over a reload, and one from before belongs to the start folder", () => {
    localStorage.setItem(`${REVIEW_PREFIX}t`, JSON.stringify({ comments: [comment({ id: "1", copy }), comment({ id: "2" })] }));
    expect(reviewOf("t").comments.map((c) => c.copy)).toEqual([copy, undefined]);
  });

  it("a file seen in one copy is not seen in another", () => {
    const f = changed("a.ts");
    setSeen("t", "head", f, true, copy.id);
    expect(isSeen(reviewOf("t"), "head", f, copy.id)).toBe(true);
    expect(isSeen(reviewOf("t"), "head", f)).toBe(false);
  });
});

describe("the address", () => {
  const go = () => vi.fn<(...a: unknown[]) => void>();
  const page = { pathname: "/terminals/t1", search: "?x=1", state: null };

  it("names its terminal, and refuses what is no terminal id", () => {
    expect(changesOf("?changes=t1")).toBe("t1");
    expect(changesOf("?changes=a%2Fb")).toBeNull();
    expect(changesOf("")).toBeNull();
  });

  it("opened over its own page it is an entry that closing goes back from", () => {
    const nav = go();
    openChanges(nav as never, page, "t1");
    const [to, opts] = nav.mock.calls[0] as [string, { state: object; replace?: boolean }];
    expect(to).toBe("/terminals/t1?x=1&changes=t1");
    expect(opts.replace).toBeUndefined();
    closeChanges(nav as never, { pathname: "/terminals/t1", search: "?x=1&changes=t1", state: opts.state });
    expect(nav).toHaveBeenLastCalledWith(-1);
  });

  it("carries the copy, changes it in place, and drops it with the view", () => {
    const nav = go();
    openChanges(nav as never, page, "t1", "00000000000000bb");
    const [to, opts] = nav.mock.calls[0] as [string, { state: object }];
    expect(to).toBe("/terminals/t1?x=1&changes=t1&changesCopy=00000000000000bb");
    expect(copyOf(to.slice(to.indexOf("?")))).toBe("00000000000000bb");
    expect(copyOf("?changesCopy=..%2Fx")).toBeNull();
    const at = { pathname: "/terminals/t1", search: to.slice(to.indexOf("?")), state: opts.state };
    showCopy(nav as never, at, null);
    expect(nav).toHaveBeenLastCalledWith({ pathname: "/terminals/t1", search: "?x=1&changes=t1" }, { replace: true, state: opts.state });
    closeChanges(nav as never, { ...at, state: null });
    expect(nav).toHaveBeenLastCalledWith({ pathname: "/terminals/t1", search: "?x=1" }, { replace: true, state: null });
  });

  it("opened from another page, closing leaves the terminal", () => {
    const nav = go();
    openChanges(nav as never, { pathname: "/terminals", search: "", state: null }, "t1");
    const [to, opts] = nav.mock.calls[0] as [string, { state: unknown }];
    expect(to).toBe("/terminals/t1?changes=t1");
    closeChanges(nav as never, { pathname: "/terminals/t1", search: "?changes=t1", state: opts.state });
    expect(nav).toHaveBeenLastCalledWith({ pathname: "/terminals/t1", search: "" }, { replace: true, state: opts.state });
  });
});

describe("the list", () => {
  it("an answer that is not understood is an error, never an empty list", () => {
    expect(() => parseChanges({ state: "something", files: [] })).toThrow(DriveError);
    expect(() => parseChanges({ state: "listed" })).toThrow(DriveError);
    expect(failureWords(new DriveError(404, null, "x")).title).toBe("The folder cannot be read now");
  });

  it("is compared when the agent did something, and while it works after a pause", () => {
    const now = 1_000_000;
    expect(checkDue({ working: false, moved: true, checkedAt: now, now })).toBe(true);
    expect(checkDue({ working: true, moved: false, checkedAt: now - CHECK_MS + 1, now })).toBe(false);
    expect(checkDue({ working: true, moved: false, checkedAt: now - CHECK_MS, now })).toBe(true);
    expect(checkDue({ working: false, moved: false, checkedAt: 0, now })).toBe(false);
  });

  it("is grouped by folder only when it is long", () => {
    const few = ["a/x.ts", "b/y.ts"].map((p) => changed(p));
    expect(groupChanged(few)).toEqual([{ dir: null, files: few }]);
    const many = Array.from({ length: 14 }, (_, i) => changed(`${i % 2 === 0 ? "a" : "b"}/${i}.ts`));
    expect(groupChanged(many).map((g) => [g.dir, g.files.length])).toEqual([
      ["a", 7],
      ["b", 7],
    ]);
  });
});
