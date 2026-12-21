// CVRICH1 - the `:::` directive pre-pass: openers, closers, fences, panes and the text it must
// hand on unchanged.

import { describe, expect, it } from "vitest";
import { calloutKindOf, hasDirective, parseDirectives, type MdBlock } from "./mdDirectives";

const md = (text: string): MdBlock => ({ type: "md", text });

describe("hasDirective", () => {
  it("is true only for a line that starts, after at most 3 spaces, with three or more colons", () => {
    expect(hasDirective(":::note")).toBe(true);
    expect(hasDirective("text\n   ::::\nmore")).toBe(true);
    expect(hasDirective("a ::: b")).toBe(false);
    expect(hasDirective("    :::note")).toBe(false);
    expect(hasDirective("::note")).toBe(false);
    expect(hasDirective("")).toBe(false);
  });
});

describe("openers", () => {
  it("opens a block whose body is the Markdown up to the closer", () => {
    expect(parseDirectives(":::note\nbody\n:::")).toEqual([{ type: "callout", kind: "note", title: "", children: [md("body")] }]);
  });

  it("reads every name and alias, in any case", () => {
    const typeOf = (name: string): string => parseDirectives(`:::${name}\nx\n:::`)[0].type;
    expect(["details", "fold", "FOLD"].map(typeOf)).toEqual(["details", "details", "details"]);
    expect(["steps", "timeline", "stats", "metrics", "tree"].map(typeOf)).toEqual(["steps", "steps", "stats", "stats", "tree"]);
    expect(["tabs", "Tab", "columns", "column", "cards", "grid", "card"].map(typeOf)).toEqual(["tabs", "tabs", "columns", "columns", "cards", "cards", "cards"]);
    const kindOf = (name: string): string | null => {
      const block = parseDirectives(`:::${name}\nx\n:::`)[0];
      return block.type === "callout" ? block.kind : null;
    };
    expect(["note", "info", "tip", "hint", "important", "warning", "WARN", "caution", "danger", "Error", "insight"].map(kindOf)).toEqual([
      "note",
      "note",
      "tip",
      "tip",
      "important",
      "warning",
      "warning",
      "caution",
      "caution",
      "caution",
      "insight",
    ]);
    expect(calloutKindOf("Danger")).toBe("caution");
    expect(calloutKindOf("spoiler")).toBeNull();
  });

  it("takes the trimmed rest of the line as the title and strips the bracket form", () => {
    expect(parseDirectives("::: Warning  Breaking change \nx")).toEqual([{ type: "callout", kind: "warning", title: "Breaking change", children: [md("x")] }]);
    expect(parseDirectives(":::tip[Use this]\nx")).toEqual([{ type: "callout", kind: "tip", title: "Use this", children: [md("x")] }]);
    expect(parseDirectives(":::tip[]\nx")).toEqual([{ type: "callout", kind: "tip", title: "", children: [md("x")] }]);
    expect(parseDirectives(":::fold More output\nx")).toEqual([{ type: "details", title: "More output", children: [md("x")] }]);
  });

  it("allows 3 spaces of indent and not 4", () => {
    expect(parseDirectives("   :::note\nx\n   :::")).toEqual([{ type: "callout", kind: "note", title: "", children: [md("x")] }]);
    const four = "    :::note\nx";
    expect(parseDirectives(four)).toEqual([md(four)]);
  });

  it("leaves an unknown name, and a name that runs into other characters, as text", () => {
    for (const text of [":::spoiler\nx\n:::", ":::note:\nx", "::note\nx", ":::1note\nx", ":::constructor\nx", ":::toString\nx"]) {
      expect(parseDirectives(text), text).toEqual([md(text)]);
    }
  });
});

describe("closers", () => {
  it("a closer closes the innermost block opened with exactly as many colons, with everything inside it", () => {
    expect(parseDirectives("::::details Outer\n:::note\n:::tip\nx\n::::\nafter")).toEqual([
      {
        type: "details",
        title: "Outer",
        children: [{ type: "callout", kind: "note", title: "", children: [{ type: "callout", kind: "tip", title: "", children: [md("x")] }] }],
      },
      md("after"),
    ]);
  });

  it("with no exact count it closes the innermost block opened with fewer", () => {
    expect(parseDirectives("::::details Outer\n:::note\n:::tip\nx\n:::::\ny\n:::\nz\n::::")).toEqual([
      {
        type: "details",
        title: "Outer",
        children: [{ type: "callout", kind: "note", title: "", children: [{ type: "callout", kind: "tip", title: "", children: [md("x")] }, md("y")] }, md("z")],
      },
    ]);
  });

  it("a closer that matches nothing stays text", () => {
    // Three colons cannot close a block opened with four.
    expect(parseDirectives("::::note\nx\n:::\ny")).toEqual([{ type: "callout", kind: "note", title: "", children: [md("x\n:::\ny")] }]);
    expect(parseDirectives("plain\n:::\nmore")).toEqual([md("plain\n:::\nmore")]);
  });

  it("a closer may carry trailing spaces and tabs, nothing else", () => {
    expect(parseDirectives(":::note\nx\n:::  \t\nafter")).toEqual([{ type: "callout", kind: "note", title: "", children: [md("x")] }, md("after")]);
    expect(parseDirectives(":::note\nx\n::: y")).toEqual([{ type: "callout", kind: "note", title: "", children: [md("x\n::: y")] }]);
  });
});

describe("fenced code", () => {
  it("colon lines inside a backtick fence are code", () => {
    const text = "```md\n:::note\nx\n:::\n```\nafter";
    expect(parseDirectives(text)).toEqual([md(text)]);
  });

  it("colon lines inside a tilde fence are code, and the fence ends where CommonMark ends it", () => {
    expect(parseDirectives("~~~\n:::note\n~~~\n:::tip\nx\n:::")).toEqual([md("~~~\n:::note\n~~~"), { type: "callout", kind: "tip", title: "", children: [md("x")] }]);
    // A shorter run, or the other character, does not close the fence.
    expect(parseDirectives("````\n```\n~~~~\n:::note\n````\n:::note\nreal\n:::")).toEqual([
      md("````\n```\n~~~~\n:::note\n````"),
      { type: "callout", kind: "note", title: "", children: [md("real")] },
    ]);
  });

  it("a fence inside a directive hides a closer", () => {
    expect(parseDirectives(":::details Log\n```\n:::\n```\n:::\nafter")).toEqual([{ type: "details", title: "Log", children: [md("```\n:::\n```")] }, md("after")]);
  });
});

describe("unclosed blocks", () => {
  it("run to the end of what holds them", () => {
    expect(parseDirectives(":::details Log\nline one\nline two")).toEqual([{ type: "details", title: "Log", children: [md("line one\nline two")] }]);
    expect(parseDirectives(":::tabs\n:::tab A\nx")).toEqual([{ type: "tabs", panes: [{ title: "A", children: [md("x")] }] }]);
    // The inner block is cut; the outer closer still closes both.
    expect(parseDirectives("::::details D\n:::note\nx\n::::\nafter")).toEqual([
      { type: "details", title: "D", children: [{ type: "callout", kind: "note", title: "", children: [md("x")] }] },
      md("after"),
    ]);
  });
});

describe("panes", () => {
  const two = { type: "tabs", panes: [{ title: "One", children: [md("a")] }, { title: "Two", children: [md("b")] }] };

  it(":::tabs around :::tab blocks each closed by :::", () => {
    expect(parseDirectives(":::tabs\n:::tab One\na\n:::\n:::tab Two\nb\n:::\n:::")).toEqual([two]);
  });

  it("the ::::tabs form, where a tab closes the tab before it", () => {
    expect(parseDirectives("::::tabs\n:::tab One\na\n:::tab Two\nb\n::::\nafter")).toEqual([two, md("after")]);
  });

  it("pane blocks one after another form one implicit group", () => {
    expect(parseDirectives(":::tab One\na\n:::\n\n:::tab Two\nb\n:::")).toEqual([two]);
    expect(parseDirectives(":::column L\nl\n:::\n:::column R\nr\n:::")).toEqual([
      { type: "columns", panes: [{ title: "L", children: [md("l")] }, { title: "R", children: [md("r")] }] },
    ]);
  });

  it("text between panes, or another pane kind, starts a new group", () => {
    expect(parseDirectives(":::column L\nl\n:::\nbetween\n:::column R\nr\n:::")).toEqual([
      { type: "columns", panes: [{ title: "L", children: [md("l")] }] },
      md("between"),
      { type: "columns", panes: [{ title: "R", children: [md("r")] }] },
    ]);
    expect(parseDirectives(":::tab T\nt\n:::\n:::card C\nc\n:::").map((b) => b.type)).toEqual(["tabs", "cards"]);
  });

  it("content before the first pane is an untitled first pane; other content joins the pane before it", () => {
    expect(parseDirectives(":::tabs\nintro\n:::tab A\na\n:::\ntail\n:::")).toEqual([
      {
        type: "tabs",
        panes: [
          { title: "", children: [md("intro")] },
          { title: "A", children: [md("a"), md("tail")] },
        ],
      },
    ]);
  });

  it("a pane holds other directives, and a group may sit inside one", () => {
    expect(parseDirectives("::::cards\n:::card A\n:::note\nn\n:::\n:::card B\nb\n::::")).toEqual([
      {
        type: "cards",
        panes: [
          { title: "A", children: [{ type: "callout", kind: "note", title: "", children: [md("n")] }] },
          { title: "B", children: [md("b")] },
        ],
      },
    ]);
  });
});

describe("text", () => {
  it("drops whitespace-only text between directives", () => {
    expect(parseDirectives("\n\n:::note\n\n:::\n\n")).toEqual([{ type: "callout", kind: "note", title: "", children: [] }]);
    expect(parseDirectives(" \n\t\n")).toEqual([]);
  });

  it("keeps every other line byte for byte", () => {
    const plain = "a  \n\n  b\tc\n";
    expect(parseDirectives(plain)).toEqual([md(plain)]);
    expect(parseDirectives("intro  \n\n  indented\ttab\n:::note\n  body  \n\n- list\n:::\n\ntail\n")).toEqual([
      md("intro  \n\n  indented\ttab"),
      { type: "callout", kind: "note", title: "", children: [md("  body  \n\n- list")] },
      md("\ntail\n"),
    ]);
  });

  it("reads CRLF lines and keeps their bytes", () => {
    expect(parseDirectives(":::note Title\r\nx\r\n:::\r\nafter\r\n")).toEqual([
      { type: "callout", kind: "note", title: "Title", children: [md("x\r")] },
      md("after\r\n"),
    ]);
  });
});
