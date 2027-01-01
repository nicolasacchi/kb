// FILEVIEW - the bytes say what a file is, not its name.
import { afterEach, describe, expect, it, vi } from "vitest";
import { contentOf, readContent } from "./fileBytes";

const utf8 = (s: string): Uint8Array => new TextEncoder().encode(s);
afterEach(() => vi.unstubAllGlobals());

describe("contentOf", () => {
  it.each([
    ["plain", utf8("a = 1\n"), "a = 1\n"],
    ["with letters of other alphabets", utf8("perch\u00e9 \u65e5\u672c"), "perch\u00e9 \u65e5\u672c"],
    ["with the colours of a terminal", utf8("\u001b[31mred\u001b[0m\n"), "\u001b[31mred\u001b[0m\n"],
    ["in the old encoding of Windows", new Uint8Array([0x70, 0xe9]), "p\u00e9"],
    ["in UTF-8 with one broken letter", new Uint8Array([...utf8("perch\u00e9 \u65e5\n"), 0xff, 10]), "perch\u00e9 \u65e5\n\ufffd\n"],
    ["in UTF-16", new Uint8Array([0xff, 0xfe, 0x61, 0, 0x62, 0]), "ab"],
    ["empty", new Uint8Array(0), ""],
  ])("a text %s", (_what, bytes, text) => {
    expect(contentOf(bytes)).toEqual({ is: "text", text, cut: false });
  });

  it.each([
    ["a zero", new Uint8Array([97, 98, 0, 99]), null],
    ["many control characters", new Uint8Array(100).fill(2), null],
    ["a database", new Uint8Array([...utf8("SQLite format 3"), 0]), "an SQLite database"],
    ["a video", new Uint8Array([0, 0, 0, 24, ...utf8("ftypmp42")]), "a video"],
  ])("no text: %s", (_what, bytes, what) => {
    expect(contentOf(bytes)).toEqual({ is: "binary", what });
  });

  it("a PDF is one by its first bytes; half of one is none", () => {
    const bytes = utf8("%PDF-1.7 text");
    expect(contentOf(bytes)).toEqual({ is: "pdf", bytes });
    expect(contentOf(bytes, true)).toEqual({ is: "binary", what: "a PDF document" });
  });

  it("a cut text ends with a whole line, and a cut inside a character is no other encoding", () => {
    expect(contentOf(utf8("one\ntwo\nthr"), true)).toEqual({ is: "text", text: "one\ntwo\n", cut: true });
    expect(contentOf(utf8("\u00e9\u00e9").subarray(0, 3), true)).toEqual({ is: "text", text: "\u00e9", cut: true });
  });
});

describe("readContent", () => {
  /** A body in pieces that notes how many were taken. */
  function answer(pieces: Uint8Array[]): { taken: () => number } {
    let n = 0;
    const body = new ReadableStream<Uint8Array>(
      {
        pull(c) {
          if (n < pieces.length) c.enqueue(pieces[n++]);
          else c.close();
        },
      },
      { highWaterMark: 0 },
    );
    vi.stubGlobal("fetch", vi.fn(async () => new Response(body)));
    return { taken: () => n };
  }

  it("reads no further than the limit of a text", async () => {
    const wire = answer(Array.from({ length: 50 }, () => utf8("123456789\n")));
    expect(await readContent("/x", new AbortController().signal, 25)).toEqual({ is: "text", text: "123456789\n123456789\n", cut: true });
    expect(wire.taken()).toBe(3);
  });

  it("reads a PDF whole", async () => {
    answer([utf8("%PDF-1.7 "), ...Array.from({ length: 9 }, () => utf8("123456789\n"))]);
    const got = await readContent("/x", new AbortController().signal, 25);
    expect(got.is === "pdf" ? got.bytes.byteLength : got).toBe(99);
  });

  it("a file of exactly the limit is whole", async () => {
    answer([utf8("12345")]);
    expect(await readContent("/x", new AbortController().signal, 5)).toEqual({ is: "text", text: "12345", cut: false });
  });
});
