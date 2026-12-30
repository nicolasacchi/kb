// @vitest-environment jsdom
//
// PERMCARD - the card itself: the order of what it shows, a long text that is folded and says how long it is, the
// places of the two answers, and markup as text.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { PermissionFacts } from "../../lib/permissionWords";
import { FOLD_CHARS, FOLD_LINES, PermissionCard, foldedText, type PermissionAnswer } from "./PermissionCard";

afterEach(cleanup);

const FACTS: PermissionFacts = { says: "Claude wants to run a command.", text: "rm x", folder: "/w/demo", acts: ["delete"], notes: ["A note."] };
const answer = (place: PermissionAnswer["place"], over: Partial<PermissionAnswer> = {}): PermissionAnswer => ({
  id: place,
  testId: place,
  label: place,
  aria: place,
  place,
  off: false,
  press: vi.fn(),
  ...over,
});
const show = (facts: Partial<PermissionFacts> = {}, answers: PermissionAnswer[] = []) =>
  render(<PermissionCard facts={{ ...FACTS, ...facts }} answers={answers} text={{ testId: "text" }} />);

describe("the card", () => {
  it("shows the sentence, the text, the folder, the mark and the notes, in this order", () => {
    show();
    expect(screen.getByTestId("perm-card").textContent).toBe("Claude wants to run a command.rm xFolder: /w/demoThis deletes files or data.A note.");
    expect(screen.getByTestId("perm-act").dataset.act).toBe("delete");
  });

  it("says nothing about an act that is not on the list", () => {
    show({ acts: [], notes: [] });
    expect(screen.queryByTestId("perm-act")).toBeNull();
    expect(screen.getByTestId("perm-card").textContent).not.toMatch(/safe/i);
  });

  it("folds a long text, says how long it is, and shows all of it on one press", () => {
    const text = Array.from({ length: 41 }, (_, i) => `line ${i + 1}`).join("\n");
    const { rerender } = show({ text });
    const pre = screen.getByTestId("text");
    expect(pre.textContent).toBe(`${text.split("\n").slice(0, FOLD_LINES).join("\n")}\u2026`);
    const fold = screen.getByTestId("perm-fold");
    expect(fold.textContent).toBe(`Show all: ${text.length} characters, 41 lines`);
    fireEvent.click(fold);
    expect(pre.textContent).toBe(text);
    expect(fold.getAttribute("aria-expanded")).toBe("true");
    // Another question starts folded.
    rerender(<PermissionCard facts={{ ...FACTS, text: `${text}!` }} answers={[]} text={{ testId: "text" }} />);
    expect(pre.dataset.folded).toBe("true");
  });

  it("counts characters, not halves of them, and leaves a short text alone", () => {
    expect(foldedText("a\nb", { lines: 8, chars: FOLD_CHARS })).toBeNull();
    expect(foldedText("\u{1f600}".repeat(5), { lines: 8, chars: 3 })).toBe("\u{1f600}".repeat(3));
  });

  it("keeps the place of Allow once empty when there is none", () => {
    show({}, [answer("deny"), answer("other")]);
    const box = screen.getByTestId("deny").parentElement!;
    expect([...box.children].map((e) => (e as HTMLElement).dataset.place)).toEqual(["allow", "deny", "other"]);
    expect(box.children[0].tagName).toBe("SPAN");
    expect(screen.getAllByRole("button")).toHaveLength(2);
  });

  it("an answer that is off takes no press; a soft one keeps the keyboard and leaves the press to its page", () => {
    const hard = answer("allow", { off: true });
    const soft = answer("deny", { off: true, soft: true });
    show({}, [hard, soft]);
    fireEvent.click(screen.getByTestId("allow"));
    expect(hard.press).not.toHaveBeenCalled();
    expect((screen.getByTestId("deny") as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByTestId("deny").getAttribute("aria-disabled")).toBe("true");
  });

  it("draws hostile text as text", () => {
    const evil = "<img src=x onerror=alert(1)>";
    const { container } = show({ says: evil, text: evil, notes: [evil] });
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("text").textContent).toBe(evil);
  });
});
