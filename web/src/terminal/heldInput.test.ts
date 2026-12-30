// What is kept of the keys typed without a connection, and what Send makes of it.

import { describe, expect, it } from "vitest";
import { HELD_MAX_BYTES, heldToSend, holdInput, type HeldInput } from "./heldInput";

const type = (...keys: string[]): HeldInput | null => keys.reduce<HeldInput | null>((h, k) => holdInput(h, k), null);
const text = (...keys: string[]): string => type(...keys)?.text ?? "";

describe("holdInput", () => {
  it("keeps letters, and takes the last one off for a Backspace, a pair of surrogates as one", () => {
    expect(text("l", "s", " ", "-", "x", "\x7f", "l")).toBe("ls -l");
    expect(text("a", "\u{1F600}", "\x7f")).toBe("a");
    expect(type("a", "\x7f")).toBeNull();
    // The phone: a word replaced in one event.
    expect(text("teh", "\x7f\x7f\x7fthe")).toBe("the");
  });

  it("keeps no control key and no escape sequence, and an Enter only as a space between words", () => {
    const held = type("a");
    for (const k of ["\x03", "\x1b", "\x1b[A", "\x1bb", "\x1b[13;2u", "\x1b[<0;1;1M", "\t", "\x9b"]) expect(holdInput(held, k)).toBe(held);
    expect(text("a", "\r", "\r", "b")).toBe("a b");
    expect(type("\r")).toBeNull();
  });

  it("keeps a paste with its lines, and what a paste hides in itself loses its control characters", () => {
    expect(text("\x1b[200~one\r\ntwo\x1b[31m\x03\x1b[201~")).toBe("one\ntwo[31m");
    expect(text("one\rtwo\tthree")).toBe("one\ntwo\tthree");
  });

  it("refuses what does not fit, whole, and says so until the next piece", () => {
    const full = "x".repeat(HELD_MAX_BYTES);
    expect(type(full)).toEqual({ text: full, full: false });
    expect(type(full, "y")).toEqual({ text: full, full: true });
    // Bytes, not letters.
    expect(type("a", "\u00e9".repeat(HELD_MAX_BYTES / 2))).toEqual({ text: "a", full: true });
    expect(type(full, "y", "\x7f")).toEqual({ text: full.slice(1), full: false });
  });
});

describe("heldToSend", () => {
  const held = (t: string): HeldInput => ({ text: t, full: false });
  it("never holds an Enter: lines stay only inside a bracketed paste", () => {
    expect(heldToSend(held("one\n two\t3\n\n"), false)).toBe("one two 3");
    expect(heldToSend(held("one\ntwo\n"), true)).toBe("\x1b[200~one\rtwo\x1b[201~");
    expect(heldToSend(held("\n"), true)).toBe("");
  });
});
