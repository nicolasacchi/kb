import { describe, expect, it } from "vitest";
import { closeCutMarkdown, isCut, plainMarkdown } from "./plainMarkdown";

describe("plainMarkdown", () => {
  it("drops the marks and keeps the words", () => {
    expect(plainMarkdown("**Done.** The *new* `parse_row` is in ~~old~~ [the file](src/a.rs).")).toBe(
      "Done. The new parse_row is in old the file.",
    );
  });

  it("joins headings, bullets and paragraphs into one line", () => {
    expect(plainMarkdown("## Summary\n\n- **One** is fixed\n- [x] Two is not\n\nNext: three.")).toBe(
      "Summary: One is fixed · Two is not Next: three.",
    );
  });

  it("leaves names, paths and powers alone", () => {
    expect(plainMarkdown("snake_case_name in src/**/x.rs, 2**3 and a * b")).toBe(
      "snake_case_name in src/**/x.rs, 2**3 and a * b",
    );
    // Code is shown as it was written, marks included.
    expect(plainMarkdown("run `rg '**/*.ts'` now")).toBe("run rg '**/*.ts' now");
  });

  it("drops the marks a cut text left open", () => {
    expect(plainMarkdown("It is **almost do…")).toBe("It is almost do…");
    expect(plainMarkdown("See [the report](https://example.test/lon…")).toBe("See the report");
    expect(plainMarkdown("in `node_mod…")).toBe("in node_mod…");
  });

  it("drops rules, fences and table rulers", () => {
    expect(plainMarkdown("a\n---\n```sh\nls **/*\n```\n| x | y |\n|---|---|")).toBe("a ls **/* | x | y |");
  });

  it("is the same text for plain words", () => {
    expect(plainMarkdown("Shipped the widget.")).toBe("Shipped the widget.");
    expect(plainMarkdown("")).toBe("");
  });
});

describe("closeCutMarkdown", () => {
  it("does not touch a whole text", () => {
    const whole = "Two ** stars and a ` tick.";
    expect(isCut(whole)).toBe(false);
    expect(closeCutMarkdown(whole)).toBe(whole);
  });

  it("closes the bold, the code or the fence the cut left open", () => {
    expect(closeCutMarkdown("a **b…")).toBe("a **b…**");
    expect(closeCutMarkdown("a `b…")).toBe("a `b…`");
    expect(closeCutMarkdown("a **b `c…")).toBe("a **b `c…`**");
    expect(closeCutMarkdown("```sh\nls…")).toBe("```sh\nls…\n```");
  });

  it("adds nothing when every mark has its end", () => {
    expect(closeCutMarkdown("**a** `b`\nand the rest…")).toBe("**a** `b`\nand the rest…");
  });
});
