import { describe, expect, it } from "vitest";
import { apartHints, sessionApartHints, wordsWhereTheyPart } from "./sessionApart";
import type { SessionRow } from "../api/sessions";

const SAME = "You are a builder for a larger piece of work; the orchestrator is another session";

describe("wordsWhereTheyPart", () => {
  it("starts at the first word that differs, not in the middle of one", () => {
    expect(wordsWhereTheyPart(["fix the reader page", "fix the reading list"])).toEqual(["reader page", "reading list"]);
  });

  it("says nothing for texts that never part, and cuts a long rest", () => {
    expect(wordsWhereTheyPart(["same words", "same words"])).toEqual(["", ""]);
    const [long] = wordsWhereTheyPart([`do ${"x".repeat(100)}`, "do y"]);
    expect(long.length).toBeLessThanOrEqual(48);
    expect(long.endsWith("…")).toBe(true);
  });
});

describe("apartHints", () => {
  it("gives no hint while every name is its own", () => {
    expect(apartHints([{ id: "a", name: "Fix login", folder: "app" }, { id: "b", name: "Ship it", folder: "app" }])).toEqual([
      null,
      null,
    ]);
  });

  it("tells sessions with the same start apart by folder", () => {
    expect(
      apartHints([
        { id: "a", name: SAME, folder: "alpha" },
        { id: "b", name: SAME, folder: "beta" },
        { id: "c", name: "Something else", folder: "alpha" },
      ]),
    ).toEqual(["alpha", "beta", null]);
  });

  it("in one folder uses the branch, then the words where the prompts part, then the short id", () => {
    const base = { name: SAME, folder: "app" };
    expect(
      apartHints([
        { ...base, id: "a", branch: "one" },
        { ...base, id: "b", branch: "two" },
      ]),
    ).toEqual(["one", "two"]);
    expect(
      apartHints([
        { ...base, id: "a", branch: "main", prompt: `${SAME}. Task: the reader` },
        { ...base, id: "b", branch: "main", prompt: `${SAME}. Task: the board` },
      ]),
    ).toEqual(["reader", "board"]);
    expect(
      apartHints([
        { ...base, id: "aaaaaaaa1111", prompt: SAME },
        { ...base, id: "bbbbbbbb2222", prompt: SAME },
      ]),
    ).toEqual(["#aaaaaaaa", "#bbbbbbbb"]);
  });
});

describe("sessionApartHints", () => {
  it("holds only the rows that need a hint, keyed like the list", () => {
    const row = (id: string, name: string, folder: string) =>
      ({ kb: "kb", artifact_id: id, session_id: id, display_name: name, folder }) as unknown as SessionRow;
    const hints = sessionApartHints([row("a", SAME, "alpha"), row("b", SAME, "beta"), row("c", "Its own name", "gamma")]);
    expect([...hints]).toEqual([
      ["kb:a", "alpha"],
      ["kb:b", "beta"],
    ]);
  });
});
