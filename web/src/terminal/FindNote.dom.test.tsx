// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { FindNote, findNoteParts } from "./FindNote";

afterEach(cleanup);

describe("findNoteParts", () => {
  it.each([
    ["18 matches", "18", "matches"],
    ["1 matches", "1", "matches"],
    ["1234 matches", "1234", "matches"],
    ["3/18 matches", "3/18", "matches"],
    // Not every line was searched: the number alone says that it can grow.
    ["0+ matches in the last 2,000 lines only", "0+", "matches in the last 2,000 lines only"],
    // The no-hit note is all number: it has no shorter form.
    ["0/18", "0/18", ""],
    ["", "", ""],
    // A note that does not start with a count stays whole.
    ["No match", "No match", ""],
    ["matches 18", "matches 18", ""],
  ])("%j is %j + %j", (note, lead, rest) => {
    expect(findNoteParts(note)).toEqual({ lead, rest });
  });
});

describe("FindNote", () => {
  it("reads as the whole note, carries it as its tooltip, and keeps the number apart from the words", () => {
    render(<FindNote note="18 matches" />);
    const note = screen.getByTestId("kb-term-find-note");
    expect(note.textContent).toBe("18 matches");
    expect(note.title).toBe("18 matches");
    expect(note.querySelector(".kb-term__findnote-lead")!.textContent).toBe("18");
    expect(note.querySelector(".kb-term__findnote-rest")!.textContent).toBe(" matches");
  });

  it("is a status message: a new count is announced without moving the focus", () => {
    const { rerender } = render(<FindNote note="18 matches" />);
    expect(screen.getByRole("status").textContent).toBe("18 matches");
    rerender(<FindNote note="0/18" />);
    expect(screen.getByRole("status")).toBe(screen.getByTestId("kb-term-find-note"));
    expect(screen.getByRole("status").textContent).toBe("0/18");
  });

  it("a note with no words has no words part, and an empty note no tooltip", () => {
    const { rerender } = render(<FindNote note="0/18" />);
    const note = screen.getByTestId("kb-term-find-note");
    expect(note.textContent).toBe("0/18");
    expect(note.querySelector(".kb-term__findnote-rest")).toBeNull();
    rerender(<FindNote note="" />);
    expect(note.textContent).toBe("");
    expect(note.hasAttribute("title")).toBe(false);
    expect(note.querySelector(".kb-term__findnote-lead")!.textContent).toBe("");
  });
});
