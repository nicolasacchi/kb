// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { loadAlong, saveAlong, withWords } from "./along";

beforeEach(() => localStorage.clear());

describe("withWords", () => {
  const words = ["in parallel", "orchestrate"];
  it("puts what the message does not say yet behind it", () => {
    expect(withWords("ok, go on\n", words)).toBe("ok, go on in parallel orchestrate");
    expect(withWords("Orchestrate the move", words)).toBe("Orchestrate the move in parallel");
    expect(withWords("the orchestrated move", ["orchestrate"])).toBe("the orchestrated move orchestrate");
    expect(withWords("go on", [])).toBe("go on");
  });
  it("leaves commands, file names and nothing alone", () => {
    for (const text of ["/compact", " /model opus", "@notes.md", "  "]) expect(withWords(text, words)).toBe(text);
  });
});

it("is kept per terminal, for the newest ones, and survives what is no list", () => {
  saveAlong("a", ["one"]);
  saveAlong("b", ["two", "three"]);
  expect([loadAlong("a"), loadAlong("b"), loadAlong("c")]).toEqual([["one"], ["two", "three"], []]);
  saveAlong("a", []);
  expect(localStorage.getItem("kb.term.along")).toBe('{"b":["two","three"]}');
  for (let i = 0; i < 60; i += 1) saveAlong(`t${i}`, ["x"]);
  expect(loadAlong("b")).toEqual([]);
  expect(loadAlong("t59")).toEqual(["x"]);
  localStorage.setItem("kb.term.along", '{"a":"one"}');
  expect(loadAlong("a")).toEqual([]);
});
