import { describe, expect, it } from "vitest";
import { markdownPreview } from "./markdownPreview";

describe("markdownPreview", () => {
  it("keeps the words and drops the marks", () => {
    expect(markdownPreview("## Why\nThis is **not** _quite_ right, see [the plan](/a/x.html).")).toBe(
      "Why\nThis is not quite right, see the plan.",
    );
    expect(markdownPreview("- one\n* **two `three`**\n> said")).toBe("\u2022 one\n\u2022 two three\nsaid");
  });

  it("leaves code and names with underscores or stars alone", () => {
    expect(markdownPreview("call `__init__` with `a ** b`")).toBe("call __init__ with a ** b");
    expect(markdownPreview("snake_case_name and 2 * 3 * 4")).toBe("snake_case_name and 2 * 3 * 4");
  });

  it("a fence loses its lines, not its content", () => {
    expect(markdownPreview("before\n```ts\nconst a = 1;\n```\nafter")).toBe("before\n\nconst a = 1;\n\nafter");
  });
});
