// @vitest-environment jsdom
//
// PH2-TOOLS-B - the phone format row: one line of icon buttons that keeps every accessible name and the
// `.cme__tb-b` hook, draws shared icons instead of text glyphs for the block commands, and leaves the
// Attach verb to the composer row's paperclip. Without `phone` the toolbar is today's markup, Attach included.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import EditorToolbar from "./EditorToolbar";

afterEach(() => cleanup());

const NAMES = [
  "Bold",
  "Italic",
  "Strikethrough",
  "Inline code",
  "Link",
  "Heading",
  "Quote",
  "Bullet list",
  "Numbered list",
  "Task list",
  "Code block",
  "Table",
  "Callout",
];

describe("EditorToolbar phone variant", () => {
  it("keeps every command and its name, with no Attach button", () => {
    const { container } = render(<EditorToolbar run={() => undefined} active={new Set()} phone onAttach={() => undefined} />);
    const bar = screen.getByRole("toolbar", { name: "formatting" });
    expect(bar.classList.contains("cme__toolbar--phone")).toBe(true);
    const names = within(bar).getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual(NAMES);
    expect(container.querySelector(".cme__tb-b")).not.toBeNull();
  });

  it("draws icons (svg), not the old text glyphs, for the block commands", () => {
    render(<EditorToolbar run={() => undefined} active={new Set()} phone />);
    for (const n of ["Quote", "Bullet list", "Numbered list", "Task list", "Code block", "Table", "Callout"]) {
      const b = screen.getByRole("button", { name: n });
      expect(b.querySelector("svg"), n).not.toBeNull();
      expect(b.textContent ?? "").toBe("");
    }
  });

  it("runs the command and reflects the active format as aria-pressed", () => {
    const run = vi.fn();
    render(<EditorToolbar run={run} active={new Set(["bold"])} phone />);
    expect(screen.getByRole("button", { name: "Bold" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "Italic" }).getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(screen.getByRole("button", { name: "Quote" }));
    expect(run).toHaveBeenCalledTimes(1);
  });

  it("without `phone` it is today's toolbar: text glyphs and the Attach button", () => {
    const { container } = render(<EditorToolbar run={() => undefined} active={new Set()} onAttach={() => undefined} />);
    expect(container.querySelector(".cme__toolbar--phone")).toBeNull();
    expect(screen.getByRole("button", { name: "Attach file or image" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Quote" }).textContent).toBe("❝");
  });
});
