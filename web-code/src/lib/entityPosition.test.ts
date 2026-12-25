import { describe, expect, it } from "vitest";
import { canListCalls, lineTextAt, nameColumn } from "./entityPosition";

describe("canListCalls", () => {
  it("asks only where the server answers", () => {
    expect(canListCalls("rust", "fn")).toBe(true);
    expect(canListCalls("python", "method")).toBe(true);
    expect(canListCalls("rust", "struct")).toBe(false);
    expect(canListCalls("ruby", "method")).toBe(false);
    expect(canListCalls("markdown", "heading")).toBe(false);
    expect(canListCalls(null, "fn")).toBe(false);
  });
});

describe("lineTextAt", () => {
  it("cuts one line out, with either line end", () => {
    expect(lineTextAt("a\r\nb\r\nc", 2)).toBe("b");
    expect(lineTextAt("a\nb\nc", 3)).toBe("c");
    expect(lineTextAt("a\nb", 9)).toBe("");
  });
});

describe("nameColumn", () => {
  it("stands on the name, past the keywords before it", () => {
    expect(nameColumn("    pub fn open(&self) {", "open", 4)).toBe(11);
  });

  it("counts bytes, not characters", () => {
    expect(nameColumn("/* é */ fn go() {}", "go", 9)).toBe(12);
  });

  it("takes the whole word, not a part of another", () => {
    expect(nameColumn("fn run_all(run: u8)", "run", 0)).toBe(11);
  });

  it("falls back to where the declaration begins", () => {
    expect(nameColumn("@decorated", "handler", 2)).toBe(2);
  });
});
