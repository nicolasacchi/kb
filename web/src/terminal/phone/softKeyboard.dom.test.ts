// @vitest-environment jsdom
// The field has the focus and the soft keyboard is gone (Back, another tab): asking for it again must be a focus.
// jsdom has no keyboard: what is tested is the order of blur and focus, which is what a browser acts on.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeTouchScreen, focusLog, pageIs } from "./keyboard.testkit";
import { KB_RISE_MS, focusForTyping, releaseWhenHidden } from "./softKeyboard";

let screen: ReturnType<typeof fakeTouchScreen>;
let field: HTMLTextAreaElement;
let clock = 0;

beforeEach(() => {
  clock = 10_000;
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  screen = fakeTouchScreen();
  field = document.createElement("textarea");
  document.body.appendChild(field);
});
afterEach(() => {
  field.remove();
  screen.undo();
  vi.restoreAllMocks();
});

describe("focusForTyping", () => {
  it("a field without the focus is just focused", () => {
    const log = focusLog(field);
    focusForTyping(field);
    expect(log).toEqual(["focus"]);
  });

  it("a field that kept the focus while the keyboard went is blurred, then focused, at once", () => {
    field.focus();
    const log = focusLog(field);
    focusForTyping(field);
    expect(log).toEqual(["blur", "focus"]);
    expect(document.activeElement).toBe(field);
  });

  it("while the keyboard is up, or on its way up, nothing moves", () => {
    focusForTyping(field);
    const log = focusLog(field);
    clock += KB_RISE_MS - 1;
    focusForTyping(field);
    screen.keyboard(true);
    clock += 60_000;
    focusForTyping(field);
    expect(log).toEqual([]);
    // Back right after a tap that found the keyboard up: that tap asked for nothing, so there is nothing to wait for.
    screen.keyboard(false);
    clock += 50;
    focusForTyping(field);
    expect(log).toEqual(["blur", "focus"]);
  });
});

describe("releaseWhenHidden", () => {
  it("lets go when the page is hidden, takes nothing back when it is shown, and stops", () => {
    const stop = releaseWhenHidden(() => field);
    field.value = "half a sentence";
    field.focus();
    pageIs("hidden");
    expect(document.activeElement).toBe(document.body);
    pageIs("visible");
    expect(document.activeElement).toBe(document.body);
    expect(field.value).toBe("half a sentence");
    stop();
    field.focus();
    pageIs("hidden");
    expect(document.activeElement).toBe(field);
  });

  it("leaves another field alone, and a screen that has a mouse or a trackpad", () => {
    const other = document.createElement("input");
    document.body.appendChild(other);
    const stop = releaseWhenHidden(() => field);
    other.focus();
    pageIs("hidden");
    expect(document.activeElement).toBe(other);
    other.remove();
    screen.undo();
    screen = fakeTouchScreen({ mouse: true });
    field.focus();
    pageIs("hidden");
    expect(document.activeElement).toBe(field);
    stop();
  });
});
