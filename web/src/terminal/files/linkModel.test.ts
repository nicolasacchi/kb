import { describe, expect, it } from "vitest";
import { byteLength, defaultName, isSingleUrl, normaliseName, payloadOf, NAME_MAX } from "./linkModel";

const NOW = new Date(2026, 11, 4, 10, 0, 0);

describe("defaultName", () => {
  it("names a single https URL after its host", () => {
    expect(defaultName("https://example.com/a?b=1", NOW)).toBe("link-example.com.url.txt");
    expect(defaultName("  http://Example.COM:8080/x/y  ", NOW)).toBe("link-example.com.url.txt");
  });
  it("names anything else after the local date", () => {
    for (const c of ["", "hello", "a\nb", "https://a.com\nhttps://b.com", "javascript:alert(1)", "file:///etc/passwd", "ftp://x.org/f"]) {
      expect(defaultName(c, NOW)).toBe("note-2026-12-04.txt");
    }
  });
  it("caps the host at 48 characters", () => {
    const host = `${"a".repeat(80)}.com`;
    expect(defaultName(`https://${host}/`, NOW)).toBe(`link-${host.slice(0, 48)}.url.txt`);
  });
});

describe("isSingleUrl", () => {
  it("accepts only one http(s) line", () => {
    expect(isSingleUrl("https://example.com")).toBe(true);
    expect(isSingleUrl("example.com")).toBe(false);
    expect(isSingleUrl("https://a.com\nmore")).toBe(false);
    expect(isSingleUrl("https://a.com/x some words")).toBe(false);
  });
});

describe("normaliseName", () => {
  it("falls back when empty", () => expect(normaliseName("  ", "note-x.txt")).toBe("note-x.txt"));
  it("strips separators and control characters", () => {
    expect(normaliseName("../a/b\\c\u0000d.txt", "f.txt")).toBe("..abcd.txt");
    expect(normaliseName("..", "f.txt")).toBe("f.txt");
    expect(normaliseName("foo.", "f.txt")).toBe("foo.txt");
  });
  it("appends .txt without an extension and keeps other extensions", () => {
    expect(normaliseName("todo", "f.txt")).toBe("todo.txt");
    expect(normaliseName("a.md", "f.txt")).toBe("a.md");
    expect(normaliseName("a.json", "f.txt")).toBe("a.json");
  });
  it("caps at 200 characters keeping the extension", () => {
    const n = normaliseName(`${"x".repeat(300)}.txt`, "f.txt");
    expect(n.length).toBe(NAME_MAX);
    expect(n.endsWith(".txt")).toBe(true);
  });
});

describe("byteLength / payloadOf", () => {
  it("counts UTF-8 bytes", () => {
    expect(byteLength("abc")).toBe(3);
    expect(byteLength("è")).toBe(2);
    expect(byteLength("日本")).toBe(6);
  });
  it("adds one newline to a lone URL only", () => {
    expect(payloadOf(" https://example.com/a ")).toBe("https://example.com/a\n");
    expect(payloadOf("two\nlines")).toBe("two\nlines");
  });
});
