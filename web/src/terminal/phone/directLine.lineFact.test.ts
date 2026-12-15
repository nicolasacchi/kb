// TERMLEFT: directLine.feed drives the per-terminal line fact.
import { beforeEach, describe, expect, it } from "vitest";
import { createDirectLine } from "./directLine";
import { lineFact } from "./lineFact";

const ID = "dl-fact";
beforeEach(() => lineFact.clear(ID));

describe("directLine.feed line fact", () => {
  const mk = () => {
    const l = createDirectLine();
    l.configure("claude", null, ID);
    return l;
  };
  it("printable text sets it", () => {
    mk().feed("hi");
    expect(lineFact.get(ID)).toBe(true);
  });
  for (const [name, b] of [["Ctrl-C", "\x03"], ["Ctrl-U", "\x15"], ["Esc", "\x1b"]] as const) {
    it(`${name} clears it`, () => {
      const l = mk();
      l.feed("hi");
      l.feed(b);
      expect(lineFact.get(ID)).toBe(false);
    });
  }
  it("Backspace leaves it set", () => {
    const l = mk();
    l.feed("hi");
    l.feed("\x7f");
    expect(lineFact.get(ID)).toBe(true);
  });
});
