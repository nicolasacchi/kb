// @vitest-environment jsdom
//
// DKSHELLA - the desktop Spine: names and titles on every icon-only control, the keyboard-help and theme
// controls, the corpus pill and its popover (the list itself: CorpusPicker.dom.test), saved queries with an inline name field (no browser
// prompt), and no `window.prompt` anywhere in Header.tsx.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import Header from "./Header";

const h = vi.hoisted(() => ({
  explicitKb: "canon" as string | null,
  theme: "dark" as "dark" | "light" | "system",
  queries: [{ name: "recent", path: "/", search: "?since=7d", saved_at: 1 }] as Array<{
    name: string;
    path: string;
    search: string;
    saved_at: number;
  }>,
  save: vi.fn(() => true),
  remove: vi.fn(),
}));

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../../hooks/useKbs", () => ({
  useKbs: () => ({
    data: [
      { name: "notes", doc_count: 2 },
      { name: "memory-alpha", kind: "memory", memory_scope: "project", doc_count: 4 },
      { name: "canon", doc_count: 3 },
    ],
  }),
}));
vi.mock("../../hooks/useActiveKb", () => ({
  useActiveKb: () => h.explicitKb ?? "canon",
  useExplicitKb: () => h.explicitKb,
}));
vi.mock("../../hooks/useAnchors", () => ({ useAnchors: () => ({ count: 2 }) }));
vi.mock("../../hooks/useInbox", () => ({ useInbox: () => ({ totalOpen: 3 }) }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => null }));
vi.mock("../../hooks/useNavState", () => ({ useNavItems: () => [] }));
vi.mock("../../hooks/useSiblingChip", () => ({ useSiblingChip: () => null }));
vi.mock("../../hooks/useSavedQueries", () => ({
  useSavedQueries: () => ({
    queries: h.queries,
    save: h.save,
    remove: h.remove,
    matchesCurrent: () => undefined,
  }),
}));
vi.mock("../../api/prefs", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/prefs")>()),
  loadPrefs: () => ({ theme: h.theme }),
  cycleTheme: () => {
    h.theme = h.theme === "dark" ? "light" : h.theme === "light" ? "system" : "dark";
    return h.theme;
  },
}));
vi.mock("./WaitingChip", () => ({ default: () => null }));
vi.mock("./DeskPill", () => ({ default: () => null }));
vi.mock("./DaemonStatus", () => ({ default: () => null }));

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};

function Where() {
  const l = useLocation();
  return <span data-testid="where">{l.pathname + l.search}</span>;
}

function mount(path = "/?kb=canon") {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <Header onOpenCmdk={() => {}} onToggleDrawer={() => {}} />
      <Where />
    </MemoryRouter>,
  );
}

beforeEach(() => {
  h.explicitKb = "canon";
  h.theme = "dark";
  h.queries = [{ name: "recent", path: "/", search: "?since=7d", saved_at: 1 }];
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("Header desktop (DKSHELLA)", () => {
  it("every icon-only control has an aria-label AND a title", () => {
    const { container } = mount("/notes?kb=canon");
    // Every control in the right cluster (the pills carry only a hidden count, so they are icon-only too).
    const all = Array.from(container.querySelectorAll<HTMLElement>(".kb-spine__right a, .kb-spine__right button"));
    expect(all.length).toBeGreaterThanOrEqual(7);
    for (const el of all) {
      expect(el.getAttribute("aria-label"), el.outerHTML).toBeTruthy();
      expect(el.getAttribute("title"), el.outerHTML).toBeTruthy();
    }
    for (const name of ["capture", "saved queries", "keyboard shortcuts", "cycle theme", "Settings"]) {
      expect(screen.getByLabelText(name), name).toBeTruthy();
    }
  });

  it("the right cluster is IconBtn-looking and the pills hide their count from AT", () => {
    const { container } = mount("/notes?kb=canon");
    const anchor = container.querySelector(".kb-anchor")!;
    expect(anchor.className).toBe("kb-ibtn kb-ibtn--badge kb-anchor");
    expect(anchor.querySelector(".kb-ibtn__badge")!.getAttribute("aria-hidden")).toBe("true");
    const inbox = screen.getByTestId("header-inbox");
    expect(inbox.className).toBe("kb-ibtn kb-ibtn--accent kb-ibtn--badge kb-inbox");
    expect(inbox.getAttribute("aria-label")).toBe("comments inbox: 3 open");
    expect(container.querySelector('[data-kb-act="capture"]')!.className).toBe("kb-ibtn");
  });

  it("leaves search and Add to the Library, which has its own; the map as a home keeps the bar's", () => {
    const has = (c: HTMLElement) => ["[data-kb-act='capture']", ".kb-search-mini"].map((s) => c.querySelector(s) !== null);
    expect(has(mount("/?kb=canon").container)).toEqual([false, false]);
    cleanup();
    expect(has(mount("/?kb=canon&shell=map").container)).toEqual([true, true]);
    cleanup();
    expect(has(mount("/notes?kb=canon").container)).toEqual([true, true]);
  });

  it("the keyboard help button is the Keyboard icon and still toggles the sheet", () => {
    const { container } = mount();
    const btn = container.querySelector<HTMLElement>('[data-kb-act="keyhelp"]')!;
    expect(btn.getAttribute("title")).toBe("keyboard shortcuts (?)");
    expect(btn.getAttribute("aria-label")).toBe("keyboard shortcuts");
    expect(btn.querySelector("svg")).not.toBeNull();
    expect(btn.textContent).toBe("");
    const seen = vi.fn();
    window.addEventListener("kb:keyhelp.toggle", seen);
    fireEvent.click(btn);
    window.removeEventListener("kb:keyhelp.toggle", seen);
    expect(seen).toHaveBeenCalledTimes(1);
  });

  it("theme is one click: the name stays 'cycle theme', the title names the next state, the icon follows", () => {
    mount();
    const btn = screen.getByRole("button", { name: "cycle theme" });
    expect(btn.getAttribute("title")).toBe("theme: dark — click for light");
    const before = btn.innerHTML;
    fireEvent.click(btn);
    const after = screen.getByRole("button", { name: "cycle theme" });
    expect(after.getAttribute("title")).toBe("theme: light — click for system");
    expect(after.innerHTML).not.toBe(before);
  });

  it("the theme icon follows a change made elsewhere (Cmdk, Settings) via the prefs signal", () => {
    mount();
    const btn = screen.getByRole("button", { name: "cycle theme" });
    expect(btn.getAttribute("title")).toBe("theme: dark — click for light");
    h.theme = "system";
    act(() => {
      window.dispatchEvent(new Event("kb:prefs-changed"));
    });
    expect(screen.getByRole("button", { name: "cycle theme" }).getAttribute("title")).toBe("theme: system — click for dark");
  });

  it("Header.tsx has no window.prompt", () => {
    const src = fs.readFileSync("src/components/chrome/Header.tsx", "utf8");
    expect(src).not.toMatch(/window\.prompt|\bprompt\(/);
  });
});

describe("the corpus pill (DKSHELLA)", () => {
  it("opens the list with the keyboard in its field; arrows move, Esc closes and returns focus", () => {
    const { container } = mount();
    const trigger = container.querySelector<HTMLElement>(".kb-selector-wrap .kb-ws")!;
    fireEvent.click(trigger);
    expect(screen.getByRole("listbox").closest(".kb-popover")).not.toBeNull();
    const opts = screen.getAllByRole("option");
    expect(opts.map((o) => o.querySelector(".kb-picker__name")!.textContent)).toEqual(["canon", "notes"]);
    expect(opts[0].getAttribute("aria-selected")).toBe("true");
    expect(opts[1].getAttribute("aria-selected")).toBe("false");
    const field = screen.getByRole("combobox", { name: "Find a corpus" });
    expect(document.activeElement).toBe(field);
    expect(field.getAttribute("aria-activedescendant")).toBe(opts[0].id);
    fireEvent.keyDown(field, { key: "ArrowDown" });
    expect(field.getAttribute("aria-activedescendant")).toBe(opts[1].id);
    expect(document.activeElement).toBe(field);
    fireEvent.keyDown(field, { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("a press outside and a Tab out close it without pulling the focus back", () => {
    const { container } = mount();
    const trigger = container.querySelector<HTMLElement>(".kb-selector-wrap .kb-ws")!;
    fireEvent.click(trigger);
    fireEvent.pointerDown(screen.getByTestId("where"));
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).not.toBe(trigger);
    fireEvent.click(trigger);
    fireEvent.blur(screen.getByRole("combobox"), { relatedTarget: screen.getByLabelText("Settings") });
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("picking a kb sets ?kb= (the URL stays the one source of truth)", () => {
    const { container } = mount("/?view=list&kb=canon");
    fireEvent.click(container.querySelector(".kb-selector-wrap .kb-ws")!);
    fireEvent.click(screen.getByRole("option", { name: /notes/ }));
    expect(screen.getByTestId("where").textContent).toBe("/?view=list&kb=notes");
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("on Memory and the Worklog pages it names no corpus, and a pick opens the Library", () => {
    for (const at of ["/memory?kb=canon", "/sessions", "/sessions/s1", "/slates/notes", "/replay/sessions/s1", "/day"]) {
      const { container } = mount(at);
      const pill = container.querySelector<HTMLElement>(".kb-selector-wrap .kb-ws")!;
      expect(pill.querySelector(".kb-ws-name")!.textContent, at).toBe("Corpora");
      expect(pill.getAttribute("data-scope"), at).toBe("unscoped");
      expect(pill.getAttribute("title"), at).toBe("Pick a corpus to open its documents");
      fireEvent.click(pill);
      expect(screen.queryByRole("option", { selected: true }), at).toBeNull();
      fireEvent.click(screen.getByRole("option", { name: /notes/ }));
      expect(screen.getByTestId("where").textContent, at).toBe("/?kb=notes");
      cleanup();
    }
  });

  it("an old link to a memory corpus keeps its real name in the pill", () => {
    h.explicitKb = "memory-alpha";
    const { container } = mount("/?kb=memory-alpha");
    const pill = container.querySelector<HTMLElement>(".kb-selector-wrap .kb-ws")!;
    expect(pill.querySelector(".kb-ws-name")!.textContent).toBe("memory-alpha");
    fireEvent.click(pill);
    expect(screen.getByTestId("kb-picker-about").textContent).toContain("memory-alpha holds memories.");
  });

  it("an unscoped pill is dashed by class (never dimmed) and says 'click to pin'", () => {
    h.explicitKb = null;
    const { container } = mount("/");
    const pill = container.querySelector<HTMLElement>(".kb-selector-wrap .kb-ws")!;
    expect(pill.classList.contains("kb-ws--unscoped")).toBe(true);
    expect(pill.getAttribute("data-scope")).toBe("unscoped");
    expect(pill.getAttribute("title")).toBe("default scope — click to pin a corpus");
  });
});

describe("saved queries Menu (DKSHELLA)", () => {
  const openMenu = () => fireEvent.click(screen.getByRole("button", { name: "saved queries" }));

  it("a saved row restores the query", () => {
    mount("/memory");
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: "recent" }));
    expect(screen.getByTestId("where").textContent).toBe("/?since=7d");
  });

  it("remove removes", () => {
    mount();
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: /Remove recent/ }));
    expect(h.remove).toHaveBeenCalledWith("recent");
  });

  it("save current query asks for the name INLINE: Enter saves, no window.prompt", () => {
    const prompt = vi.spyOn(window, "prompt").mockReturnValue("nope");
    mount();
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: /Save current query/ }));
    const input = screen.getByRole("textbox", { name: "Name this query" });
    fireEvent.change(input, { target: { value: "mine" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(h.save).toHaveBeenCalledWith("mine");
    expect(screen.queryByRole("textbox", { name: "Name this query" })).toBeNull();
    expect(prompt).not.toHaveBeenCalled();
    prompt.mockRestore();
  });

  it("Tab out of the saved-query surface closes the inline field", () => {
    mount();
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: /Save current query/ }));
    const input = screen.getByRole("textbox", { name: "Name this query" });
    const outside = document.createElement("button");
    document.body.appendChild(outside);
    act(() => {
      fireEvent.blur(input, { relatedTarget: outside });
    });
    expect(screen.queryByRole("textbox", { name: "Name this query" })).toBeNull();
    expect(h.save).not.toHaveBeenCalled();
    outside.remove();
  });

  it("Esc cancels the inline field without saving", () => {
    mount();
    openMenu();
    fireEvent.click(screen.getByRole("menuitem", { name: /Save current query/ }));
    const input = screen.getByRole("textbox", { name: "Name this query" });
    fireEvent.change(input, { target: { value: "mine" } });
    act(() => {
      fireEvent.keyDown(input, { key: "Escape" });
    });
    expect(screen.queryByRole("textbox", { name: "Name this query" })).toBeNull();
    expect(h.save).not.toHaveBeenCalled();
  });
});
