// @vitest-environment jsdom
//
// PH2-TOOLS-B - the REAL MarkdownEditor in its phone composer mode (CodeMirror itself is stubbed to its
// seam: a `.cme__mirror` textarea carrying the per-surface class, plus the `hidden` flag the view drives).
// Pins: the Write/Preview head and the toolbar exist only while `formatOpen`; a closed format row always
// shows Write; the shared `kb.editor.view` preference is neither read nor written; and the mirror seam
// (#22) still receives the per-surface class and the aria label. Without `phoneComposer` the markup is today's.
import { forwardRef, useImperativeHandle, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import MarkdownEditor from "./MarkdownEditor";

vi.mock("./CodeMirrorInput", () => ({
  default: forwardRef(function StubCm(
    props: { value: string; onChange: (v: string) => void; mirrorClassName?: string; editorAriaLabel?: string; hidden?: boolean },
    ref,
  ) {
    useImperativeHandle(ref, () => ({ focus: () => undefined, insertAtCursor: () => undefined, view: () => null }));
    return (
      <div className="cme__cm" data-hidden={String(!!props.hidden)} data-editor-label={props.editorAriaLabel}>
        <textarea
          className={`cme__mirror ${props.mirrorClassName ?? ""}`}
          aria-hidden="true"
          tabIndex={-1}
          value={props.value}
          onChange={(e) => props.onChange(e.target.value)}
        />
      </div>
    );
  }),
}));
vi.mock("./CommentBody", () => ({ default: ({ body }: { body: string }) => <div>{body}</div> }));

const store = new Map<string, string>();
const getItem = vi.fn((k: string) => (store.has(k) ? store.get(k)! : null));
const setItem = vi.fn((k: string, v: string) => void store.set(k, v));

beforeEach(() => {
  store.clear();
  getItem.mockClear();
  setItem.mockClear();
  vi.stubGlobal("localStorage", { getItem, setItem, removeItem: () => undefined });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function Harness({ open, phone = true }: { open: boolean; phone?: boolean }) {
  const [v, setV] = useState("hello");
  return (
    <MarkdownEditor
      value={v}
      onChange={setV}
      ariaLabel="new comment"
      textareaClassName="cp__file-scope-input"
      phoneComposer={phone}
      formatOpen={open}
    />
  );
}

describe("MarkdownEditor phoneComposer", () => {
  it("has no head and no toolbar while the format row is closed, and the mirror seam survives", () => {
    const { container } = render(<Harness open={false} />);
    expect(container.querySelector(".cp__editor-head")).toBeNull();
    expect(container.querySelector(".cme__toolbar")).toBeNull();
    expect(container.querySelector(".cp__editor")!.classList.contains("cme--phone")).toBe(true);
    const mirror = container.querySelector("textarea.cme__mirror.cp__file-scope-input") as HTMLTextAreaElement;
    expect(mirror).not.toBeNull();
    expect(mirror.getAttribute("aria-hidden")).toBe("true");
    expect(mirror.value).toBe("hello");
    expect(container.querySelector("[data-editor-label]")!.getAttribute("data-editor-label")).toBe("new comment");
  });

  it("shows the Write/Preview tabs and the phone toolbar when formatOpen, with no Split", () => {
    const { container } = render(<Harness open />);
    const head = container.querySelector(".cp__editor-head.cp__editor-head--phone");
    expect(head).not.toBeNull();
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["Write", "Preview"]);
    expect(screen.getByRole("toolbar", { name: "formatting" }).classList.contains("cme__toolbar--phone")).toBe(true);
  });

  it("forces Write when the row closes, even from Preview", () => {
    const { container, rerender } = render(<Harness open />);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    expect(container.querySelector(".cp__editor")!.classList.contains("cme--preview")).toBe(true);
    expect(container.querySelector("[data-hidden]")!.getAttribute("data-hidden")).toBe("true");
    rerender(<Harness open={false} />);
    expect(container.querySelector(".cp__editor")!.classList.contains("cme--write")).toBe(true);
    expect(container.querySelector("[data-hidden]")!.getAttribute("data-hidden")).toBe("false");
  });

  it("never reads or writes the shared kb.editor.view preference", () => {
    store.set("kb.editor.view", "preview");
    getItem.mockClear();
    const { container } = render(<Harness open />);
    expect(container.querySelector(".cp__editor")!.classList.contains("cme--write")).toBe(true);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    expect(getItem).not.toHaveBeenCalledWith("kb.editor.view");
    expect(setItem).not.toHaveBeenCalled();
  });

  it("keeps today's head, three tabs and preference when phoneComposer is off", () => {
    const { container } = render(<Harness open={false} phone={false} />);
    expect(container.querySelector(".cp__editor-head")).not.toBeNull();
    expect(container.querySelector(".cp__editor-head--phone")).toBeNull();
    expect(container.querySelector(".cp__editor")!.classList.contains("cme--phone")).toBe(false);
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["Write", "Preview", "Split"]);
    fireEvent.click(screen.getByRole("tab", { name: "Preview" }));
    expect(setItem).toHaveBeenCalledWith("kb.editor.view", "preview");
  });
});
