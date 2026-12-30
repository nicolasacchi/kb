// @vitest-environment jsdom
// The palette as a layer: the page behind it is out of reach, the row the arrows walk to is brought into sight and
// named to assistive tech, and closing gives the keyboard back to what opened it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, createEvent } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { useState } from "react";
import Cmdk from "./Cmdk";
import { fetchSessions } from "../api/sessions";

const search = vi.hoisted(() => ({
  state: { hits: [] as unknown[], ms: 0, embedMs: 0, cacheHit: false, loading: false, error: null as string | null },
}));
const doors = vi.hoisted(() => ({ dispatch: false, guests: false }));
vi.mock("../hooks/useSearch", () => ({ useSearch: () => search.state }));
vi.mock("../hooks/useDocumentKb", () => ({ useNavKb: () => "docs" }));
vi.mock("../hooks/useKbs", () => ({
  useKbs: () => ({
    data: [
      { name: "docs", kind: "documents" },
      { name: "memory-yak", kind: "memory", memory_scope: "project" },
      { name: "yak-notes", kind: "documents" },
    ],
  }),
}));
vi.mock("../hooks/useCodeUrlForKb", () => ({ useCodeUrlForKb: () => null }));
vi.mock("../hooks/useNavState", () => ({ useNavItems: () => [] }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ guest: { enabled: doors.guests } }) }));
vi.mock("../hooks/useDispatch", () => ({ useDispatchEnabled: () => doors.dispatch }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("../api/client", () => ({
  fetchKbs: vi.fn(async () => []),
  fetchRecall: vi.fn(async () => ({ hits: [] })),
  lookupArtifact: vi.fn(async () => ({})),
}));
vi.mock("../api/notes", () => ({ fetchNotesAll: vi.fn(async () => ({ notes: [] })) }));
vi.mock("../api/sessions", () => ({ fetchSessions: vi.fn(async () => []) }));
vi.mock("../api/history", () => ({ fetchHistory: vi.fn(async () => []), recordSearch: vi.fn() }));

function App({ at = "/" }: { at?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <MemoryRouter initialEntries={[at]}>
      <div className="app">
        <header>
          <button onClick={() => setOpen(true)}>open search</button>
        </header>
        <main data-testid="page" />
        {open && <Cmdk kb="docs" onClose={() => setOpen(false)} />}
        <div className="kb-toasts" data-testid="toasts" />
      </div>
    </MemoryRouter>
  );
}
const input = () => screen.getByRole("textbox", { name: "search query" });
const openIt = () => {
  const opener = screen.getByText("open search");
  opener.focus();
  fireEvent.click(opener);
  return opener;
};
const pointed = () => document.getElementById(input().getAttribute("aria-activedescendant")!)!;

const seen: Element[] = [];
beforeEach(() => {
  seen.length = 0;
  search.state = { ...search.state, hits: [], error: null };
  Element.prototype.scrollIntoView = function (this: Element) {
    seen.push(this);
  };
});
afterEach(() => {
  cleanup();
  delete (Element.prototype as Partial<Element>).scrollIntoView;
});

describe("the command palette as a layer", () => {
  it("makes the page behind it inert, not the toasts, and undoes it on Escape with the focus back on the opener", () => {
    render(<App />);
    const opener = openIt();
    expect(document.activeElement).toBe(input());
    expect(screen.getByTestId("page").hasAttribute("inert")).toBe(true);
    expect(opener.closest("header")!.hasAttribute("inert")).toBe(true);
    expect(screen.getByTestId("toasts").hasAttribute("inert")).toBe(false);
    fireEvent.keyDown(input(), { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.querySelector("[inert]")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("points the input at the row the arrows are on, and brings it into sight", () => {
    render(<App />);
    openIt();
    const rows = screen.getAllByRole("option");
    expect(pointed()).toBe(rows[0]);
    fireEvent.keyDown(input(), { key: "ArrowDown" });
    fireEvent.keyDown(input(), { key: "ArrowDown" });
    expect(pointed()).toBe(rows[2]);
    expect(rows[2].getAttribute("aria-selected")).toBe("true");
    expect(seen.at(-1)).toBe(rows[2]);
  });

  it("the pointer takes the row it moves over", () => {
    render(<App />);
    openIt();
    const rows = screen.getAllByRole("option");
    // A list that scrolls under a pointer at rest sends a move without a distance.
    fireEvent.mouseMove(rows[3]);
    expect(pointed()).not.toBe(rows[3]);
    const move = createEvent.mouseMove(rows[3]);
    Object.defineProperty(move, "movementY", { value: 4 });
    fireEvent(rows[3], move);
    expect(pointed()).toBe(rows[3]);
  });

  it("offers 'add to a reading list' only over an open artifact", () => {
    const r = render(<App />);
    openIt();
    expect(screen.queryByRole("option", { name: /reading list…/ })).toBeNull();
    r.unmount();
    render(<App at="/a/docs/plan.html" />);
    openIt();
    expect(screen.getByRole("option", { name: /reading list…/ })).toBeTruthy();
  });

  describe("a corpus row", () => {
    const Where = () => <output data-testid="where">{useLocation().pathname + useLocation().search}</output>;
    const type = (text: string, at = "/?kb=docs&view=list") => {
      render(
        <MemoryRouter initialEntries={[at]}>
          <Cmdk kb="docs" onClose={() => {}} />
          <Where />
        </MemoryRouter>,
      );
      fireEvent.change(input(), { target: { value: text } });
    };
    const jumps = () => screen.queryAllByRole("option", { name: /^Go to corpus/ }).map((o) => o.textContent!.trim());

    it("is offered for the start of a name, from two letters on, and only for documents", () => {
      type("ya");
      expect(jumps()).toEqual(["Go to corpus yak-notes"]);
      for (const text of ["y", "notes", "memory-y", ""]) {
        fireEvent.change(input(), { target: { value: text } });
        expect(jumps(), text).toEqual([]);
      }
    });

    it("comes before the hits, and Enter opens it: only the corpus of the page changes", () => {
      search.state = { ...search.state, hits: [{ id: "h1", title: "a hit", source_relative: "a.html" }] };
      type("YAK");
      const rows = screen.getAllByRole("option");
      expect(rows.map((r) => r.textContent!.trim())).toEqual(["Go to corpus yak-notes", expect.stringContaining("a hit")]);
      expect(pointed()).toBe(rows[0]);
      fireEvent.keyDown(input(), { key: "ArrowDown" });
      expect(pointed()).toBe(rows[1]);
      fireEvent.keyDown(input(), { key: "ArrowUp" });
      fireEvent.keyDown(input(), { key: "Enter" });
      expect(screen.getByTestId("where").textContent).toBe("/?kb=yak-notes&view=list");
    });

    it("a click from an open document goes to the corpus's Library", () => {
      type("yak", "/a/docs/plan.html");
      fireEvent.click(screen.getByRole("option", { name: "Go to corpus yak-notes" }));
      expect(screen.getByTestId("where").textContent).toBe("/?kb=yak-notes");
    });
  });

  it("a corpus row never stays on a page that shows no corpus; a search keeps its words", () => {
    const Where = () => <output data-testid="where">{useLocation().pathname + useLocation().search}</output>;
    for (const [at, to] of [
      ["/terminals?term=t1", "/?kb=yak-notes"],
      ["/settings", "/?kb=yak-notes"],
      ["/search?q=tea&kb=docs", "/search?q=tea&kb=yak-notes"],
    ]) {
      render(
        <MemoryRouter initialEntries={[at]}>
          <Cmdk kb="docs" onClose={() => {}} />
          <Where />
        </MemoryRouter>,
      );
      fireEvent.change(input(), { target: { value: "yak" } });
      fireEvent.click(screen.getByRole("option", { name: "Go to corpus yak-notes" }));
      expect(screen.getByTestId("where").textContent, at).toBe(to);
      cleanup();
    }
  });

  describe("a session row", () => {
    const Where = () => <output data-testid="where">{useLocation().pathname + useLocation().search}</output>;
    const openSession = async () => {
      vi.mocked(fetchSessions).mockResolvedValueOnce([
        { session_id: "s 1", title: "zebra crossing", message_count: 3, memory_count: 0 },
      ] as never);
      render(
        <MemoryRouter>
          <Cmdk kb="docs" onClose={() => {}} />
          <Where />
        </MemoryRouter>,
      );
      fireEvent.change(input(), { target: { value: "zebra" } });
      return screen.findByRole("option", { name: /zebra crossing/ });
    };

    it("opens the session itself on a click", async () => {
      fireEvent.click(await openSession());
      expect(screen.getByTestId("where").textContent).toBe("/sessions/s%201");
    });

    it("opens the session itself on Enter", async () => {
      await openSession();
      fireEvent.keyDown(input(), { key: "Enter" });
      expect(screen.getByTestId("where").textContent).toBe("/sessions/s%201");
    });
  });

  // ELSEWHERE - the boards are found by their old word too; the other two only while that part is on.
  it("goes to the boards, and to Dispatch and Guests only when they are on", () => {
    const find = (q: string) => {
      fireEvent.change(input(), { target: { value: q } });
      return document.querySelector(".cmdk")!.textContent!;
    };
    render(<App />);
    openIt();
    for (const word of ["board", "slate", "slates"]) {
      expect(find(word)).toContain("Boards: what the sessions of a project wrote");
    }
    expect(find("dispatch")).not.toContain("Dispatch: who told which session what");
    expect(find("guests")).not.toContain("Guests: who holds a key");
    cleanup();
    doors.dispatch = true;
    doors.guests = true;
    render(<App />);
    openIt();
    expect(find("dispatch")).toContain("Dispatch: who told which session what");
    expect(find("guests")).toContain("Guests: who holds a key");
    doors.dispatch = false;
    doors.guests = false;
  });

  it("a search the kb cannot run offers the one it can", () => {
    search.state = { ...search.state, error: "kb 'docs' has no embedding_model configured" };
    render(<App />);
    openIt();
    fireEvent.click(screen.getByRole("button", { name: "Use keyword search" }));
    expect(screen.getByRole("button", { name: /mode: keyword/ })).toBeTruthy();
    expect(document.activeElement).toBe(input());
  });
});
