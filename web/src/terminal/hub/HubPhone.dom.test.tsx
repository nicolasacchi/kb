// @vitest-environment jsdom
//
// PHUIHUB — the Terminals hub on a phone, through the real page with mocked data
// hooks and a phone matchMedia. The desktop page is pinned by terminalsPage.dom.test.tsx
// (no matchMedia there, so it stays on the desktop branch).
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import { setTermsLimit } from "../../api/terms";
import { wayBack } from "../../lib/foundPlace";
import { forgetSearch } from "./HubSearch";

const m = vi.hoisted(() => ({
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
}));
const confirmMock = vi.hoisted(() =>
  vi.fn<(o: { title: string; body: unknown; confirmLabel?: string; expectedToken?: string }) => Promise<boolean>>(
    async () => false,
  ),
);
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
// Other units' seams the rows call: the hover preview, the panel warm-up, the ticket pre-mint.
const peekOpts = vi.hoisted(() => [] as { id: string | null; disabled?: boolean }[]);
vi.mock("../peek", () => ({
  usePeekTrigger: (id: string | null, opts?: { disabled?: boolean }) => {
    peekOpts.push({ id, disabled: opts?.disabled });
    return { onPointerEnter: () => {}, onPointerLeave: () => {}, onFocus: () => {}, onBlur: () => {} };
  },
}));
vi.mock("../prefetchPanel", () => ({ prefetchTerminalPanel: () => {} }));
vi.mock("../ticketStash", () => ({ premintTicket: () => {} }));

import TerminalsPageRoute from "../../routes/terminalsPage";
import { __resetMarks, setMarks } from "../notify/attention";
import { loadPrefs, togglePin } from "./termPrefs";

const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: `/w/${id}`,
  started_unix: 100,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});

function Where() {
  const l = useLocation();
  return <div data-testid="where">{l.pathname + l.search}</div>;
}

/** The page of a found conversation, as far as its two ways back go. */
function Conversation() {
  const navigate = useNavigate();
  const back = wayBack(useLocation().state);
  return (
    <>
      <button type="button" onClick={() => navigate(back?.to ?? "/none", { state: back?.state })}>
        the arrow back
      </button>
      <button type="button" onClick={() => navigate(-1)}>
        back of the browser
      </button>
    </>
  );
}

function mount(url = "/terminals") {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[url]}>
        <Routes>
          <Route
            path="/terminals"
            element={
              <>
                <TerminalsPageRoute />
                <Where />
              </>
            }
          />
          <Route path="/terminals/:id" element={<Where />} />
          <Route path="/sessions/:sid" element={<Conversation />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

type Call = { method: string; url: string };
let calls: Call[];
const kills = () => calls.filter((c) => c.method === "POST" && c.url.endsWith("/kill"));
const phone = (on = true) =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: on,
    media: q,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
  }));

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});

beforeEach(() => {
  localStorage.clear();
  peekOpts.length = 0;
  calls = [];
  forgetSearch();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(false);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const method = init?.method ?? "GET";
      calls.push({ method, url: String(input) });
      const ok = (b: unknown) =>
        new Response(JSON.stringify(b), { status: 200, headers: { "Content-Type": "application/json" } });
      if (method === "POST") return ok({ id: "t9", exit_code: 0 });
      if (String(input).startsWith("/api/sessions")) return ok({ sessions: [] });
      return ok({ terms: [] });
    }),
  );
  m.terms = {
    isLoading: false,
    isError: false,
    terms: [
      term("a1", { cwd: "/w/alpha", blocked: true }),
      term("b2", { cwd: "/w/beta", harness: "omp", state: "working" }),
      term("c3", { cwd: "/w/gamma", pane_dead: true }),
    ],
  };
  phone();
});
afterEach(async () => {
  cleanup();
  vi.unstubAllGlobals();
  __resetMarks();
  setTermsLimit(null);
  // Let a left-open sheet's history pop land before the next test (see HubRowActions.dom).
  await new Promise((r) => setTimeout(r, 10));
});

const rowOf = (id: string) => document.querySelector(`[data-testid="hub-item"][data-term="${id}"]`) as HTMLElement;

describe("hub header (phone)", () => {
  it("a title, a labelled Upload and a labelled More, no needs text, no limit text", () => {
    setTermsLimit({ max: 8, live: 2 });
    mount();
    expect(screen.getByRole("heading", { name: "Terminals" })).toBeTruthy();
    const head = document.querySelector(".kb-hub__head") as HTMLElement;
    expect(head.className).toContain("kb-hub__head--phone");
    expect(within(head).getByRole("button", { name: "Upload a file" })).toBeTruthy();
    expect(within(head).getByRole("button", { name: "More" })).toBeTruthy();
    expect(screen.queryByTestId("hub-needs-count")).toBeNull();
    expect(screen.queryByTestId("hub-limit")).toBeNull();
    expect(screen.queryByTestId("hub-prefs-note")).toBeNull();
    expect(screen.queryByTestId("hub-end-all")).toBeNull();
  });

  it("the search opens from an icon in the header, with the focus in its field, and closes again", () => {
    mount();
    const toggle = screen.getByRole("button", { name: "Search terminals and past conversations" });
    expect(screen.queryByTestId("hub-search")).toBeNull();
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(screen.getByTestId("hub-search-input"));
    fireEvent.click(toggle);
    expect(screen.queryByTestId("hub-search")).toBeNull();
    // With no terminal there is still the past; without a list there is no search.
    cleanup();
    m.terms = { terms: [], isLoading: false, isError: false };
    mount();
    expect(screen.getByTestId("hub-search-toggle")).toBeTruthy();
    cleanup();
    m.terms = { terms: [], isLoading: true, isError: false };
    mount();
    expect(screen.queryByTestId("hub-search-toggle")).toBeNull();
  });

  it.each(["the arrow back", "back of the browser"])("has the search open with what it found after %s, without the keyboard, until it is closed", async (way) => {
    const other = vi.mocked(fetch).getMockImplementation()!;
    const line = { turn: "t-0a1b2c3d4e5f", role: "user", text: "a needle" };
    const past = {
      schema: "kb-term-search-past/1",
      sessions: [{ session_id: "s1", kb: "mem", title: "Old work", project: null, harness: "omp", ended_unix: 1, open_term: null, lines: [line] }],
      more: false,
      partial: false,
    };
    vi.mocked(fetch).mockImplementation(async (input, init) => {
      const url = String(input);
      if (url === "/api/terms/search") return new Response(JSON.stringify({ terms: [], searched: 3, skipped: 0 }));
      return url === "/api/terms/search/past" ? new Response(JSON.stringify(past)) : other(input, init);
    });
    mount();
    fireEvent.click(screen.getByTestId("hub-search-toggle"));
    fireEvent.change(screen.getByTestId("hub-search-input"), { target: { value: "needle" } });
    fireEvent.submit(screen.getByRole("search"));
    fireEvent.click(await screen.findByTestId("hub-past-line"));
    fireEvent.click(screen.getByRole("button", { name: way }));
    expect(screen.getByTestId("hub-past-line").textContent).toContain("a needle");
    expect(document.activeElement).not.toBe(screen.getByTestId("hub-search-input"));
    // Closed by hand it stays closed.
    fireEvent.click(screen.getByTestId("hub-search-toggle"));
    cleanup();
    mount();
    expect(screen.queryByTestId("hub-search")).toBeNull();
  });

  it("Upload is an icon button wired to the same file input as before", () => {
    mount();
    expect(screen.getByTestId("upload-entry-btn").querySelector("svg")).not.toBeNull();
    expect(screen.getByTestId("upload-entry-input")).toBeTruthy();
  });

  it("the More sheet is headed N of M terminals, warns at the cap, and holds End all live (N)", () => {
    setTermsLimit({ max: 2, live: 2 });
    mount();
    fireEvent.click(screen.getByTestId("hub-menu"));
    const head = screen.getByTestId("hub-menu-head");
    expect(head.textContent).toBe("2 of 2 terminals");
    expect(head.className).toContain("is-warn");
    const end = screen.getByTestId("hub-end-all");
    expect(end.textContent).toBe("End all live (2)");
    expect(end.querySelector("svg")).not.toBeNull();
    // Clear ended is not in this menu.
    expect(within(screen.getByTestId("hub-menu-sheet")).queryByText(/Clear ended/)).toBeNull();
  });

  it("has the boards (ELSEWHERE)", () => {
    mount();
    fireEvent.click(screen.getByTestId("hub-menu"));
    expect(within(screen.getByTestId("hub-menu-sheet")).getByTestId("hub-boards").textContent).toBe("All boards");
  });

  it("below the cap the heading is quiet", () => {
    setTermsLimit({ max: 8, live: 2 });
    mount();
    fireEvent.click(screen.getByTestId("hub-menu"));
    expect(screen.getByTestId("hub-menu-head").className).not.toContain("is-warn");
  });

  it("End all live from the sheet closes it and asks for the typed END with the live count", async () => {
    confirmMock.mockResolvedValue(true);
    mount();
    fireEvent.click(screen.getByTestId("hub-menu"));
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await waitFor(() => expect(kills()).toHaveLength(2));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "End 2 terminals", expectedToken: "END" });
    expect(kills().map((c) => c.url).sort()).toEqual(["/api/terms/a1/kill", "/api/terms/b2/kill"]);
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("declining the END confirm kills nothing", async () => {
    mount();
    fireEvent.click(screen.getByTestId("hub-menu"));
    fireEvent.click(screen.getByTestId("hub-end-all"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(kills()).toEqual([]);
  });
});

describe("filters (phone)", () => {
  it("the Needs pill is the first control, a toggle with a count, and there is no second Needs chip", () => {
    mount();
    const nav = screen.getByRole("navigation", { name: "Filter terminals" });
    const first = nav.firstElementChild as HTMLElement;
    expect(first.getAttribute("data-testid")).toBe("hub-needs-filter");
    expect(first.getAttribute("aria-pressed")).toBe("false");
    expect(first.getAttribute("aria-label")).toBe("Needs you, 1");
    expect(first.querySelector("svg")).not.toBeNull();
    expect(within(nav).queryByText("Needs you")).toBeNull();
    expect(within(nav).getAllByTestId("hub-chip").every((c) => c.textContent !== "Needs you")).toBe(true);
  });

  it("pressing it filters to terminals that need you and reads as pressed", () => {
    mount();
    fireEvent.click(screen.getByTestId("hub-needs-filter"));
    expect(screen.getByTestId("where").textContent).toContain("needs=1");
    expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-pressed")).toBe("true");
    expect(screen.getAllByTestId("hub-row").map((r) => r.getAttribute("data-term"))).toEqual(["a1"]);
  });

  it("project chips lead with a folder icon, harness chips are text only, kinds are divided", () => {
    mount();
    const chips = screen.getAllByTestId("hub-chip");
    const alpha = chips.find((c) => c.textContent === "alpha")!;
    expect(alpha.querySelector("svg")).not.toBeNull();
    const omp = chips.find((c) => c.textContent === "omp")!;
    expect(omp.querySelector("svg")).toBeNull();
    expect(document.querySelectorAll(".kb-hub__sep").length).toBe(2);
  });
});

describe("rows (phone)", () => {
  it("each project is its own group; a project with only completed terminals comes last", () => {
    mount();
    expect(screen.getAllByTestId("hub-group").map((g) => g.getAttribute("data-project"))).toEqual(["alpha", "beta", "gamma"]);
    expect(rowOf("a1").closest('[data-testid="hub-group"]')!.getAttribute("data-project")).toBe("alpha");
    expect(rowOf("c3").closest('[data-testid="hub-group-ended"]')).not.toBeNull();
  });

  it("no tier badge; every row spells its state in a badge, and its accessible name carries state and headline", () => {
    mount();
    expect(document.querySelector(".kb-hub__tier")).toBeNull();
    const word = (id: string) => within(rowOf(id)).getByTestId("run-badge").querySelector(".kb-runbadge__word")?.textContent;
    expect(word("a1")).toBe("needs you");
    expect(word("b2")).toBe("working");
    expect(word("c3")).toBe("ended");
    // The link is named by its content (no aria-label): the name, the harness, the state, the headline.
    const spoken = (id: string): string => {
      let name = "";
      within(rowOf(id)).getByRole("link", {
        name: (n) => {
          name = n;
          return true;
        },
      });
      return name;
    };
    for (const id of ["a1", "b2", "c3"]) expect(within(rowOf(id)).getByTestId("hub-row").hasAttribute("aria-label"), id).toBe(false);
    expect(spoken("a1")).toMatch(/claude.*needs you.*Waiting for you$/);
    expect(spoken("b2")).toMatch(/omp.*working.*Working$/);
    expect(spoken("c3")).toMatch(/claude.*ended.*Ended$/);
  });

  it("the compact row is two lines: the name, then state and headline; no facts line and no hover preview", () => {
    mount();
    for (const id of ["a1", "b2", "c3"]) {
      const link = within(rowOf(id)).getByTestId("hub-row");
      expect(Array.from(link.children).map((c) => c.className), id).toEqual(["kb-hub__nameline", "kb-hub__line2"]);
      expect(within(link).queryByTestId("hub-facts"), id).toBeNull();
    }
    expect(within(rowOf("b2")).getByTestId("hub-headline").textContent).toBe("Working");
    expect(peekOpts.length).toBeGreaterThan(0);
    expect(peekOpts.every((o) => o.disabled === true)).toBe(true);
  });

  it("the badge's StateMark is hidden from assistive tech (the word beside it says the state)", () => {
    mount();
    for (const id of ["a1", "b2", "c3"]) {
      const mark = rowOf(id).querySelector(".kb-runbadge .kb-statemark") as HTMLElement;
      expect(mark.getAttribute("aria-hidden")).toBe("true");
    }
    expect(rowOf("a1").querySelector(".kb-statemark")!.getAttribute("data-state")).toBe("needs");
    expect(rowOf("b2").querySelector(".kb-statemark")!.getAttribute("data-state")).toBe("working");
    expect(rowOf("c3").querySelector(".kb-statemark")!.getAttribute("data-state")).toBe("ended");
    // The card's edge follows the same state.
    expect(rowOf("a1").getAttribute("data-run")).toBe("needs");
    expect(rowOf("b2").getAttribute("data-run")).toBe("working");
    expect(rowOf("c3").getAttribute("data-run")).toBe("ended");
  });

  it("a pinned row shows a 12 px pin by its name", () => {
    togglePin("b2");
    mount();
    const pin = rowOf("b2").querySelector(".kb-hub__nameline .kb-hub__pinmark") as SVGElement;
    expect(pin.getAttribute("width")).toBe("12");
    expect(rowOf("a1").querySelector(".kb-hub__pinmark")).toBeNull();
  });

  it("attention marks are icons that name themselves; desktop text marks are not rendered", () => {
    act(() => setMarks({ a1: { asks: true, finishedUnseen: false }, b2: { asks: false, finishedUnseen: true } }));
    mount();
    expect(rowOf("a1").querySelector(".kb-attmark--asks")).not.toBeNull();
    expect(rowOf("b2").querySelector(".kb-attmark--finished")).not.toBeNull();
    expect(rowOf("a1").textContent).not.toContain("? asks");
  });

  it("the link and the More cell are siblings: the link does not contain the actions", () => {
    mount();
    const item = rowOf("b2");
    const link = item.querySelector('[data-testid="hub-row"]')!;
    const more = item.querySelector('[data-testid="hub-actions-menu"]')!;
    expect(link.contains(more)).toBe(false);
    expect(more.getAttribute("aria-label")).toMatch(/^Actions for \S/);
    expect(item.querySelectorAll('[data-testid="hub-actions"] button')).toHaveLength(1);
  });

  it("the row More opens the sheet with its verbs; Pin works and closes it", async () => {
    mount();
    fireEvent.click(within(rowOf("c3")).getByTestId("hub-actions-menu"));
    const sheet = screen.getByTestId("hub-row-sheet");
    for (const id of ["hub-act-review", "hub-pin", "hub-act-rename", "hub-act-duplicate", "hub-act-restart", "hub-act-copy", "kb-term-end"]) {
      expect(within(sheet).getByTestId(id).querySelector("svg"), id).not.toBeNull();
    }
    expect(within(sheet).getByTestId("kb-term-end").textContent).toBe("Remove");
    fireEvent.click(within(sheet).getByTestId("hub-pin"));
    expect(loadPrefs().pins.has("c3")).toBe(true);
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("End from a row sheet asks, then kills once", async () => {
    confirmMock.mockResolvedValue(true);
    mount();
    fireEvent.click(within(rowOf("b2")).getByTestId("hub-actions-menu"));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(kills()[0].url).toBe("/api/terms/b2/kill");
  });
});

describe("Completed group (phone)", () => {
  it("a rotating chevron icon in the project's summary; Clear ended is one labelled trash button under the groups", () => {
    mount();
    const ended = screen.getByTestId("hub-group-ended") as HTMLDetailsElement;
    expect(ended.closest('[data-testid="hub-group"]')!.getAttribute("data-project")).toBe("gamma");
    expect(ended.querySelector("summary .kb-hub__chev")).not.toBeNull();
    expect(ended.querySelector("summary")!.textContent).toBe("Ended (1)");
    // gamma has nothing running: its completed terminal shows at once.
    expect(ended.open).toBe(true);
    const clear = screen.getByRole("button", { name: "Clear ended" });
    expect(clear.getAttribute("data-testid")).toBe("hub-clear-ended");
    expect(clear.querySelector("svg")).not.toBeNull();
    // Outside every group and its <summary> (a button inside a summary is invalid nesting).
    expect(clear.closest('[data-testid="hub-group"]')).toBeNull();
    expect(screen.getAllByTestId("hub-clear-ended")).toHaveLength(1);
  });

  it("Clear ended still confirms and removes the ended terminals", async () => {
    confirmMock.mockResolvedValue(true);
    mount();
    fireEvent.click(screen.getByTestId("hub-clear-ended"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(kills()[0].url).toBe("/api/terms/c3/kill");
    expect(confirmMock.mock.calls[0][0].title).toBe("Remove 1 ended terminal");
  });
});

describe("New session (phone)", () => {
  it("is a floating button keeping its test id and accessible name; extended while the list is short", () => {
    mount();
    const fab = screen.getByTestId("hub-new");
    expect(fab.className).toContain("kb-hub__fab");
    expect(fab.getAttribute("aria-label")).toBe("New session");
    expect(fab.className).toContain("kb-hub__fab--extended");
    expect(fab.textContent).toBe("New session");
    expect(screen.getAllByTestId("hub-new")).toHaveLength(1);
    // The header carries no New session button on a phone.
    expect(document.querySelector(".kb-hub__head")!.querySelector('[data-testid="hub-new"]')).toBeNull();
  });

  it("reads the saved launches with the page, before the launch sheet opens", async () => {
    mount();
    expect(document.querySelector("#kb-launch-sheet")).toBeNull();
    await waitFor(() => expect(calls.map((c) => c.url)).toContain("/api/term-launches"));
  });

  it("collapses to the icon once the list has more than three rows", () => {
    m.terms.terms = ["a", "b", "c", "d"].map((id) => term(id, { cwd: `/w/${id}` }));
    mount();
    const fab = screen.getByTestId("hub-new");
    expect(fab.className).not.toContain("kb-hub__fab--extended");
    expect(fab.textContent).toBe("");
    expect(fab.getAttribute("aria-label")).toBe("New session");
  });

  it("the empty list gets an inline New session button too, and both open the launch sheet", () => {
    m.terms.terms = [];
    mount();
    const inline = screen.getByTestId("hub-empty-new");
    expect(inline.querySelector("svg")).not.toBeNull();
    fireEvent.click(inline);
    expect(document.querySelector("#kb-launch-sheet")).not.toBeNull();
    cleanup();
    mount();
    fireEvent.click(screen.getByTestId("hub-new"));
    expect(document.querySelector("#kb-launch-sheet")).not.toBeNull();
  });

  it("hides while the launch sheet, a row sheet, the hub menu or a rename input is open", async () => {
    mount();
    const hidden = () => screen.getByTestId("hub-new").hasAttribute("hidden");
    expect(hidden()).toBe(false);
    fireEvent.click(screen.getByTestId("hub-menu"));
    expect(hidden()).toBe(true);
    fireEvent.keyDown(document.querySelector("[data-kb-sheet]") as HTMLElement, { key: "Escape" });
    await waitFor(() => expect(hidden()).toBe(false));

    fireEvent.click(within(rowOf("b2")).getByTestId("hub-actions-menu"));
    expect(hidden()).toBe(true);
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    await screen.findByTestId("hub-rename-input");
    expect(hidden()).toBe(true);
    fireEvent.keyDown(screen.getByTestId("hub-rename-input"), { key: "Escape" });
    await waitFor(() => expect(hidden()).toBe(false));

    fireEvent.click(screen.getByTestId("hub-new"));
    expect(hidden()).toBe(true);
    fireEvent.click(screen.getByTestId("launch-close"));
    await waitFor(() => expect(hidden()).toBe(false));
  });

  it("is present while loading and on an error", () => {
    m.terms = { terms: [], isLoading: true, isError: false };
    mount();
    expect(screen.getByTestId("hub-new")).toBeTruthy();
    cleanup();
    m.terms = { terms: [], isLoading: false, isError: true };
    mount();
    expect(screen.getByTestId("hub-new")).toBeTruthy();
  });
});

// PHUIPOL2: the phone filter row's dividers. A project chip exists for every row (an empty cwd reads "/"), so
// "harness chips without project chips" cannot be built from real rows; the page's two conditions are pinned
// at their reachable corners instead.
describe("filter row dividers (phone)", () => {
  const seps = () => document.querySelectorAll(".kb-hub__sep").length;
  const chipTexts = () => screen.getAllByTestId("hub-chip").map((c) => c.textContent);

  it("projects and launch harnesses: a divider after Needs you and one between the groups; harness chips carry no icon", () => {
    mount();
    expect(seps()).toBe(2);
    const harness = screen.getAllByTestId("hub-chip").find((c) => c.textContent === "omp")!;
    expect(harness.querySelector("svg")).toBeNull();
    const project = screen.getAllByTestId("hub-chip").find((c) => c.textContent === "alpha")!;
    expect(project.querySelector("svg")).not.toBeNull();
  });

  it("an empty cwd still yields a project chip, so harness chips never stand without project chips", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a1", { cwd: "" }), term("b2", { cwd: "", harness: "omp" })] };
    mount();
    expect(chipTexts()).toContain("/");
    expect(chipTexts()).toContain("omp");
    expect(seps()).toBe(2);
  });

  it("projects but no launch harness chip (an unlaunchable harness): exactly one divider, none between the groups", () => {
    m.terms = { isLoading: false, isError: false, terms: [term("a1", { cwd: "/w/alpha", harness: "zsh-plain" })] };
    mount();
    expect(chipTexts()).toContain("alpha");
    expect(chipTexts()).not.toContain("zsh-plain");
    expect(seps()).toBe(1);
  });

  it("no terminals: only the Needs you pill, no divider at all", () => {
    m.terms = { isLoading: false, isError: false, terms: [] };
    mount();
    expect(seps()).toBe(0);
  });
});

describe("desktop keeps its own layout", () => {
  // DK-HUB replaced the desktop tier badge and the "N need you" text with a StateMark and ONE pressed
  // Needs pill; everything else below is unchanged, and none of the phone-only pieces leak in.
  it("without a phone match: StateMark rows, the one Needs pill, in-flow End all, note, header New session", () => {
    phone(false);
    mount();
    expect(document.querySelector(".kb-hub__tier")).toBeNull();
    expect(document.querySelector('[data-testid="hub-row"] .kb-runbadge .kb-statemark')).not.toBeNull();
    expect(document.querySelectorAll('[data-testid="hub-facts"]')).toHaveLength(3);
    expect(screen.queryByTestId("hub-needs-count")).toBeNull();
    expect(screen.getByTestId("hub-needs-filter").getAttribute("aria-label")).toBe("Needs you, 1");
    expect(screen.getByTestId("hub-end-all").textContent).toBe("End all live");
    expect(screen.getByTestId("hub-prefs-note")).toBeTruthy();
    expect(document.querySelector(".kb-hub__head")!.querySelector('[data-testid="hub-new"]')).not.toBeNull();
    expect(screen.getByTestId("hub-new").className).toBe("kb-hub__new");
    expect(screen.getByTestId("hub-clear-ended").textContent).toBe("Clear ended");
    expect(document.querySelector(".kb-hub__item--phone")).toBeNull();
    expect(screen.getAllByTestId("hub-pin").length).toBe(3);
  });
});
