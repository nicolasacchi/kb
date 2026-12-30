import { describe, expect, it } from "vitest";
import type { Item } from "../api/generated/Item";
import { mkTurn } from "../terminal/convview/convTurnsFixture.testutil";
import { cutAtMarks, helperMessage, SHOWN, shownPart } from "./helperSaid";

const id = (n: number) => mkTurn(n).id;
const prose = (text: string): Item => ({ item: "Prose", text });
const tool = (told: string, raw: string) =>
  ({ item: "ToolCall", name: "Bash", kind: "shell", headline: told, input_view: null, result: { raw, preview: raw.slice(0, 5) }, unpaired: false, path_for_link: null }) as unknown as Item;

describe("helperMessage", () => {
  it("is what a tool did only when what was said does not have the words", () => {
    const turns = [mkTurn(1, { role: "assistant", items: [prose("I look at the kettle"), tool("ls kitchen", "amber kettle")] })];
    expect(helperMessage(turns, id(1), { words: "kettle" })).toMatchObject({ tool: null, text: "I look at the kettle" });
    expect(helperMessage(turns, id(1), { words: "amber" })).toMatchObject({ tool: "Bash", text: "amber kettle", asked: false });
    // More of the words win.
    expect(helperMessage(turns, id(1), { words: "amber kettle" })?.tool).toBe("Bash");
  });

  it("shows the line of the result when no text it has holds the words", () => {
    const turns = [mkTurn(1, { role: "assistant", items: [tool("ls", "cut")] })];
    expect(helperMessage(turns, id(1), { words: "amber", line: "an amber thing" })).toMatchObject({ text: "an amber thing", marks: [[3, 8]], tool: "Bash" });
  });

  it("shows that line too when what was said has only some of the words, and never as said by the helper", () => {
    const turns = [mkTurn(1, { role: "assistant", items: [prose("I look at the kettle"), tool("ls", "cut")] })];
    expect(helperMessage(turns, id(1), { words: "amber kettle", line: "one amber kettle" })).toMatchObject({ text: "one amber kettle", tool: "Bash" });
    // The line is a part of what was said: all of that is shown.
    expect(helperMessage(turns, id(1), { words: "kettle", line: "at the kettle" })).toMatchObject({ text: "I look at the kettle", tool: null });
  });

  it("reads what a kb command was told and what it answered", () => {
    const kb: Item = { item: "KbCommand", verb: "search", args: "amber", result_view: "one kettle" };
    const turns = [mkTurn(1, { role: "assistant", items: [kb] })];
    expect(helperMessage(turns, id(1), { words: "amber" })).toMatchObject({ text: "kb search amber", tool: "kb" });
    expect(helperMessage(turns, id(1), { words: "kettle" })).toMatchObject({ text: "one kettle", tool: "kb" });
  });

  it("knows a message the helper was asked, and passes over turns without text around it", () => {
    const turns = [
      mkTurn(1, { items: [prose("find it")] }),
      mkTurn(2, { role: "assistant", items: [tool("ls", "x")] }),
      mkTurn(3, { role: "assistant", items: [prose("**Found** it")] }),
    ];
    expect(helperMessage(turns, id(1))).toMatchObject({ asked: true, text: "find it", before: null, after: { asked: false, text: "Found it" } });
    expect(helperMessage(turns, id(3))?.before).toEqual({ asked: true, text: "find it" });
    expect(helperMessage(turns, null)?.text).toBe("find it");
    expect(helperMessage(turns, "t-none")).toBeNull();
    expect(helperMessage([], null)).toBeNull();
  });
});

describe("the part shown at first", () => {
  it("is all of a short text, and of a long one the part with the first mark, between words", () => {
    expect(shownPart("short", [])).toEqual([0, 5]);
    const text = `${"one ".repeat(300)}amber ${"two ".repeat(300)}`;
    const [from, to] = shownPart(text, [[1200, 1205]]);
    expect(from).toBeGreaterThan(900);
    expect(from).toBeLessThan(1200);
    expect(to - from).toBeLessThan(SHOWN + 60);
    expect(text[from - 1]).toBe(" ");
    expect(text.slice(from, to)).toContain("amber");
  });

  it("is cut into marked and other pieces that make the same text", () => {
    const cut = cutAtMarks("an amber kettle", [[3, 8]], [0, 15]);
    expect(cut).toEqual([{ text: "an ", on: false }, { text: "amber", on: true }, { text: " kettle", on: false }]);
  });
});
