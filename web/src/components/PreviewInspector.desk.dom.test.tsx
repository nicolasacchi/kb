// @vitest-environment jsdom
//
// DK-READER - the desktop dock: a six-tab icon rail (the strip keeps exactly six `[data-kb-itab]`), the active
// tab's word beside it, and a dock toggle OUTSIDE the strip that collapses the dock to an icon rail and
// persists `kb:inspector-collapsed.detail`. The phone sheet renders none of it.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import PreviewInspector from "./PreviewInspector";
import { LiveTailPortalProvider } from "../context/LiveTailPortalContext";
import type { DocSummary } from "../api/client";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = "kb:inspector-collapsed.detail";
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

function tree(props: Partial<React.ComponentProps<typeof PreviewInspector>> = {}) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return (
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <LiveTailPortalProvider>
          <PreviewInspector
            kb="docs"
            doc={DOC}
            docked
            onComments={() => undefined}
            onVersions={() => undefined}
            {...props}
          />
        </LiveTailPortalProvider>
      </MemoryRouter>
    </QueryClientProvider>
  );
}
const mount = (props: Partial<React.ComponentProps<typeof PreviewInspector>> = {}) => render(tree(props));

beforeEach(() => {
  localStorage.clear();
  vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("offline"))));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("PreviewInspector desktop dock (DK-READER)", () => {
  beforeEach(() => stubMedia(false));

  it("keeps exactly six tabs inside the strip and puts the dock toggle outside it", () => {
    const { container } = mount();
    const strip = container.querySelector(".kb-pinsp__icons")!;
    expect(strip.querySelectorAll("[data-kb-itab]")).toHaveLength(6);
    const toggle = container.querySelector('[data-kb-act="dock-toggle"]')!;
    expect(toggle).not.toBeNull();
    expect(strip.contains(toggle)).toBe(false);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(toggle.getAttribute("aria-label")).toBe("collapse dock");
    // comments and versions icons stay in the strip, as before
    expect(strip.querySelector('[data-kb-act="dock-comments"]')).not.toBeNull();
    expect(strip.querySelector('[data-kb-act="dock-versions"]')).not.toBeNull();
  });

  it("shows the active tab's word beside the strip, and the panel's word in a panel mode", () => {
    const about = mount();
    expect(about.container.querySelector(".kb-pinsp__rail-lbl")?.textContent).toBe("About");
    about.unmount();
    const comments = mount({ panelMode: "comments", panelSlot: <div data-testid="slot" /> });
    expect(comments.container.querySelector(".kb-pinsp__rail-lbl")?.textContent).toBe("Comments");
  });

  it("collapses to an icon rail, persists the choice, and a remount restores it", () => {
    const first = mount({ panelMode: "comments", panelSlot: <div data-testid="slot" /> });
    expect(first.container.querySelector('[data-testid="slot"]')).not.toBeNull();
    fireEvent.click(first.container.querySelector('[data-kb-act="dock-toggle"]')!);
    expect(localStorage.getItem(KEY)).toBe("true");
    const aside = first.container.querySelector("aside.kb-pinsp")!;
    expect(aside.className).toContain("kb-pinsp--rail");
    // icon rail only: the body and the panel slot are unmounted, the rail icons stay
    expect(first.container.querySelector(".kb-pinsp__body")).toBeNull();
    expect(first.container.querySelector('[data-testid="slot"]')).toBeNull();
    expect(first.container.querySelector('[data-kb-act="dock-comments"]')).not.toBeNull();
    expect(first.container.querySelector('[data-kb-act="dock-versions"]')).not.toBeNull();
    expect(first.container.querySelector('[data-kb-act="dock-toggle"]')!.getAttribute("aria-pressed")).toBe("true");
    expect(first.container.querySelector(".kb-pinsp__rail-lbl")).toBeNull();
    first.unmount();

    const again = mount();
    expect(again.container.querySelector("aside.kb-pinsp")!.className).toContain("kb-pinsp--rail");
    expect(again.container.querySelector(".kb-pinsp__body")).toBeNull();
    fireEvent.click(again.container.querySelector('[data-kb-act="dock-toggle"]')!);
    expect(localStorage.getItem(KEY)).toBe("false");
    expect(again.container.querySelector(".kb-pinsp__body")).not.toBeNull();
  });

  it("a rail icon clicked while collapsed expands the dock", () => {
    localStorage.setItem(KEY, "true");
    const onComments = vi.fn();
    const { container } = mount({ onComments });
    fireEvent.click(container.querySelector('[data-kb-act="dock-comments"]')!);
    expect(localStorage.getItem(KEY)).toBe("false");
    expect(onComments).toHaveBeenCalledTimes(1);
    act(() => undefined);
    expect(container.querySelector("aside.kb-pinsp")!.className).not.toContain("kb-pinsp--rail");
  });
});

describe("PreviewInspector phone sheet is unchanged by the desktop dock", () => {
  beforeEach(() => stubMedia(true));

  it("renders no toggle, no wrapper, no label and ignores a stored collapsed flag", () => {
    localStorage.setItem(KEY, "true");
    const { container } = mount({ asSheet: true, onMobileClose: () => undefined });
    expect(container.querySelector('[data-kb-act="dock-toggle"]')).toBeNull();
    expect(container.querySelector(".kb-pinsp__rail")).toBeNull();
    expect(container.querySelector(".kb-pinsp__rail-lbl")).toBeNull();
    expect(container.querySelector("aside.kb-pinsp")!.className).toBe("kb-pinsp");
    expect(container.querySelector(".kb-pinsp__body")).not.toBeNull();
  });
});
