// @vitest-environment jsdom
// The list behind the corpus pill: what is shown, what stays closed, what a
// search finds, and the keyboard.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { rememberKb } from "../../api/prefs";
import type { MenuCorpus } from "../../lib/corpusGroups";
import { forgetProjectHere, getProjectHere, setProjectHere } from "../../lib/projectHere";
import CorpusPicker from "./CorpusPicker";

const h = vi.hoisted(() => ({ kbs: undefined as unknown, opts: undefined as unknown }));
vi.mock("../../hooks/useKbs", () => ({
  useKbs: (opts: unknown) => {
    h.opts = opts;
    return { data: h.kbs };
  },
}));

const now = Math.floor(Date.now() / 1000);
const doc = (name: string, over: Partial<MenuCorpus> = {}): MenuCorpus => ({
  name,
  kind: "documents",
  doc_count: 7,
  newest_doc_at: now - 60,
  ...over,
});
const ACTIVE = ["atlas", "books", "canon", "drafts", "essays"].map((n, i) => doc(n, { newest_doc_at: now - 60 * (i + 1) }));
const MANY: MenuCorpus[] = [
  ...ACTIVE,
  doc("old-notes", { newest_doc_at: now - 90 * 86_400 }),
  doc("quiet", { newest_doc_at: null }),
  doc("resting", { paused: true, doc_count: 0 }),
  doc("memory-alpha", { kind: "memory", memory_scope: "project" }),
  doc("sessions", { kind: "sessions", memory_scope: "global" }),
  doc("uploads", { kind: "files" }),
];

function Where() {
  const l = useLocation();
  return <output data-testid="where">{l.pathname + l.search}</output>;
}
const where = () => screen.getByTestId("where").textContent;
const onClose = vi.fn();
function mount({ at = "/?view=list&kb=canon", current = "canon" as string | null, autoFocus = true } = {}) {
  return render(
    <MemoryRouter initialEntries={[at]}>
      <CorpusPicker current={current} autoFocus={autoFocus} onClose={onClose} />
      <Where />
    </MemoryRouter>,
  );
}
const field = () => screen.getByRole("combobox", { name: "Find a corpus" });
const type = (value: string) => fireEvent.change(field(), { target: { value } });
const press = (key: string) => fireEvent.keyDown(field(), { key });
const texts = () => screen.queryAllByRole("option").map((o) => o.textContent!.replace(/\s+/g, " ").trim());
const pointed = () => document.getElementById(field().getAttribute("aria-activedescendant")!)!.textContent;

beforeEach(() => {
  h.kbs = MANY;
  window.localStorage.clear();
  onClose.mockClear();
});
afterEach(() => {
  cleanup();
  act(forgetProjectHere);
});

describe("CorpusPicker", () => {
  it("lists the corpora of the project the person comes from first, under its name, and chooses none", () => {
    setProjectHere({ ...getProjectHere(), place: "terminal:t1", project: "garden", label: "garden", corpora: ["quiet", "books"] });
    rememberKb("books");
    rememberKb("canon");
    mount();
    expect(screen.getAllByRole("group").map((g) => g.getAttribute("aria-label"))).toEqual(["This project: garden", "Recent", "Active"]);
    // A quiet one is not behind the closed row then, and none is listed twice.
    expect(texts()).toEqual(["quiet 7", "books 7", "canon 7", "atlas 7", "drafts 7", "essays 7"]);
    expect(where()).toBe("/?view=list&kb=canon");
    press("Enter");
    expect(where()).toBe("/?view=list&kb=quiet");
  });

  it("shows the last used, the active ones, and one closed row for the others", () => {
    rememberKb("old-notes");
    rememberKb("canon");
    mount();
    expect(screen.getAllByRole("group").map((g) => g.getAttribute("aria-label"))).toEqual(["Recent", "Active"]);
    expect(texts()).toEqual(["canon 7", "old-notes 7", "atlas 7", "books 7", "drafts 7", "essays 7"]);
    expect(screen.getByRole("option", { selected: true }).textContent).toContain("canon");
    const more = screen.getByRole("button", { name: "3 more" });
    expect(more.getAttribute("aria-expanded")).toBe("false");
    expect(more.closest('[role="listbox"]')).toBeNull();
    // The counts and "paused" are asked again when the list is old.
    expect(h.opts).toEqual({ revalidateAfterMs: 60_000 });
  });

  it("opens the closed row in the list, moves the arrows there, and closes it again", () => {
    mount();
    fireEvent.click(screen.getByRole("button", { name: "4 more" }));
    expect(texts().slice(-4)).toEqual(["old-notes 7", "quiet 7", "resting paused, empty", "uploads 7"]);
    expect(document.activeElement).toBe(field());
    expect(pointed()).toContain("old-notes");
    const more = screen.getByRole("button", { name: "4 more" });
    expect(more.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(more);
    expect(texts()).toHaveLength(ACTIVE.length);
    expect(pointed()).toContain("atlas");
  });

  it("is open at once when there is nothing else to show", () => {
    h.kbs = MANY.map((k) => ({ ...k, newest_doc_at: null }));
    mount();
    expect(texts()).toHaveLength(9);
    expect(screen.queryByRole("button", { name: /more/ })).toBeNull();
  });

  it("a small install has no closed row", () => {
    h.kbs = [doc("notes"), doc("empty-one", { doc_count: 0 }), doc("memory", { kind: "memory" })];
    mount({ current: "notes" });
    expect(screen.getByRole("group").getAttribute("aria-label")).toBe("All");
    expect(texts()).toEqual(["empty-one empty", "notes 7"]);
    expect(screen.queryByRole("button", { name: /more/ })).toBeNull();
  });

  it("typing searches the closed ones too, names that start with the text first", () => {
    mount();
    type("t");
    // Only "contains" here: the order of the menu is kept.
    expect(texts()).toEqual(["atlas 7", "drafts 7", "old-notes 7", "quiet 7", "resting paused, empty"]);
    type("UP");
    expect(texts()).toEqual(["uploads 7"]);
    expect(screen.queryByRole("button", { name: /more/ })).toBeNull();
    type("nothing");
    expect(texts()).toEqual([]);
    expect(screen.getByText("No corpus with this name").getAttribute("role")).toBe("status");
    expect(field().hasAttribute("aria-activedescendant")).toBe(false);
  });

  it("a memory or sessions corpus is found only by name, last, and opens its own page", () => {
    mount();
    expect(texts().join()).not.toContain("memory");
    type("mem");
    expect(screen.getByRole("group").getAttribute("aria-label")).toBe("Not documents");
    expect(texts()).toEqual(["memory-alpha, in Memory"]);
    press("Enter");
    expect(where()).toBe("/memory?scope=project&project=memory-alpha");
    type("session");
    expect(texts()).toEqual(["sessions, in Sessions"]);
    fireEvent.click(screen.getByRole("option"));
    expect(where()).toBe("/sessions");
  });

  it("Enter goes to a corpus of documents when one matches", () => {
    h.kbs = [...MANY, doc("my-memory-notes")];
    mount();
    type("memory");
    expect(texts()).toEqual(["my-memory-notes 7", "memory-alpha, in Memory"]);
    press("Enter");
    expect(where()).toBe("/?view=list&kb=my-memory-notes");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("arrows, Home and End move the row the field points at; it stops at both ends", () => {
    mount();
    expect(document.activeElement).toBe(field());
    expect(pointed()).toContain("atlas");
    press("ArrowUp");
    expect(pointed()).toContain("atlas");
    press("ArrowDown");
    expect(pointed()).toContain("books");
    press("End");
    expect(pointed()).toContain("essays");
    press("ArrowDown");
    expect(pointed()).toContain("essays");
    press("Home");
    expect(pointed()).toContain("atlas");
    expect(document.activeElement).toBe(field());
  });

  it("keeps the keys it uses to itself and passes the others on", () => {
    const seen: string[] = [];
    const listen = (e: Event) => seen.push((e as KeyboardEvent).key);
    document.addEventListener("keydown", listen);
    mount();
    for (const key of ["ArrowDown", "Home", "End", "Enter", "Escape", "Tab"]) press(key);
    document.removeEventListener("keydown", listen);
    expect(seen).toEqual(["Tab"]);
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("a press on a heading leaves the keyboard in the field, one in the field works as usual", () => {
    mount();
    // fireEvent says false when the default (moving the focus) was prevented.
    expect(fireEvent.mouseDown(screen.getByText("Active"))).toBe(false);
    expect(fireEvent.mouseDown(field())).toBe(true);
    cleanup();
    mount({ autoFocus: false });
    expect(fireEvent.mouseDown(screen.getByText("Active"))).toBe(true);
  });

  it("leaves the keyboard alone when it is told to (phone)", () => {
    mount({ autoFocus: false });
    expect(document.activeElement).toBe(document.body);
    fireEvent.click(screen.getByRole("button", { name: "4 more" }));
    expect(document.activeElement).not.toBe(field());
  });

  it("a pick leaves an open document, a list, and the pages that are about no corpus", () => {
    for (const at of ["/a/canon/x.html", "/lists/canon/l1", "/memory", "/sessions/s1?turn=2", "/day", "/slates"]) {
      mount({ at });
      fireEvent.click(screen.getByRole("option", { name: /books/ }));
      expect(where(), at).toBe("/?kb=books");
      cleanup();
    }
  });

  it("on an old link to a memory corpus it says what the corpus holds and where to read it", () => {
    mount({ at: "/?kb=memory-alpha", current: "memory-alpha" });
    const about = screen.getByTestId("kb-picker-about");
    expect(about.textContent).toBe("memory-alpha holds memories. Open Memory");
    expect(screen.queryByRole("option", { selected: true })).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "Open Memory" }));
    expect(where()).toBe("/memory?scope=project&project=memory-alpha");
    cleanup();
    mount({ at: "/a/sessions/s.html", current: "sessions" });
    expect(screen.getByTestId("kb-picker-about").textContent).toBe("sessions holds sessions. Open Sessions");
    expect(screen.getByRole("link", { name: "Open Sessions" }).getAttribute("href")).toBe("/sessions");
  });
});
