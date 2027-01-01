// @vitest-environment jsdom
//
// HUBACT — a hub row's actions, through the real component with a recording
// fetch. The kill and launch routes are real server-side; here they are stubs.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import { toast } from "../../lib/toast";

const confirmMock = vi.hoisted(() =>
  vi.fn<(o: { title: string; body: unknown; confirmLabel?: string }) => Promise<boolean>>(async () => true),
);
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));

import { acquireEngine, clearPool, releaseEngine } from "../enginePool";
import { fakeEngine } from "../enginePool.testkit";
import { clearDrafts, useDraft } from "../drafts";
import { pressOf } from "../focusIntent";
import { LiveTerminal, tap } from "../focusTestKit";
import { publishSplit } from "../split/splitPage";
import { HubRowActions } from "./HubRowActions";
import { useHubRowActions, type HubRowController } from "./useHubActions";
import { joinHub, type HubRow } from "./termHub";
import { loadPrefs, setLabel, togglePin } from "./termPrefs";
import { resetTermStylesForTest, setTerminalKind } from "../termStyles";
import { beginLookRead, publishLooks, resetToldLookForTest } from "../toldLook";

const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/alpha",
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
const rowOf = (t: TermRow): HubRow => joinHub([t], [], loadPrefs())[0];

type Call = { method: string; url: string; body: unknown };
let calls: Call[];
let launchReply: () => Promise<Response>;
let killStatus: number;
let patchStatus: number;
const posts = () => calls.filter((c) => c.method === "POST");
const launches = () => posts().filter((c) => c.url === "/api/terms");
// The path, not the query: a stale row's reap-only kill is `/kill?only=stale` (BPH-A4).
const kills = () => posts().filter((c) => c.url.split("?")[0].endsWith("/kill"));
const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

function Where() {
  const l = useLocation();
  return (
    <>
      <div data-testid="where">{l.pathname}</div>
      <div data-testid="where-search">{l.search}</div>
      <div data-testid="where-state">{JSON.stringify(l.state)}</div>
    </>
  );
}

function mount(r: HubRow, onPrefs: () => void = () => {}, client = new QueryClient()) {
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={["/terminals"]}>
        <Routes>
          <Route path="/terminals" element={<><HubRowActions row={r} onPrefs={onPrefs} /><Where /></>} />
          <Route path="/terminals/:id" element={<Where />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

// DK-HUB: no hover-only reveal. The three controls are in the DOM at rest, with no class that
// hides them, no hidden/aria-hidden/inert and no opacity from a hover or focus-within scope.
describe("at rest (DK-HUB)", () => {
  it("Pin, End and More render at rest with their test ids and no reveal class", () => {
    mount(rowOf(term("t1")));
    for (const id of ["hub-pin", "kb-term-end", "hub-actions-menu"]) {
      const el = screen.getByTestId(id);
      expect(el.hasAttribute("hidden")).toBe(false);
      expect(el.getAttribute("aria-hidden")).toBeNull();
      expect(el.className).not.toMatch(/hover|reveal|is-hidden|focus-within/);
    }
    const root = screen.getByTestId("hub-actions");
    expect(root.className).toBe("kb-hubact");
    expect(screen.getByTestId("kb-term-end").textContent).toBe("End");
  });

  it("an ended row shows Remove at rest", () => {
    mount(rowOf(term("t2", { pane_dead: true })));
    expect(screen.getByTestId("kb-term-end").textContent).toBe("Remove");
  });

  it("a row that is only not answering shows Remove (reap-only), in the word and in the accessible name (BPH-A4)", () => {
    const r = rowOf(term("t3", { stale: true }));
    mount(r);
    const end = screen.getByTestId("kb-term-end");
    expect(end.textContent).toBe("Remove");
    expect(end.getAttribute("aria-label")).toBe(`Remove ${r.title}`);
  });
});

describe("a terminal that is not answering may be alive", () => {
  const SENTENCE = "This terminal is not answering.";

  it("Remove asks with that truth, then reaps once (reap-only, BPH-A4)", async () => {
    mount(rowOf(term("s1", { stale: true })));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Remove terminal", confirmLabel: "Remove" });
    expect(String(confirmMock.mock.calls[0][0].body).startsWith(SENTENCE)).toBe(true);
    expect(kills()[0].url).toBe("/api/terms/s1/kill?only=stale");
  });

  it("Restart asks with the same truth BEFORE anything is launched, then resumes and kills the old one", async () => {
    let answer: (v: boolean) => void = () => {};
    confirmMock.mockImplementationOnce(() => new Promise<boolean>((r) => (answer = r)));
    mount(rowOf(term("s1", { stale: true, session_id: "sess-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({
      title: "Restart terminal",
      body: `${SENTENCE} Its session is resumed in a new terminal.`,
      confirmLabel: "Restart",
    });
    // Nothing has been sent while the question is open.
    expect(posts()).toEqual([]);
    await act(async () => answer(true));
    await waitFor(() => expect(kills()).toHaveLength(1));
    // The old one may still have the session: the answer to the question is the word for it.
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", resume_sid: "sess-1", second_copy: true });
    // BPH-A4: the old stale row is reaped only; a holder that answers is never ended.
    expect(kills()[0].url).toBe("/api/terms/s1/kill?only=stale");
  });

  it("Restart declined launches nothing and kills nothing", async () => {
    confirmMock.mockResolvedValue(false);
    mount(rowOf(term("s1", { stale: true, session_id: "sess-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
  });
});

let clipboard: { writeText: ReturnType<typeof vi.fn> };

beforeEach(() => {
  localStorage.clear();
  calls = [];
  killStatus = 200;
  patchStatus = 200;
  launchReply = async () => json(200, { id: "t9" });
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  clipboard = { writeText: vi.fn(async () => {}) };
  Object.defineProperty(navigator, "clipboard", { value: clipboard, configurable: true });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      calls.push({ method, url, body: init?.body ? JSON.parse(String(init.body)) : null });
      if (method === "POST" && url === "/api/terms") return launchReply();
      if (method === "PATCH") {
        if (patchStatus !== 200) return json(patchStatus, { title: "Conflict", detail: "old" });
        return json(200, { label: null, pinned: false, ...JSON.parse(String(init?.body)) });
      }
      if (method === "POST") return json(killStatus, killStatus === 200 ? { exit_code: 0 } : { title: "Bad Gateway", detail: "runner down" });
      return json(200, { terms: [] });
    }),
  );
});
afterEach(async () => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  // A sheet left open pops its history entry after unmount (history.back is a task): let it land
  // before the next test, so a late popstate never closes that test's sheet.
  await new Promise((r) => setTimeout(r, 10));
});

const openMenu = () => fireEvent.click(screen.getByTestId("hub-actions-menu"));

describe("the menu's side", () => {
  /** jsdom has no layout: an 80 px row at `top` and the 160 px menu under it, in a window of `win` px. */
  const menuFor = (top: number, win = 900): HTMLElement => {
    vi.stubGlobal("innerHeight", win);
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return this.getAttribute("role") === "menu" ? new DOMRect(0, top + 84, 220, 160) : new DOMRect(0, top, 180, 80);
    });
    mount(rowOf(term("a1")));
    openMenu();
    return screen.getByRole("menu");
  };
  it("opens downwards while it fits the window", () => {
    expect(menuFor(600).hasAttribute("data-up")).toBe(false);
  });
  it("opens upwards for a row at the window's bottom edge", () => {
    expect(menuFor(690).hasAttribute("data-up")).toBe(true);
  });
  it("stays below when there is less room above than below", () => {
    expect(menuFor(20, 240).hasAttribute("data-up")).toBe(false);
  });
});

describe("End and Remove", () => {
  it("End on a live row asks first, then POSTs kill exactly once", async () => {
    mount(rowOf(term("a1")));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0].title).toBe("End terminal");
    expect(kills()[0].url).toBe("/api/terms/a1/kill");
  });

  it("declining the confirm sends nothing", async () => {
    confirmMock.mockResolvedValue(false);
    mount(rowOf(term("a1")));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
  });

  it("Remove on an ended row says it clears the ended entry and exit status, then kills once", async () => {
    mount(rowOf(term("d1", { pane_dead: true })));
    expect(screen.getByTestId("kb-term-end").textContent).toBe("Remove");
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(String(confirmMock.mock.calls[0][0].body)).toMatch(/ended entry.*exit status/);
  });

  it("a failed kill toasts and leaves the page where it was", async () => {
    killStatus = 502;
    const err = vi.spyOn(toast, "err");
    mount(rowOf(term("a1")));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toContain("runner down");
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
  });
});

describe("Duplicate and Restart", () => {
  it("Duplicate launches the same harness and cwd with NO resume_sid, then lands on the new terminal", async () => {
    mount(rowOf(term("a1", { harness: "omp", cwd: "/w/beta", session_id: "s-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals/t9"));
    expect(launches()).toHaveLength(1);
    expect(launches()[0].body).toEqual({ harness: "omp", cwd: "/w/beta" });
    expect(JSON.parse(screen.getByTestId("where-state").textContent ?? "null")).toEqual({
      launched: { id: "t9", harness: "omp" },
    });
    expect(kills()).toEqual([]);
  });

  it("Duplicate starts beside the one it copies: in its named group; one that was not saved there is said", async () => {
    const said = vi.spyOn(toast, "info");
    launchReply = async () => json(200, { id: "t9", group_not_saved: true });
    mount(rowOf(term("a1", { group: "g1", group_name: "Corpora" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", group: "g1" });
    await waitFor(() => expect(said).toHaveBeenCalledWith(expect.stringContaining("its group was not saved")));
  });

  it("Duplicate stands next to the one it copies in the list, with a daemon that keeps the order", async () => {
    mount(rowOf(term("a1", { order_fixed: true })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", place_of: "a1" });
  });

  it("Restart resumes the bound session, lands on the new id, kills the OLD id and moves label, pin and unsent text", async () => {
    const typed = renderHook(({ id }) => useDraft(id, "queue-new"), { initialProps: { id: "d1" } });
    act(() => typed.result.current[1]("half a prompt"));
    setLabel("d1", "build");
    togglePin("d1");
    mount(rowOf(term("d1", { pane_dead: true, session_id: "s-1", resume_sid: "ignored" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", resume_sid: "s-1" });
    expect(kills()[0].url).toBe("/api/terms/d1/kill");
    expect(confirmMock).not.toHaveBeenCalled();
    await waitFor(() => expect(loadPrefs().labels.d1).toBeUndefined());
    const p = loadPrefs();
    expect(p.labels.t9).toBe("build");
    expect(p.pins.has("t9")).toBe(true);
    expect(p.pins.has("d1")).toBe(false);
    typed.rerender({ id: "t9" });
    expect(typed.result.current[0]).toBe("half a prompt");
    act(() => clearDrafts());
  });

  it("Restart gives the new terminal the label and pin the runner keeps, in one request, and stores nothing here", async () => {
    const old = term("d1", { pane_dead: true, session_id: "s-1", label: "build", pinned: true, title: null });
    mount(rowOf(old));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(calls.filter((c) => c.method === "PATCH")).toEqual([
      { method: "PATCH", url: "/api/terms/t9", body: { label: "build", pinned: true } },
    ]);
    expect(loadPrefs()).toMatchObject({ labels: {}, pins: new Set() });
  });

  it("Restart says so when the new terminal could not take them", async () => {
    patchStatus = 409;
    const err = vi.spyOn(toast, "err");
    mount(rowOf(term("d1", { pane_dead: true, session_id: "s-1", label: "build", pinned: false, title: null })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toBe(
      "The new terminal did not get the old one's label and pin: the terminal runner on the host is too old to keep it",
    );
  });

  it("FSR2: Duplicate and Restart keep the source terminal's renderer; a classic row sends none", async () => {
    mount(rowOf(term("f1", { renderer: "fullscreen", session_id: "s-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", renderer: "fullscreen" });
    cleanup();
    calls = [];
    mount(rowOf(term("f2", { renderer: "fullscreen", pane_dead: true, session_id: "s-2" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", resume_sid: "s-2", renderer: "fullscreen" });
    cleanup();
    calls = [];
    mount(rowOf(term("f3", { harness: "omp", renderer: "fullscreen", pane_dead: true, session_id: "s-4" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(launches()[0].body).toEqual({ harness: "omp", cwd: "/w/alpha", resume_sid: "s-4", renderer: "fullscreen" });
    cleanup();
    calls = [];
    mount(rowOf(term("c1", { session_id: "s-3" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    await waitFor(() => expect(launches()).toHaveLength(1));
    expect("renderer" in (launches()[0].body as object)).toBe(false);
  });

  it("LOOKLIVE: Restart starts it as the page shows terminals now, not in the ended one's colours; a choice goes with it", async () => {
    document.documentElement.setAttribute("data-kbc-theme", "kb-classic-light");
    try {
      const ended = (id: string, sid: string) => term(id, { pane_dead: true, session_id: sid });
      publishLooks(beginLookRead(), true, [ended("t1", "s-1"), ended("t2", "s-2")]);
      mount(rowOf(ended("t1", "s-1")));
      openMenu();
      fireEvent.click(screen.getByTestId("hub-act-restart"));
      await waitFor(() => expect(launches()).toHaveLength(1));
      expect(launches()[0].body).toMatchObject({ resume_sid: "s-1", look: "light" });
      cleanup();
      setTerminalKind("t2", "dark");
      mount(rowOf(ended("t2", "s-2")));
      openMenu();
      fireEvent.click(screen.getByTestId("hub-act-restart"));
      await waitFor(() => expect(launches()).toHaveLength(2));
      expect(launches()[1].body).toMatchObject({ resume_sid: "s-2", look: "dark" });
    } finally {
      document.documentElement.removeAttribute("data-kbc-theme");
      localStorage.clear();
      resetTermStylesForTest();
      resetToldLookForTest();
    }
  });

  it("Restart without a session says so and leads to the launcher; for a shell it is disabled", () => {
    mount(rowOf(term("d2", { pane_dead: true, harness: "shell" })));
    openMenu();
    expect((screen.getByTestId("hub-act-restart") as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    mount(rowOf(term("d1", { pane_dead: true })));
    openMenu();
    const b = screen.getByTestId("hub-act-restart") as HTMLButtonElement;
    expect(b.textContent).toMatch(/session/);
    fireEvent.click(b);
    expect(screen.getByTestId("where-search").textContent).toBe("?launch=1&past=1");
    expect(posts()).toEqual([]);
  });

  it("a live row offers no Restart", () => {
    mount(rowOf(term("a1", { session_id: "s-1" })));
    openMenu();
    expect(screen.queryByTestId("hub-act-restart")).toBeNull();
  });

  it("at the terminal cap the server's words are shown, nothing is killed, retried or navigated", async () => {
    launchReply = async () =>
      json(429, {
        type: "urn:kb:errors:terminal-cap",
        title: "Too Many Requests",
        detail: "terminal limit reached: 2 of 2 live terminals; end one first",
      });
    const err = vi.spyOn(toast, "err");
    mount(rowOf(term("d1", { pane_dead: true, session_id: "s-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toBe(
      "Terminal limit reached: terminal limit reached: 2 of 2 live terminals; end one first",
    );
    await new Promise((r) => setTimeout(r, 30));
    expect(launches()).toHaveLength(1);
    expect(kills()).toEqual([]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
  });

  it("any other launch failure is a plain toast and changes nothing", async () => {
    launchReply = async () => json(502, { title: "Bad Gateway", detail: "runner down" });
    const err = vi.spyOn(toast, "err");
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toBe("Could not duplicate: Bad Gateway: runner down");
    expect(screen.getByTestId("where").textContent).toBe("/terminals");
    expect(kills()).toEqual([]);
  });

  it("a double click sends one launch", async () => {
    let release: () => void = () => {};
    launchReply = () =>
      new Promise<Response>((r) => {
        release = () => r(json(200, { id: "t9" }));
      });
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-duplicate"));
    // The menu closed on pick; reopen it while the launch is in flight.
    openMenu();
    const again = screen.getByTestId("hub-act-duplicate") as HTMLButtonElement;
    expect(again.disabled).toBe(true);
    fireEvent.click(again);
    await waitFor(() => expect(launches()).toHaveLength(1));
    await act(async () => release());
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals/t9"));
    expect(launches()).toHaveLength(1);
  });
});

const PRESS = { from: null, touch: false } as const;

describe("guarded (same-tick)", () => {
  it("two synchronous invocations before a re-render send one launch", async () => {
    let release: () => void = () => {};
    launchReply = () =>
      new Promise<Response>((r) => {
        release = () => r(json(200, { id: "t9" }));
      });
    let ctl: HubRowController | null = null;
    function Probe() {
      ctl = useHubRowActions(rowOf(term("a1")), () => {});
      return null;
    }
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter>
          <Probe />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await act(async () => {
      void ctl!.duplicate(PRESS);
      void ctl!.duplicate(PRESS);
    });
    expect(launches()).toHaveLength(1);
    await act(async () => release());
  });
});

describe("the keyboard after Restart and Duplicate", () => {
  /** The row on its page, the page of the new terminal, and a field that both show. */
  const pages = (r: HubRow) =>
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <input data-testid="field" />
          <Routes>
            <Route path="/terminals" element={<HubRowActions row={r} onPrefs={() => {}} />} />
            <Route path="/terminals/:id" element={<LiveTerminal id="t9" />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

  it.each(["hub-act-restart", "hub-act-duplicate"])("%s: it goes into the new terminal", async (act_) => {
    pages(rowOf(term("d1", { pane_dead: act_ === "hub-act-restart", session_id: "s-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId(act_));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("input-t9")));
  });

  it.each(["hub-act-restart", "hub-act-duplicate"])("%s by a finger: it does not", async (act_) => {
    pages(rowOf(term("d1", { pane_dead: act_ === "hub-act-restart", session_id: "s-1" })));
    openMenu();
    tap(screen.getByTestId(act_));
    await screen.findByTestId("input-t9");
    expect(document.activeElement).toBe(document.body);
  });

  it("not when the other terminal of the page is the active one by then", async () => {
    pages(rowOf(term("d1", { pane_dead: true, session_id: "s-1" })));
    openMenu();
    act(() => publishSplit({ pageId: "d1", ids: ["d1", "b"], active: "b", shown: ["d1", "b"], activate: () => {} }));
    try {
      fireEvent.click(screen.getByTestId("hub-act-restart"));
      await screen.findByTestId("input-t9");
      expect(document.activeElement).toBe(document.body);
    } finally {
      act(() => publishSplit(null));
    }
  });

  it("not when the operator went into a field while the launch was under way", async () => {
    let release: () => void = () => {};
    launchReply = () => new Promise<Response>((r) => (release = () => r(json(200, { id: "t9" }))));
    pages(rowOf(term("d1", { pane_dead: true, session_id: "s-1" })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-restart"));
    await waitFor(() => expect(launches()).toHaveLength(1));
    act(() => screen.getByTestId("field").focus());
    await act(async () => release());
    await screen.findByTestId("input-t9");
    expect(document.activeElement).toBe(screen.getByTestId("field"));
  });
});

describe("Copy attach command", () => {
  it("a bad id never reaches the clipboard: Copy is disabled and the controller toasts", async () => {
    const err = vi.spyOn(toast, "err");
    mount(rowOf(term("a;rm -rf x")));
    openMenu();
    const copy = screen.getByTestId("hub-act-copy") as HTMLButtonElement;
    expect(copy.disabled).toBe(true);
    expect(copy.title).toMatch(/plain token/);
    fireEvent.click(copy);
    expect(clipboard.writeText).not.toHaveBeenCalled();
    cleanup();
    let ctl: HubRowController | null = null;
    function Probe() {
      ctl = useHubRowActions(rowOf(term("a;rm -rf x")), () => {});
      return null;
    }
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter>
          <Probe />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await act(async () => ctl!.copyAttach());
    expect(clipboard.writeText).not.toHaveBeenCalled();
    expect(err).toHaveBeenCalledWith("Not copied: this terminal id is not a plain token.");
  });

  it("writes exactly `kb-term attach <id>` and sends no request", async () => {
    const ok = vi.spyOn(toast, "ok");
    mount(rowOf(term("ab-12")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-copy"));
    await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledWith("kb-term attach ab-12"));
    await waitFor(() => expect(ok).toHaveBeenCalledWith("Copied. Run it on the host machine."));
    expect(calls).toEqual([]);
  });

  it("a clipboard failure is a toast, not silence", async () => {
    clipboard.writeText.mockRejectedValue(new Error("denied"));
    const err = vi.spyOn(toast, "err");
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-copy"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toBe("Could not copy: denied");
  });
});

describe("Rename and Pin", () => {
  it("Rename: Enter saves the label locally and tells the list; empty clears it", async () => {
    const onPrefs = vi.fn();
    mount(rowOf(term("a1")), onPrefs);
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    const input = (await screen.findByTestId("hub-rename-input")) as HTMLInputElement;
    expect(input.maxLength).toBe(40);
    fireEvent.change(input, { target: { value: "build box" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(loadPrefs().labels.a1).toBe("build box");
    expect(onPrefs).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("hub-rename-input")).toBeNull();
    cleanup();
    mount(rowOf(term("a1")), onPrefs);
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    const again = (await screen.findByTestId("hub-rename-input")) as HTMLInputElement;
    expect(again.value).toBe("build box");
    fireEvent.change(again, { target: { value: "" } });
    fireEvent.keyDown(again, { key: "Enter" });
    expect(loadPrefs().labels.a1).toBeUndefined();
  });

  it("Rename: an empty field shows the name the terminal has; a cleared label promises no name", async () => {
    const r = rowOf(term("a1"));
    mount(r);
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    const input = (await screen.findByTestId("hub-rename-input")) as HTMLInputElement;
    expect(input.value).toBe("");
    expect(input.placeholder).toBe(r.title);
    cleanup();
    setLabel("a1", "build box");
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    const named = (await screen.findByTestId("hub-rename-input")) as HTMLInputElement;
    expect(named.value).toBe("build box");
    expect(named.placeholder).toBe("Label (kept in this browser)");
  });

  it("says where a label and a pin are kept: on every device, or in this browser only", async () => {
    mount(rowOf(term("a1", { label: "build box", pinned: false, title: null })));
    expect(screen.getByTestId("hub-pin").title).toBe("Pin to the top");
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    expect(((await screen.findByTestId("hub-rename-input")) as HTMLInputElement).placeholder).toBe("Label (same on every device)");
    cleanup();
    mount(rowOf(term("a1")));
    expect(screen.getByTestId("hub-pin").title).toBe("Pin to the top (this browser only)");
  });

  it("Rename names the session too, also with a label the terminal had before; a carried label does not", async () => {
    const live = { session_id: "s-1", name: "set by the program", name_source: "native" } as LiveStatusRow;
    const err = vi.spyOn(toast, "err");
    mount(joinHub([term("a1", { session_id: "s-1", label: "Garden plan", pinned: false, title: null })], [live], loadPrefs())[0]);
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    fireEvent.keyDown(await screen.findByTestId("hub-rename-input"), { key: "Enter" });
    const sent = () => calls.filter((c) => c.method === "PATCH").map((c) => c.body);
    await waitFor(() => expect(sent()).toEqual([{ label: "Garden plan", name_session: true }]));
    cleanup();
    // It has the name already: the same words again are no change.
    mount(joinHub([term("a1", { session_id: "s-1", label: "Garden plan", pinned: false, title: null })], [{ ...live, name_source: "operator" }], loadPrefs())[0]);
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    fireEvent.keyDown(await screen.findByTestId("hub-rename-input"), { key: "Enter" });
    expect(sent()).toHaveLength(1);
    expect(err).not.toHaveBeenCalled();
  });

  it("Rename: Esc cancels without saving", async () => {
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    const input = await screen.findByTestId("hub-rename-input");
    fireEvent.change(input, { target: { value: "nope" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(loadPrefs().labels.a1).toBeUndefined();
    expect(screen.queryByTestId("hub-rename-input")).toBeNull();
  });

  it("the Pin glyph is drawn at 18 px, not the 14 px default", () => {
    mount(rowOf(term("a1")));
    const svg = screen.getByTestId("hub-pin").querySelector("svg") as SVGElement;
    expect(svg.getAttribute("width")).toBe("18");
    expect(svg.getAttribute("height")).toBe("18");
  });

  it("Pin toggles the browser-local pin, reflects aria-pressed and tells the list", () => {
    const onPrefs = vi.fn();
    mount(rowOf(term("a1")), onPrefs);
    const pin = screen.getByTestId("hub-pin");
    expect(pin.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(pin);
    expect(loadPrefs().pins.has("a1")).toBe(true);
    expect(onPrefs).toHaveBeenCalledTimes(1);
    cleanup();
    mount(rowOf(term("a1")), onPrefs);
    expect(screen.getByTestId("hub-pin").getAttribute("aria-pressed")).toBe("true");
    expect(posts()).toEqual([]);
  });

  it("the pin is one toggle with one name: pinned or not, only aria-pressed changes", () => {
    setLabel("a1", "Fix flaky tests");
    mount(rowOf(term("a1")));
    const before = screen.getByRole("button", { name: "Pin Fix flaky tests" });
    expect(before.getAttribute("aria-pressed")).toBe("false");
    const tip = before.getAttribute("title");
    togglePin("a1");
    cleanup();
    mount(rowOf(term("a1")));
    const after = screen.getByRole("button", { name: "Pin Fix flaky tests" });
    expect(after.getAttribute("aria-pressed")).toBe("true");
    expect(after.getAttribute("title")).toBe(tip);
    expect(screen.queryByRole("button", { name: /Unpin/ })).toBeNull();
  });
});

describe("accessible names carry the terminal's title", () => {
  it("two rows' controls are told apart by name, and each visible word starts its name", () => {
    setLabel("a1", "Fix flaky tests");
    setLabel("d1", "Importer");
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <HubRowActions row={rowOf(term("a1"))} onPrefs={() => {}} />
          <HubRowActions row={rowOf(term("d1", { pane_dead: true }))} onPrefs={() => {}} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const names = screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual([
      "Pin Fix flaky tests",
      "End Fix flaky tests",
      "Actions for Fix flaky tests",
      "Pin Importer",
      "Remove Importer",
      "Actions for Importer",
    ]);
    expect(new Set(names).size).toBe(names.length);
    // Label in name: what is printed on the button is how its name begins.
    for (const b of screen.getAllByTestId("kb-term-end")) {
      expect(b.getAttribute("aria-label")!.startsWith(`${b.textContent} `)).toBe(true);
    }
  });
});

describe("Open beside", () => {
  const item = (): HTMLButtonElement => screen.getByTestId("hub-act-beside") as HTMLButtonElement;
  function At() {
    const l = useLocation();
    return <i data-testid="at">{`${l.pathname}${l.search} ${JSON.stringify(l.state)}`}</i>;
  }
  const mountMenu = (): void => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <HubRowActions row={rowOf(term("a1"))} onPrefs={() => {}} />
          <At />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByTestId("hub-actions-menu"));
  };
  afterEach(() => clearPool());

  it("opens this terminal next to the one this tab looked at last, as the active one", () => {
    releaseEngine("last", acquireEngine("last", "desktop", () => fakeEngine("last")).token);
    mountMenu();
    expect(item().disabled).toBe(false);
    fireEvent.click(item());
    expect(screen.getByTestId("at").textContent).toBe('/terminals/last?beside=a1 {"fromHub":true,"depth":1,"pane":"a1"}');
  });

  it("is disabled, with the reason, while no other terminal is open", () => {
    mountMenu();
    expect(item().disabled).toBe(true);
    expect(item().textContent).toBe("Open beside (open another terminal first)");
  });
});

describe("Review changes", () => {
  it("opens the terminal with its changes over it; a row without a folder has no such item", () => {
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-review"));
    expect(screen.getByTestId("where").textContent).toBe("/terminals/a1");
    expect(screen.getByTestId("where-search").textContent).toBe("?changes=a1");
    cleanup();
    mount(rowOf(term("a2", { cwd: "" })));
    openMenu();
    expect(screen.queryByTestId("hub-act-review")).toBeNull();
  });
});

describe("the menu", () => {
  it("is a menu button; items are menuitems; Esc closes it and returns focus to the button", async () => {
    mount(rowOf(term("a1")));
    const btn = screen.getByTestId("hub-actions-menu");
    expect(btn.getAttribute("aria-haspopup")).toBe("menu");
    expect(btn.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(btn);
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    // A disabled item (Open beside, with no other terminal open) takes no focus.
    const items = screen.getAllByRole("menuitem").filter((el) => !(el as HTMLButtonElement).disabled);
    expect(items.length).toBeGreaterThan(0);
    await waitFor(() => expect(document.activeElement).toBe(items[0]));
    fireEvent.keyDown(screen.getByRole("menu"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(items[1]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "End" });
    expect(document.activeElement).toBe(items[items.length - 1]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Home" });
    expect(document.activeElement).toBe(items[0]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(btn));
  });

  it("turns going on by itself on and off, for the agents that say when a turn failed", async () => {
    mount(rowOf(term("a1")));
    openMenu();
    const item = screen.getByTestId("hub-act-go-on");
    expect(item.textContent).toBe("Go on by itself");
    fireEvent.click(item);
    await waitFor(() => expect(calls.map((c) => [c.method, c.url])).toContainEqual(["PUT", "/api/terms/a1/go-on"]));
    cleanup();
    mount(rowOf(term("a1", { go_on: { on: true } })));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-go-on"));
    await waitFor(() => expect(calls.map((c) => [c.method, c.url])).toContainEqual(["DELETE", "/api/terms/a1/go-on"]));
    cleanup();
    mount(rowOf(term("a1", { harness: "shell" })));
    openMenu();
    expect(screen.queryByTestId("hub-act-go-on")).toBeNull();
  });

  it("an outside pointer press closes it", () => {
    mount(rowOf(term("a1")));
    openMenu();
    expect(screen.queryByRole("menu")).not.toBeNull();
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

// PHUIHUB: at the phone width the row shows ONE 44 px More button; Pin, Rename, Duplicate,
// Restart, Copy and End/Remove live in a bottom sheet with an icon each, through the same
// handlers, testids and confirm flow. The desktop output above is unchanged (inline Pin).
describe("phone width: one More button and a bottom sheet", () => {
  beforeEach(() => {
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({ matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
    );
  });
  const sheet = () => screen.getByTestId("hub-row-sheet");

  it("renders no direct Pin or End button, only the labelled More button", () => {
    mount(rowOf(term("a1")));
    expect(screen.queryByTestId("hub-pin")).toBeNull();
    expect(screen.queryByTestId("kb-term-end")).toBeNull();
    const more = screen.getByTestId("hub-actions-menu");
    expect(more.getAttribute("aria-label")).toBe(`Actions for ${rowOf(term("a1")).title}`);
    expect(screen.getAllByRole("button")).toHaveLength(1);
  });

  it("opens a bottom Sheet (not a popover) with the six verbs, an icon on each", () => {
    mount(rowOf(term("d1", { pane_dead: true })));
    openMenu();
    expect(document.querySelector("[data-kb-sheet]")).not.toBeNull();
    expect(screen.queryByRole("menu")).toBeNull();
    for (const id of ["hub-pin", "hub-act-rename", "hub-act-duplicate", "hub-act-restart", "hub-act-copy", "kb-term-end"]) {
      const item = within(sheet()).getByTestId(id);
      expect(item.querySelector("svg"), id).not.toBeNull();
    }
    // The destructive verb is last, after a rule.
    const items = Array.from(sheet().children);
    expect(items[items.length - 1].getAttribute("data-testid")).toBe("kb-term-end");
    expect(items[items.length - 2].tagName).toBe("HR");
  });

  it("the sheet starts with what the terminal uses of the machine, when that is known", () => {
    const client = new QueryClient();
    const use = { id: "a1", cpu_cores: 2, read_bps: 0, write_bps: 3 * 1024 ** 2, io_full_avg10: 0 };
    client.setQueryData(["term", "memory"], { load: { cpu_avg10: 1, io_avg10: 1, cpu_busy: false, io_busy: false, terms: [use], others: [] } });
    mount(rowOf(term("a1")), undefined, client);
    openMenu();
    expect(within(sheet()).getByTestId("hub-row-load").textContent).toBe("2 cores · writes 3 MB/s");
    cleanup();
    mount(rowOf(term("a2")), undefined, client);
    openMenu();
    expect(within(sheet()).queryByTestId("hub-row-load")).toBeNull();
  });

  it("a live row has no Restart; its last verb is End", () => {
    mount(rowOf(term("a1")));
    openMenu();
    expect(within(sheet()).queryByTestId("hub-act-restart")).toBeNull();
    expect(screen.getByTestId("kb-term-end").textContent).toBe("End");
  });

  it("End asks first, then POSTs kill exactly once, and the sheet closes", async () => {
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(kills()[0].url).toBe("/api/terms/a1/kill");
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("an ended row's last verb says Remove", () => {
    mount(rowOf(term("d1", { pane_dead: true })));
    openMenu();
    expect(screen.getByTestId("kb-term-end").textContent).toBe("Remove");
  });

  it("a row that is only not answering: the sheet's last verb says Remove, offers Restart, and Remove asks with the truth (BPH-A4)", async () => {
    mount(rowOf(term("s1", { stale: true, session_id: "sess-1" })));
    openMenu();
    expect(within(sheet()).getByTestId("kb-term-end").textContent).toBe("Remove");
    expect(within(sheet()).getByTestId("hub-act-restart")).toBeTruthy();
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Remove terminal" });
    expect(String(confirmMock.mock.calls[0][0].body)).toContain("it is left alone");
  });

  it("declining the confirm from the sheet sends nothing", async () => {
    confirmMock.mockResolvedValue(false);
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
  });

  it("Pin toggles the browser-local pin and tells the list", async () => {
    const onPrefs = vi.fn();
    mount(rowOf(term("a1")), onPrefs);
    openMenu();
    const pin = screen.getByTestId("hub-pin");
    expect(pin.textContent).toBe("Pin to the top");
    fireEvent.click(pin);
    expect(loadPrefs().pins.has("a1")).toBe(true);
    expect(onPrefs).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
  });

  it("Keep running and Pin to the top have their own icons in the one sheet", () => {
    mount(rowOf(term("a1")));
    openMenu();
    const icon = (id: string) => screen.getByTestId(id).querySelector("svg")!.innerHTML;
    expect(icon("hub-act-keep")).not.toBe(icon("hub-pin"));
  });

  it("a pinned row's verb says Unpin", () => {
    togglePin("a1");
    mount(rowOf(term("a1")));
    openMenu();
    expect(screen.getByTestId("hub-pin").textContent).toBe("Unpin");
  });

  it("Rename opens the input once the sheet is gone; Enter saves the label", async () => {
    const onPrefs = vi.fn();
    mount(rowOf(term("a1")), onPrefs);
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-rename"));
    const input = (await screen.findByTestId("hub-rename-input")) as HTMLInputElement;
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
    // The footnote text moved here: a hint inside the input.
    expect(input.placeholder).toBe("Label (kept in this browser)");
    await waitFor(() => expect(document.activeElement).toBe(input));
    fireEvent.change(input, { target: { value: "build box" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(loadPrefs().labels["a1"]).toBe("build box");
  });

  it("Copy attach command writes the command and closes the sheet", async () => {
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.click(screen.getByTestId("hub-act-copy"));
    await waitFor(() => expect(clipboard.writeText).toHaveBeenCalledTimes(1));
  });

  it("Esc closes the sheet and sends nothing", async () => {
    mount(rowOf(term("a1")));
    openMenu();
    fireEvent.keyDown(document.querySelector("[data-kb-sheet]") as HTMLElement, { key: "Escape" });
    await waitFor(() => expect(document.querySelector("[data-kb-sheet]")).toBeNull());
    expect(posts()).toEqual([]);
  });

  it("reports busy while the sheet is open and when it closes", async () => {
    const busy = vi.fn();
    const r = rowOf(term("a1"));
    render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter>
          <HubRowActions row={r} onPrefs={() => {}} onBusyChange={busy} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(busy).toHaveBeenLastCalledWith(false);
    openMenu();
    expect(busy).toHaveBeenLastCalledWith(true);
    fireEvent.keyDown(document.querySelector("[data-kb-sheet]") as HTMLElement, { key: "Escape" });
    await waitFor(() => expect(busy).toHaveBeenLastCalledWith(false));
  });
});

// TIDY2: the ended card drives the same restart with `assumeEnded` (the polled row may still look live).
function RestartProbe({ row, assumeEnded }: { row: HubRow; assumeEnded?: boolean }) {
  const ctl: HubRowController = useHubRowActions(row, () => {}, assumeEnded === undefined ? undefined : { assumeEnded });
  return (
    <button type="button" data-testid="probe-restart" onClick={(e) => void ctl.restart(pressOf(e))}>
      restart
    </button>
  );
}

function mountProbe(r: HubRow, assumeEnded?: boolean) {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={["/terminals/a1"]}>
        <Routes>
          <Route path="/terminals/:id" element={<><RestartProbe row={r} assumeEnded={assumeEnded} /><Where /></>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("TIDY2 assumeEnded restart", () => {
  it("restarts a live-looking row: resume_sid = the session id, then kill of the OLD id", async () => {
    mountProbe(rowOf(term("a1", { session_id: "s-1" })), true);
    fireEvent.click(screen.getByTestId("probe-restart"));
    await waitFor(() => expect(kills()).toHaveLength(1));
    expect(launches()).toHaveLength(1);
    expect(launches()[0].body).toEqual({ harness: "claude", cwd: "/w/alpha", resume_sid: "s-1" });
    expect(kills()[0].url).toBe("/api/terms/a1/kill");
    expect(screen.getByTestId("where").textContent).toBe("/terminals/t9");
  });

  it("without the option a live row is refused: no launch, no kill", async () => {
    mountProbe(rowOf(term("a1", { session_id: "s-1" })));
    fireEvent.click(screen.getByTestId("probe-restart"));
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
  });

  it("the terminal cap shows the server's words and does not navigate or kill", async () => {
    launchReply = async () =>
      json(429, { type: "urn:kb:errors:terminal-cap", title: "Too Many Requests", detail: "limit 1 of 1" });
    const err = vi.spyOn(toast, "err");
    mountProbe(rowOf(term("a1", { session_id: "s-1" })), true);
    fireEvent.click(screen.getByTestId("probe-restart"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toBe("Terminal limit reached: limit 1 of 1");
    await new Promise((r) => setTimeout(r, 30));
    expect(kills()).toEqual([]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/a1");
  });
});
