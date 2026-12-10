// @vitest-environment jsdom
//
// DKSHELLA - the desktop Spine: names and titles on every icon-only control, the keyboard-help and theme
// controls, the workspace selector as a listbox Menu, saved queries with an inline name field (no browser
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
      { name: "mem", doc_count: 2 },
      { name: "canon", doc_count: 3 },
    ],
  }),
}));
vi.mock("../../hooks/useActiveKb", () => ({
  useActiveKb: () => "canon",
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
    const { container } = mount();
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
    const { container } = mount();
    const anchor = container.querySelector(".kb-anchor")!;
    expect(anchor.className).toBe("kb-ibtn kb-ibtn--badge kb-anchor");
    expect(anchor.querySelector(".kb-ibtn__badge")!.getAttribute("aria-hidden")).toBe("true");
    const inbox = screen.getByTestId("header-inbox");
    expect(inbox.className).toBe("kb-ibtn kb-ibtn--accent kb-ibtn--badge kb-inbox");
    expect(inbox.getAttribute("aria-label")).toBe("comments inbox: 3 open");
    expect(container.querySelector('[data-kb-act="capture"]')!.className).toBe("kb-ibtn");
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

describe("workspace selector Menu (DKSHELLA)", () => {
  it("opens a listbox with aria-selected options; arrows move, Esc closes and returns focus", () => {
    const { container } = mount();
    const trigger = container.querySelector<HTMLElement>(".kb-selector-wrap .kb-ws")!;
    fireEvent.click(trigger);
    const list = screen.getByRole("listbox");
    expect(list.className).toContain("kb-popover");
    const opts = screen.getAllByRole("option");
    expect(opts.map((o) => o.textContent)).toEqual(["canon", "mem"]);
    expect(opts[0].getAttribute("aria-selected")).toBe("true");
    expect(opts[1].getAttribute("aria-selected")).toBe("false");
    expect(document.activeElement).toBe(opts[0]);
    fireEvent.keyDown(opts[0], { key: "ArrowDown" });
    expect(document.activeElement).toBe(opts[1]);
    fireEvent.keyDown(opts[1], { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("picking a kb sets ?kb= (the URL stays the one source of truth)", () => {
    const { container } = mount("/?view=list&kb=canon");
    fireEvent.click(container.querySelector(".kb-selector-wrap .kb-ws")!);
    fireEvent.click(screen.getByRole("option", { name: /mem/ }));
    expect(screen.getByTestId("where").textContent).toBe("/?view=list&kb=mem");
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
