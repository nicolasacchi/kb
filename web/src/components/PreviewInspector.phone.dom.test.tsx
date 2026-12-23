// @vitest-environment jsdom
//
// PH2-TOOLS-A - the reader tools sheet on a phone: no head or grab pill or X, the contract ids kept, six
// rail tabs, a caption naming the active tab (not About), and Contents leading About, open. The desktop
// (docked, not a sheet) tree keeps its head, its caption-free rail and Topics after Passport.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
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

function postToc(toc: unknown = [{ id: "a", text: "Alpha", level: 1 }]) {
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
    expect(first.textContent).toBe("Topics (1)");
    expect(body.querySelector(".kb-pinsp__toc")).not.toBeNull();
  });

  it("ignores a contents list whose text is not a string", () => {
    const { container } = mount({ asSheet: true });
    postToc();
    postToc([{ id: "b", text: { a: 1 }, level: 1 }]);
    const rows = [...container.querySelectorAll(".kb-pinsp__toc-row")].map((r) => r.textContent);
    expect(rows).toEqual(["Alpha"]);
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

  it("keeps the head when a close handler is passed and Topics after Passport, collapsed", () => {
    const { container } = mount();
    expect(container.querySelector(".kb-pinsp__sheet-head")).not.toBeNull();
    expect(container.querySelector(".kb-pinsp__rail-cap")).toBeNull();
    postToc();
    const heads = [...container.querySelectorAll(".kb-pinsp__body h4")].map((h) => h.textContent);
    expect(heads.indexOf("Passport")).toBeGreaterThanOrEqual(0);
    expect(heads.indexOf("Topics (1)")).toBeGreaterThan(heads.indexOf("Passport"));
    expect(container.querySelector(".kb-pinsp__toc")).toBeNull();
  });
});
