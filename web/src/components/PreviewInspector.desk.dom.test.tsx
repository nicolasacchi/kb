// @vitest-environment jsdom
//
// The document's panel on a computer: six tabs on the shared frame, one of them open and only its body on the
// page, and the closed strip. What a stored choice opens, where the focus goes, and what About says.
import { act, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import PreviewInspector from "./PreviewInspector";
import type { DocSummary } from "../api/client";
import { __resetToasts, peekToasts } from "../lib/toast";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = "kb:inspector-collapsed.detail";
const TAB_KEY = "kb:inspector-tab.detail";
const DOC: DocSummary = {
  id: "abc123def456",
  title: "Doc",
  path: "doc.html",
  folder: "",
  source_relative: "doc.html",
  word_count: 500,
};
type Props = React.ComponentProps<typeof PreviewInspector>;

function tree(props: Partial<Props> = {}) {
  return (
    <MemoryRouter>
      <PreviewInspector
        kb="docs"
        doc={DOC}
        onComments={() => undefined}
        onVersions={() => undefined}
        {...props}
      />
    </MemoryRouter>
  );
}
function mount(node = tree()) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { container } = render(<QueryClientProvider client={qc}>{node}</QueryClientProvider>);
  const at = <T extends HTMLElement>(sel: string) => container.querySelector<T>(sel)!;
  return { container, at, open: () => at('[role="tab"][aria-selected="true"]') };
}
/** The panel with the route's part of it: which of Comments and Versions is open. */
function Route(props: Partial<Props>) {
  const [mode, setMode] = useState<Props["panelMode"]>("inspect");
  return tree({
    panelMode: mode,
    onComments: () => setMode("comments"),
    onVersions: () => setMode("versions"),
    onSwitchToInspect: () => setMode("inspect"),
    panelSlot: mode === "inspect" ? undefined : <div data-testid="slot">{mode}</div>,
    ...props,
  });
}

beforeEach(() => {
  localStorage.clear();
  __resetToasts();
  window.matchMedia = ((q: string) => ({
    matches: false,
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

describe("the tabs", () => {
  it("are About, Comments, Links, Folder, Sessions and Versions, and only the open one shows its name", () => {
    const { container, at } = mount();
    const tabs = [...container.querySelectorAll('.kb-pinsp__icons [role="tab"]')];
    expect(tabs.map((t) => t.getAttribute("title"))).toEqual(["About", "Comments", "Links", "Folder", "Sessions", "Versions"]);
    expect(tabs.map((t) => t.getAttribute("data-kb-itab") ?? t.getAttribute("data-kb-act"))).toEqual([
      "all",
      "dock-comments",
      "links",
      "folder",
      "sessions",
      "dock-versions",
    ]);
    expect(tabs.map((t) => t.textContent)).toEqual(["About", "", "", "", "", ""]);
    // Shrink is no tab.
    expect(at(".kb-pinsp__icons").contains(at('[data-kb-act="dock-toggle"]'))).toBe(false);
  });

  it("have no Comments without a way to them, and call the folder of a session's record Work", () => {
    const { container } = mount(tree({ onComments: undefined, doc: { ...DOC, kb_category: "memory-session" } }));
    expect([...container.querySelectorAll('[role="tab"]')].map((t) => t.getAttribute("title"))).toEqual([
      "About",
      "Links",
      "Work",
      "Sessions",
      "Versions",
    ]);
  });

  it("carry one number: the open comments", () => {
    const { container, at } = mount(tree({ commentCount: 3 }));
    expect([...container.querySelectorAll(".kb-panel__badge")].map((b) => b.getAttribute("data-kb-act"))).toEqual(["comments-badge"]);
    expect(at('[data-kb-act="dock-comments"]').getAttribute("aria-label")).toBe("Comments, 3 open");
  });

  it("open what was chosen last, also under the name of a tab that is gone", () => {
    for (const [stored, title] of [["meta", "About"], ["story", "Sessions"], ["folder", "Folder"], ["toString", "About"]] as const) {
      localStorage.setItem(TAB_KEY, stored);
      expect(mount().open().getAttribute("title"), stored).toBe(title);
      cleanup();
    }
  });

  it("are one Tab stop, and the arrows open the next one", () => {
    const { container, open } = mount(<Route />);
    const tabs = [...container.querySelectorAll<HTMLElement>('[role="tab"]')];
    expect(tabs.filter((t) => t.tabIndex === 0)).toEqual([tabs[0]]);
    tabs[0]!.focus();
    fireEvent.keyDown(tabs[0]!, { key: "ArrowRight" });
    expect(open().getAttribute("title")).toBe("Comments");
    expect(document.activeElement).toBe(open());
    fireEvent.keyDown(open(), { key: "ArrowRight" });
    expect(open().getAttribute("title")).toBe("Links");
    expect(container.querySelector('[data-testid="slot"]')).toBeNull();
    expect(localStorage.getItem(TAB_KEY)).toBe("links");
  });

  it("do nothing when the open one is pressed", () => {
    const calls = { onComments: vi.fn(), onSwitchToInspect: vi.fn() };
    const { at } = mount(tree({ panelMode: "comments", panelSlot: <div data-testid="slot" />, ...calls }));
    fireEvent.click(at('[data-kb-act="dock-comments"]'));
    expect(calls.onComments).not.toHaveBeenCalled();
    expect(calls.onSwitchToInspect).not.toHaveBeenCalled();
    expect(at('[data-testid="slot"]')).not.toBeNull();
  });

  it("have only the open one's body on the page", () => {
    const { container, at } = mount(<Route />);
    expect(container.querySelector('[data-testid="rail-passport"]')).not.toBeNull();
    fireEvent.click(at('[data-kb-itab="sessions"]'));
    expect(container.querySelector('[data-testid="rail-passport"]')).toBeNull();
    expect(container.querySelector('[data-testid="rail-story"]')).not.toBeNull();
    fireEvent.click(at('[data-kb-act="dock-versions"]'));
    expect(at(".kb-pinsp__body").textContent).toBe("versions");
    expect(container.querySelectorAll('[role="tabpanel"]')).toHaveLength(1);
  });
});

describe("the closed panel", () => {
  it("is a strip of the same tabs without a body; Shrink and Expand hand each other the focus", () => {
    const first = mount(<Route />);
    fireEvent.click(first.at('[data-kb-act="dock-comments"]'));
    first.at('[data-kb-act="dock-toggle"]').focus();
    fireEvent.click(first.at('[data-kb-act="dock-toggle"]'));
    expect(localStorage.getItem(KEY)).toBe("true");
    expect(first.at("aside.kb-pinsp").className).toContain("kb-pinsp--rail");
    expect(first.container.querySelector(".kb-pinsp__body, [data-testid=\"slot\"]")).toBeNull();
    expect(first.container.querySelectorAll("[data-kb-itab], [data-kb-act^=\"dock-\"]:not([data-kb-act=\"dock-toggle\"])")).toHaveLength(6);
    expect(document.activeElement).toBe(first.at('[data-kb-act="dock-toggle"]'));
    expect(document.activeElement!.getAttribute("aria-label")).toBe("Expand panels");
    cleanup();

    const again = mount(<Route />);
    expect(again.at("aside.kb-pinsp").className).toContain("kb-pinsp--rail");
    fireEvent.click(again.at('[data-kb-act="dock-toggle"]'));
    expect(localStorage.getItem(KEY)).toBe("false");
    expect(again.at(".kb-pinsp__body")).not.toBeNull();
    expect(document.activeElement!.getAttribute("aria-label")).toBe("Shrink panels");
  });

  it("opens on the tab whose icon is pressed, with the focus on it", () => {
    localStorage.setItem(KEY, "true");
    const { at, open } = mount(<Route />);
    fireEvent.click(at('[data-kb-act="dock-comments"]'));
    expect(localStorage.getItem(KEY)).toBe("false");
    expect(at('[data-testid="slot"]').textContent).toBe("comments");
    expect(document.activeElement).toBe(open());
    expect(open().getAttribute("title")).toBe("Comments");
  });
});

describe("About", () => {
  const TAGGED = { ...DOC, tags: ["alpha", "beta"], kb_category: "design" };

  it("shows each tag once, with its words in the ink and its hue on the border", () => {
    const { container, at } = mount(tree({ doc: TAGGED, onMetaChange: () => undefined }));
    expect([...container.querySelectorAll(".kb-pinsp__tagchip-link")].map((a) => a.textContent)).toEqual(["alpha", "beta"]);
    expect(at(".kb-pinsp__body").textContent!.split("alpha")).toHaveLength(2);
    const chip = at(".kb-pinsp__tagchip");
    expect(chip.style.color).toBe("");
    expect(chip.style.borderColor).not.toBe("");
  });

  it("has the editor behind Edit tags, and no editor for the second document", () => {
    const { container, at } = mount(tree({ doc: TAGGED, onMetaChange: () => undefined }));
    expect(container.querySelector('input, [aria-label^="remove tag"]')).toBeNull();
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    expect(at('[aria-label="remove tag alpha"]')).not.toBeNull();
    expect(at<HTMLInputElement>('input[aria-label="artifact category"]').value).toBe("design");
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    expect(container.querySelector("input")).toBeNull();
    cleanup();
    expect(mount(tree({ doc: TAGGED })).container.querySelector('[data-kb-act="edit-tags"]')).toBeNull();
  });

  it("has at most one main button, and it marks the document as read", () => {
    const toggle = vi.fn();
    const { container } = mount(tree({ doc: TAGGED, onMetaChange: () => undefined, readMark: { state: "unread", mark: null, toggle } }));
    const main = container.querySelectorAll(".kb-panel__btn--main");
    expect(main).toHaveLength(1);
    fireEvent.click(main[0]!);
    expect(toggle).toHaveBeenCalledTimes(1);
  });

  it("leaves the contents to the index beside the page", () => {
    const { container } = mount();
    expect(container.querySelector('[data-testid="rail-contents"]')).toBeNull();
  });

  it("a removed tag can be put back", async () => {
    const saved: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init?: RequestInit) => {
        if (init?.method !== "PATCH") throw new Error("offline");
        const body = JSON.parse(String(init.body)) as { tags: string[] };
        saved.push(body.tags);
        return new Response(JSON.stringify({ tags: body.tags, kb_category: null }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }),
    );
    // The route owns the document: it takes the patch, as detail.tsx does.
    function Owner() {
      const [doc, setDoc] = useState<DocSummary>({ ...DOC, tags: ["alpha", "beta"] });
      return tree({ doc, onMetaChange: (patch) => setDoc((d) => ({ ...d, ...patch })) });
    }
    const { container, at } = mount(<Owner />);
    const chips = () => [...container.querySelectorAll(".kb-pinsp__tagchip-link")].map((a) => a.textContent);
    fireEvent.click(at('[data-kb-act="edit-tags"]'));
    fireEvent.click(at('[aria-label="remove tag alpha"]'));
    await waitFor(() => expect(peekToasts()).toHaveLength(1));
    expect(chips()).toEqual(["beta"]);
    act(() => peekToasts()[0]!.action!.onClick());
    await waitFor(() => expect(saved).toEqual([["beta"], ["alpha", "beta"]]));
    expect(chips()).toEqual(["alpha", "beta"]);
  });
});
