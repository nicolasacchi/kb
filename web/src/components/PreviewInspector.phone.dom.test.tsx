// @vitest-environment jsdom
//
// The document's panel on a phone: one modal sheet with a handle that closes it, the same six tabs without a
// closed strip, and About with reading and the contents first.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import PreviewInspector from "./PreviewInspector";
import { artifactOrigin, deriveArtifactHostSuffix } from "../lib/artifactHost";
import type { DocSummary } from "../api/client";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const DOC: DocSummary = {
  id: "abc123def456",
  title: "Doc",
  path: "doc.html",
  folder: "",
  source_relative: "doc.html",
  word_count: 500,
};

let search = "";
function Where() {
  search = useLocation().search;
  return null;
}

function mount(props: Partial<React.ComponentProps<typeof PreviewInspector>> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <Where />
        <PreviewInspector
          kb="docs"
          doc={DOC}
          asSheet
          onMobileClose={() => undefined}
          onComments={() => undefined}
          onVersions={() => undefined}
          {...props}
        />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const TWO = [
  { id: "a", text: "Alpha", level: 1 },
  { id: "b", text: "Beta", level: 2 },
];
function postToc(toc: unknown = TWO, id = DOC.id) {
  act(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        origin: artifactOrigin(id, "docs", deriveArtifactHostSuffix().suffix),
        data: { kind: "kb:toc", toc },
      }),
    );
  });
}
const contents = (c: HTMLElement) => [...c.querySelectorAll(".kb-pinsp__toc-row")].map((r) => r.textContent);

beforeEach(() => {
  localStorage.clear();
  window.matchMedia = ((q: string) => ({
    matches: q.includes("max-width"),
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
  vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("offline"))));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("PreviewInspector on a phone", () => {
  it("is a modal dialog with a handle that closes it", () => {
    const onMobileClose = vi.fn();
    const { container } = mount({ onMobileClose });
    const aside = container.querySelector("aside.kb-pinsp")!;
    expect(aside.getAttribute("id")).toBe("kb-reader-sheet");
    expect(aside.getAttribute("role")).toBe("dialog");
    expect(aside.getAttribute("aria-modal")).toBe("true");
    expect(aside.getAttribute("aria-label")).toBe("reader tools");
    fireEvent.click(container.querySelector('[aria-label="Close the panel"]')!);
    expect(onMobileClose).toHaveBeenCalledTimes(1);
  });

  it("has the six tabs, names the open one, and is never the closed strip", () => {
    localStorage.setItem("kb:inspector-collapsed.detail", "true");
    const { container } = mount({ panelMode: "versions", panelSlot: <div data-testid="slot" /> });
    expect(container.querySelectorAll('[role="tab"]')).toHaveLength(6);
    expect(container.querySelectorAll("[data-kb-itab]")).toHaveLength(4);
    expect(container.querySelector('[aria-selected="true"]')!.textContent).toBe("Versions");
    expect(container.querySelector('[data-testid="slot"]')).not.toBeNull();
    expect(container.querySelector('[data-kb-act="dock-toggle"]')).toBeNull();
  });

  it("begins About with reading, then the contents, open", () => {
    const { container } = mount({ readMark: { state: "unread", mark: null, toggle: () => undefined } });
    postToc();
    const parts = [...container.querySelector(".kb-pinsp__body")!.children].map(
      (el) => el.getAttribute("data-testid") ?? el.querySelector("h3")?.textContent,
    );
    expect(parts).toEqual(["rail-reading", "rail-contents", "This document", "Tags", "rail-details"]);
    expect(contents(container)).toEqual(["Alpha", "Beta"]);
  });

  it("lists no contents for a page whose only heading is its title", () => {
    const { container } = mount();
    postToc([{ id: "a", text: "Alpha", level: 1 }]);
    expect(container.querySelector('[data-testid="rail-contents"]')).toBeNull();
  });

  it("closes and goes to a section; the same one again is asked for again", () => {
    const onMobileClose = vi.fn();
    const onJumpAgain = vi.fn();
    const { container } = mount({ onMobileClose, onJumpAgain });
    postToc();
    const beta = () => container.querySelectorAll(".kb-pinsp__toc-row")[1]!;
    fireEvent.click(beta());
    expect(search).toBe("?sec=b");
    expect(onMobileClose).toHaveBeenCalledTimes(1);
    expect(onJumpAgain).not.toHaveBeenCalled();
    fireEvent.click(beta());
    expect(onJumpAgain).toHaveBeenCalledWith("sec");
    expect(search).toBe("?sec=b");
  });

  it("keeps Tab inside the sheet", () => {
    const { container } = mount({ readMark: { state: "unread", mark: null, toggle: () => undefined } });
    const aside = container.querySelector<HTMLElement>("aside.kb-pinsp")!;
    aside.focus();
    expect(document.activeElement).toBe(aside);
    fireEvent.keyDown(aside, { key: "Tab", shiftKey: true });
    const last = document.activeElement as HTMLElement;
    expect(last).not.toBe(aside);
    fireEvent.keyDown(last, { key: "Tab" });
    // The first stop is the handle.
    expect(document.activeElement).toBe(container.querySelector('[aria-label="Close the panel"]'));
  });

  it("takes the contents only from this document, and only as text", () => {
    const { container } = mount();
    postToc();
    postToc([{ id: "b", text: { a: 1 }, level: 1 }]);
    postToc([...TWO, { id: "c", text: "Gamma", level: 2 }], "ffffffffffff");
    expect(contents(container)).toEqual(["Alpha", "Beta"]);
  });
});
