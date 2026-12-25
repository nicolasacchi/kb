// @vitest-environment jsdom
//
// PH2-TOOLS-A - the reader tools sheet on a phone: no head or grab pill or X, the contract ids kept, six
// rail tabs, a caption naming the active tab (not About), and Contents leading About, open. The desktop
// (docked, not a sheet) tree keeps its head and its caption-free rail, and lists no Topics.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import PreviewInspector from "./PreviewInspector";
import { LiveTailPortalProvider } from "../context/LiveTailPortalContext";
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

function stubMedia(mobile: boolean) {
  window.matchMedia = ((q: string) => ({
    matches: q.includes("max-width") ? mobile : false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
}

function mount(props: Partial<React.ComponentProps<typeof PreviewInspector>> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <LiveTailPortalProvider>
        <PreviewInspector
          kb="docs"
          doc={DOC}
          docked
          onMobileClose={() => undefined}
          onComments={() => undefined}
          onVersions={() => undefined}
          {...props}
        />
        </LiveTailPortalProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const TWO = [
  { id: "a", text: "Alpha", level: 1 },
  { id: "b", text: "Beta", level: 2 },
];
function postToc(toc: unknown = TWO) {
  act(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        origin: artifactOrigin(DOC.id, "docs", deriveArtifactHostSuffix().suffix),
        data: { kind: "kb:toc", toc },
      }),
    );
  });
}

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("offline"))));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("PreviewInspector on a phone sheet", () => {
  beforeEach(() => stubMedia(true));

  it("has no head, grab pill or X, and keeps the dialog contract", () => {
    const { container } = mount({ asSheet: true });
    expect(container.querySelector(".kb-pinsp__sheet-head")).toBeNull();
    expect(container.querySelector(".kb-pinsp__grab")).toBeNull();
    expect(container.querySelector(".kb-pinsp__sheet-x")).toBeNull();
    const aside = container.querySelector("aside.kb-pinsp")!;
    expect(aside.getAttribute("id")).toBe("kb-reader-sheet");
    expect(aside.getAttribute("role")).toBe("dialog");
    expect(aside.getAttribute("aria-modal")).toBe("true");
    expect(aside.getAttribute("aria-label")).toBe("reader tools");
  });

  it("keeps six inspector tabs plus comments and versions, with unchanged names", () => {
    const { container } = mount({ asSheet: true });
    expect(container.querySelectorAll("[data-kb-itab]")).toHaveLength(6);
    expect(container.querySelector('[data-kb-act="dock-comments"]')!.getAttribute("aria-label")).toBe("comments");
    expect(container.querySelector('[data-kb-act="dock-versions"]')!.getAttribute("aria-label")).toBe("versions");
    expect(container.querySelector('[data-kb-itab="meta"]')!.getAttribute("title")).toBe("Meta");
  });

  it("captions the active tab, except About", () => {
    const about = mount({ asSheet: true });
    expect(about.container.querySelector(".kb-pinsp__rail-cap")).toBeNull();
    about.unmount();
    const versions = mount({ asSheet: true, panelMode: "versions", panelSlot: <div /> });
    expect(versions.container.querySelector(".kb-pinsp__rail-cap")?.textContent).toBe("versions");
    versions.unmount();
    const comments = mount({ asSheet: true, panelMode: "comments", panelSlot: <div /> });
    expect(comments.container.querySelector(".kb-pinsp__rail-cap")?.textContent).toBe("comments");
  });

  it("puts Contents first in About and open", () => {
    const { container } = mount({ asSheet: true });
    postToc();
    const body = container.querySelector(".kb-pinsp__body")!;
    const first = body.querySelector("h4")!;
    expect(first.textContent).toBe("Topics (2)");
    expect(body.querySelector(".kb-pinsp__toc")).not.toBeNull();
  });

  it("lists no contents for a page whose only heading is its title", () => {
    const { container } = mount({ asSheet: true });
    postToc([{ id: "a", text: "Alpha", level: 1 }]);
    expect(container.querySelector(".kb-pinsp__topics-h")).toBeNull();
  });

  it("keeps Tab inside the sheet", () => {
    const { container } = mount({
      asSheet: true,
      readMark: { state: "unread", mark: null, toggle: () => undefined },
    });
    const aside = container.querySelector<HTMLElement>("aside.kb-pinsp")!;
    aside.focus();
    expect(document.activeElement).toBe(aside);
    fireEvent.keyDown(aside, { key: "Tab", shiftKey: true });
    const last = document.activeElement as HTMLElement;
    expect(last).not.toBe(aside);
    fireEvent.keyDown(last, { key: "Tab" });
    // The first stop is the active tab of the rail.
    expect(document.activeElement).toBe(container.querySelector('[data-kb-itab="all"]'));
  });

  it("ignores a contents list whose text is not a string", () => {
    const { container } = mount({ asSheet: true });
    postToc();
    postToc([{ id: "b", text: { a: 1 }, level: 1 }]);
    const rows = [...container.querySelectorAll(".kb-pinsp__toc-row")].map((r) => r.textContent);
    expect(rows).toEqual(["Alpha", "Beta"]);
  });
});

describe("PreviewInspector on desktop (docked)", () => {
  beforeEach(() => stubMedia(false));

  it("has no sheet head without a close handler", () => {
    const { container } = mount({ onMobileClose: undefined });
    expect(container.querySelector(".kb-pinsp__sheet-head")).toBeNull();
    expect(container.querySelector(".kb-pinsp__rail-cap")).toBeNull();
    expect(container.querySelector("aside.kb-pinsp")!.getAttribute("id")).toBeNull();
  });

  it("keeps the head when a close handler is passed, and leaves the contents to the index beside the page", () => {
    const { container } = mount();
    expect(container.querySelector(".kb-pinsp__sheet-head")).not.toBeNull();
    expect(container.querySelector(".kb-pinsp__rail-cap")).toBeNull();
    postToc();
    const heads = [...container.querySelectorAll(".kb-pinsp__body h4")].map((h) => h.textContent);
    expect(heads.indexOf("Passport")).toBeGreaterThanOrEqual(0);
    expect(heads.some((h) => (h ?? "").startsWith("Topics"))).toBe(false);
    expect(container.querySelector(".kb-pinsp__toc")).toBeNull();
  });
});
