// The pure parts of the browser view: the frame, the geometry, what was typed, the words, the address.
import { describe, expect, it, vi } from "vitest";
import { browserOf, closeBrowser, openBrowser } from "./browserUrl";
import { readPicture } from "./frame";
import { WHOLE, askedSize, boxOf, drag, held, partOf, perPixel, reveal, zoomAt } from "./geometry";
import { changeOf, keyOf, letters } from "./typed";
import { asksForBrowser, emptyWords, fieldLook, whoWords } from "./words";
import { mkStatus, pictureBytes } from "./testKit";

describe("a picture of the socket", () => {
  it("is read as the runner writes it", () => {
    const p = readPicture(pictureBytes({ frame: 7, page: 3, w: 1280, h: 800, body: [0xff, 0xd8] }));
    expect(p).toMatchObject({ kind: 1, frame: 7, page: 3, cssW: 1280, cssH: 800 });
    expect([...p!.bytes]).toEqual([0xff, 0xd8]);
  });
  it("of another version, without a body or without a size is none", () => {
    const other = pictureBytes({});
    new DataView(other).setUint8(0, 2);
    expect(readPicture(other)).toBeNull();
    expect(readPicture(pictureBytes({ body: [] }))).toBeNull();
    expect(readPicture(pictureBytes({ w: 0 }))).toBeNull();
  });
});

describe("where the picture lies", () => {
  const room = { w: 400, h: 600 };
  const page = { w: 1200, h: 900 };
  it("whole, in the middle, at the top", () => {
    expect(boxOf(room, page, WHOLE)).toEqual({ w: 400, h: 300, left: 0, top: 0 });
    expect(boxOf({ w: 800, h: 300 }, page, WHOLE)).toEqual({ w: 400, h: 300, left: 200, top: 0 });
  });
  it("a tap names a part of the picture, whatever the zoom; beside it, none", () => {
    expect(partOf(room, page, WHOLE, { x: 200, y: 150 })).toEqual({ x: 32768, y: 32768 });
    expect(partOf(room, page, WHOLE, { x: 400, y: 300 })).toEqual({ x: 65535, y: 65535 });
    expect(partOf(room, page, WHOLE, { x: 200, y: 301 })).toBeNull();
    const near = zoomAt(room, page, WHOLE, 3, { x: 100, y: 75 });
    expect(partOf(room, page, near, { x: 100, y: 75 })).toEqual({ x: 16384, y: 16384 });
  });
  it("never leaves its edges, and says what of a drag was left for the page", () => {
    const near = zoomAt(room, page, WHOLE, 3, { x: 0, y: 0 });
    expect(near).toEqual({ zoom: 3, x: 0, y: 0 });
    const r = drag(room, page, near, { x: -50, y: -400 });
    expect(r.lens).toEqual({ zoom: 3, x: 50, y: 300 });
    expect(r.left).toEqual({ x: 0, y: -100 });
    expect(drag(room, page, WHOLE, { x: 0, y: -40 }).left).toEqual({ x: 0, y: -40 });
    expect(held(room, page, { zoom: 0.2, x: 9, y: 9 })).toEqual(WHOLE);
  });
  it("a pixel of kb is so many of the page", () => {
    expect(perPixel(room, page, WHOLE)).toBe(3);
    expect(perPixel(room, page, { ...WHOLE, zoom: 2 })).toBe(1.5);
  });
  it("what was tapped stays in sight when the keyboard takes the room", () => {
    const small = { w: 400, h: 200 };
    const l = reveal(small, page, { zoom: 3, x: 0, y: 0 }, { x: 0, y: 65535 });
    const b = boxOf(small, page, l);
    expect(b.top + b.h).toBeLessThanOrEqual(small.h);
    expect(b.top + b.h).toBeGreaterThan(0);
  });
  it("the size that is asked for stays within what the daemon takes", () => {
    expect(askedSize({ w: 390, h: 700 }, 1, 3)).toEqual({ w: 1170, h: 2100 });
    expect(askedSize({ w: 390, h: 40 }, 6, 3)).toEqual({ w: 2560, h: 720 });
    expect(askedSize({ w: 0, h: 0 }, 1, 1)).toEqual({ w: 160, h: 160 });
  });
});

describe("what was typed", () => {
  const key = (k: string) => ({ kind: "key", key: k });
  it("goes as text, and a correction as Backspace and text", () => {
    expect(changeOf("", "perché")).toEqual([{ kind: "text", text: "perché" }]);
    expect(changeOf("teh", "the")).toEqual([key("backspace"), key("backspace"), { kind: "text", text: "he" }]);
    expect(changeOf("abc", "ab")).toEqual([key("backspace")]);
    expect(changeOf("abc", "aXc")).toEqual([key("backspace"), key("backspace"), { kind: "text", text: "Xc" }]);
    expect(changeOf("same", "same")).toEqual([]);
  });
  it("one letter is one, however it is built", () => {
    expect(letters("e\u0301👩‍👧")).toHaveLength(2);
    expect(changeOf("👩‍👧", "")).toEqual([key("backspace")]);
  });
  const press = (k: string, over: object = {}) => ({ key: k, shiftKey: false, ctrlKey: false, metaKey: false, altKey: false, ...over });
  it("the keys that a page needs go there; those that edit stay while there is text", () => {
    expect(keyOf(press("Tab"), false)).toBe("tab");
    expect(keyOf(press("Tab", { shiftKey: true }), false)).toBe("back_tab");
    expect(keyOf(press("Enter"), false)).toBe("enter");
    expect(keyOf(press("Escape"), true)).toBe("escape");
    expect(keyOf(press("Backspace"), true)).toBe("backspace");
    expect(keyOf(press("Backspace"), false)).toBeNull();
    expect(keyOf(press("ArrowLeft", { altKey: true }), false)).toBe("back");
    expect(keyOf(press("a", { ctrlKey: true }), true)).toBe("select_all");
    expect(keyOf(press("a", { ctrlKey: true }), false)).toBeNull();
    expect(keyOf(press("v", { ctrlKey: true }), true)).toBeNull();
    // AltGr is Ctrl and Alt together: it writes a letter.
    expect(keyOf(press("@", { ctrlKey: true, altKey: true }), true)).toBeNull();
    expect(keyOf(press("e"), true)).toBeNull();
  });
});

describe("the words", () => {
  it("one sentence says who drives", () => {
    expect(whoWords("person", true)).toBe("You are using it. The agent waits.");
    expect(whoWords("person", false)).toBe("You are using it in another place.");
    expect(whoWords("agent", false)).toBe("The agent is using it.");
    expect(whoWords("later" as "agent", false)).toBe("The browser is open.");
  });
  it("says why there is none", () => {
    expect(emptyWords(mkStatus({ state: "none", page: null, setup: "old-terminal" }))?.reason).toContain("Restart it.");
    expect(emptyWords(mkStatus({ state: "gone", page: null, gone: "memory" }))?.reason).toContain("too much memory");
    expect(emptyWords(mkStatus({ state: "agent" }))).toBeNull();
  });
  it("a password and a code are dots; so is a field that is not known yet on a page with a login", () => {
    const f = (kind: "text" | "password" | "code") => ({ kind, choices: [], chosen: null });
    expect(fieldLook(f("password"), false, false).masked).toBe(true);
    expect(fieldLook(f("code"), false, false).masked).toBe(true);
    expect(fieldLook(f("text"), false, false).masked).toBe(false);
    expect(fieldLook(f("text"), true, false).masked).toBe(true);
  });
  it("a question names the kb browser, and no other one", () => {
    expect(asksForBrowser("Please log in to the shop in the kb browser.")).toBe(true);
    expect(asksForBrowser("Which KB Browser page?")).toBe(true);
    expect(asksForBrowser("Open your browser")).toBe(false);
    expect(asksForBrowser(undefined)).toBe(false);
  });
});

describe("the address", () => {
  it("1 is the terminal of the path; an id is itself", () => {
    expect(browserOf("?browser=1", "t1")).toBe("t1");
    expect(browserOf("?browser=t2&with=t2", "t1")).toBe("t2");
    expect(browserOf("?browser=../x", "t1")).toBeNull();
    expect(browserOf("", "t1")).toBeNull();
  });
  it("opens over its page and closes with Back; opened by hand, closing takes the word out", () => {
    const go = vi.fn();
    openBrowser(go, { pathname: "/terminals/t1", search: "?changes=t1&x=2", state: null }, "t1");
    expect(go.mock.calls[0]![0]).toBe("/terminals/t1?x=2&browser=t1");
    const { state } = go.mock.calls[0]![1] as { state: unknown };
    closeBrowser(go, { pathname: "/terminals/t1", search: "?browser=t1", state });
    expect(go.mock.calls[1]).toEqual([-1]);
    closeBrowser(go, { pathname: "/terminals/t1", search: "?browser=1", state: null });
    expect(go.mock.calls[2]![0]).toEqual({ pathname: "/terminals/t1", search: "" });
  });
});
