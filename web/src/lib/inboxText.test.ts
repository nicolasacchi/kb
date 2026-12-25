import { describe, expect, it } from "vitest";
import { anchorWords, authorWord, folderOf, plainExcerpt } from "./inboxText";

describe("plainExcerpt", () => {
  it("takes the Markdown marks out and keeps the words", () => {
    expect(plainExcerpt("## Table 2\n**41** against `47`, see [the source](https://x.test/a)")).toBe(
      "Table 2 41 against 47, see the source",
    );
  });
  it("says when the daemon cut the text, and only then", () => {
    expect(plainExcerpt("a".repeat(199))).toBe("a".repeat(199));
    expect(plainExcerpt("a".repeat(200))).toBe(`${"a".repeat(200)}…`);
  });
});

describe("row words", () => {
  it("names a known scope in words and shows an unknown one as it came", () => {
    expect(anchorWords("file")).toBe("on the whole document");
    expect(anchorWords("cell")).toBe("cell");
  });
  it("never calls a reader link you", () => {
    expect(authorWord({ author: "you", user: "kindle.12@reader" })).toBe("reader link");
    expect(authorWord({ author: "you", user: "alice" })).toBe("you");
  });
  it("gives the folder, and nothing for a file at the top", () => {
    expect(folderOf("a/b/c.md")).toBe("a/b");
    expect(folderOf("c.md")).toBe("");
    expect(folderOf(null)).toBe("");
  });
});
