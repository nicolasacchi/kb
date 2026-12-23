import { describe, expect, it } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import { conversationMarkdown, convCopyAction, copiedConversationText, selectionInsideView } from "./convCopy";

const ev = (o: Partial<Parameters<typeof convCopyAction>[0]> = {}) => ({
  type: "keydown",
  key: "c",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  ...o,
});

describe("convCopyAction", () => {
  it("Ctrl+C and Cmd+C with a selection in view copy", () => {
    expect(convCopyAction(ev({ ctrlKey: true }), true)).toBe("copy");
    expect(convCopyAction(ev({ metaKey: true }), true)).toBe("copy");
  });
  it("Shift variants copy too (either key case)", () => {
    expect(convCopyAction(ev({ ctrlKey: true, shiftKey: true, key: "C" }), true)).toBe("copy");
    expect(convCopyAction(ev({ metaKey: true, shiftKey: true, key: "C" }), true)).toBe("copy");
  });
  it("no selection in view never copies (the chord is left alone)", () => {
    expect(convCopyAction(ev({ ctrlKey: true }), false)).toBeNull();
  });
  it("plain c, Alt, Ctrl+Meta, keyup and other keys are null", () => {
    expect(convCopyAction(ev(), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, altKey: true }), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, metaKey: true }), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, type: "keyup" }), true)).toBeNull();
    expect(convCopyAction(ev({ ctrlKey: true, key: "v" }), true)).toBeNull();
  });
});

describe("selectionInsideView", () => {
  const inside = new Set(["a", "b"]);
  const root = { contains: (n: string) => inside.has(n) };
  it("null selection, null root or collapsed selection is false", () => {
    expect(selectionInsideView(null, root)).toBe(false);
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "a", focusNode: "b" }, null)).toBe(false);
    expect(selectionInsideView({ isCollapsed: true, anchorNode: "a", focusNode: "a" }, root)).toBe(false);
  });
  it("a missing end or an end outside the view is false", () => {
    expect(selectionInsideView({ isCollapsed: false, anchorNode: null, focusNode: "b" }, root)).toBe(false);
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "a", focusNode: "z" }, root)).toBe(false);
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "z", focusNode: "b" }, root)).toBe(false);
  });
  it("both ends inside is true", () => {
    expect(selectionInsideView({ isCollapsed: false, anchorNode: "a", focusNode: "b" }, root)).toBe(true);
  });
});

describe("conversationMarkdown", () => {
  let n = 0;
  const turn = (role: "human" | "assistant", ...items: unknown[]): Turn => ({ id: `t${(n += 1)}`, role, items }) as unknown as Turn;
  const prose = (text: string) => ({ item: "Prose", text });
  const ran = { item: "ToolCall", name: "Bash", headline: "ls", result: { preview: "secret output" } };

  it("says who, then the text, once per speaker in a row; a turn that only ran tools is not counted", () => {
    const got = conversationMarkdown(
      [
        { human: null, assistants: [turn("assistant", prose("Hello."))] },
        {
          human: turn("human", { item: "Command", name: "/review", args: "src" }),
          assistants: [turn("assistant", prose("Looking."), ran), turn("assistant", ran), turn("assistant", prose("## Done"))],
        },
      ],
      "claude",
    );
    expect(got.text).toBe("**Claude**\n\nHello.\n\n**You**\n\n/review src\n\n**Claude**\n\nLooking.\n\n## Done\n");
    expect(got.turns).toBe(4);
  });

  it("is empty for a conversation without text", () => {
    expect(conversationMarkdown([{ human: null, assistants: [turn("assistant", ran)] }], "omp")).toEqual({ text: "", turns: 0 });
  });

  it("leaves out the turn still being written", () => {
    const half = turn("assistant", prose("Half an ans"));
    const blocks = [{ human: turn("human", prose("Why?")), assistants: [half] }];
    expect(conversationMarkdown(blocks, "claude", half.id)).toEqual({ text: "**You**\n\nWhy?\n", turns: 1 });
  });

  it("the toast counts the turns and names every part that is not in it", () => {
    const all = { older: false, newer: false, unfinished: false };
    expect(copiedConversationText(1, all)).toBe("Copied 1 turn");
    expect(copiedConversationText(12, { ...all, older: true })).toBe("Copied 12 turns. Older turns are not loaded, so they are not in it.");
    expect(copiedConversationText(2, { older: false, newer: true, unfinished: true })).toBe(
      "Copied 2 turns. Newer turns are not in it until the next capture. The answer still being written is not in it.",
    );
  });
});
