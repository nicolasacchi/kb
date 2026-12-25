// @vitest-environment jsdom
//
// The last question sent to several terminals: what is kept, and when it is forgotten.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { compareUrl, parseCompare } from "./compareUrl";
import { LAST_QUESTION_KEY, forgetQuestion, lastQuestion, noteQuestion } from "./lastQuestion";

const Q = { text: "which one?", at: 5, asked: ["a", "b", "c"], columns: ["a", "b", "c"] };

beforeEach(() => localStorage.clear());
afterEach(() => vi.restoreAllMocks());

describe("the last question", () => {
  it("is there after a reload, and the same object until it changes", () => {
    noteQuestion(Q);
    expect(lastQuestion()).toEqual(Q);
    expect(lastQuestion()).toBe(lastQuestion());
    // What another page load reads.
    localStorage.setItem(LAST_QUESTION_KEY, JSON.stringify({ ...Q, text: "another" }));
    expect(lastQuestion()?.text).toBe("another");
    for (const bad of ["{", "null", "[]", '{"text":"x"}', JSON.stringify({ ...Q, columns: ["a", "../b"] })]) {
      localStorage.setItem(LAST_QUESTION_KEY, bad);
      expect(lastQuestion(), bad).toBeNull();
    }
  });

  it("one that nobody took, or that went to one terminal, leaves the one before it", () => {
    noteQuestion(Q);
    noteQuestion({ ...Q, text: "refused", asked: [] });
    noteQuestion({ ...Q, text: "alone", asked: ["a"], columns: ["a"] });
    expect(lastQuestion()?.text).toBe("which one?");
  });

  it("goes with its terminals: a gone one is left out, and with fewer than two nothing is kept", () => {
    noteQuestion(Q);
    forgetQuestion(["a", "c", "z"]);
    expect(lastQuestion()?.columns).toEqual(["a", "c"]);
    forgetQuestion(["c"]);
    expect(lastQuestion()).toBeNull();
    expect(localStorage.getItem(LAST_QUESTION_KEY)).toBeNull();
  });

  it("without storage it lives as long as the page", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    noteQuestion(Q);
    expect(lastQuestion()).toEqual(Q);
    vi.restoreAllMocks();
    forgetQuestion([]);
    expect(lastQuestion()).toBeNull();
  });
});

describe("the address", () => {
  it("names at most six terminals, each once, and nothing that is no terminal's id", () => {
    expect(compareUrl(["a", "b"])).toBe("/terminals/_compare?t=a,b");
    expect(parseCompare("?t=a,b,a,../x,%20,_review")).toEqual(["a", "b"]);
    expect(parseCompare(new URL(compareUrl(["a", "b", "c", "d", "e", "f", "g"]), "http://kb.test").search)).toHaveLength(6);
    expect(parseCompare("")).toEqual([]);
  });
});
