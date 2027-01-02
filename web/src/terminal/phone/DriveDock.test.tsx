// @vitest-environment jsdom
// T18 — the dock: "Fit to phone" (and the fit it keeps) is the ONLY thing that resizes the pty, and it
// asks first only when another viewer owns the grid.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { __resetToasts, peekToasts } from "../../lib/toast";
import type { TermRow } from "../../api/terms";
import { answered, ASKING, INPUT_BOX, until } from "../attach/attach.testkit";
import { fetchTransport } from "../files/filesApi";
import { noteAttached } from "../files/justAttachedStore";
import { resetRecent } from "../files/recentStore";
import { resetUploads, setUploadTransport } from "../files/uploadRunner";
import { DriveDock, GUARD_LINE_MS } from "./DriveDock";
import { effectiveBody } from "../commands/settings/commandsFake.testkit";
import { EMPTY_OVERLAY } from "../commands/settings/overlayOps";
import { TERM_COMMANDS_KEY } from "../commands/settings/useTermCommands";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { DirectInputContext, type DirectInput } from "./directInput";
import { createDirectLine } from "./directLine";
import { createStickyMods } from "./stickyMods";
import { quoteOnPrompt } from "../quote/quote";
import { tellQuotePlace } from "../quote/quotePlace";
import { MoreActionsContext, createMoreActions, type MoreActionsStore } from "./moreActions";
import type { ConfirmFn } from "./driveApi";
import { __resetFitKept, keptFit } from "./fitKept";
import type { PhoneMeasure } from "./fitPhone";
import { byId, click, maybeById, mount, press, rigFetch, settle, tap, typeInto, type FetchRig, type Mounted } from "./driveTestkit";

const confirmMock = vi.fn<ConfirmFn>(async () => true);
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirmMock }));
const live = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("../../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useLiveSessions")>()),
  useLiveSessions: () => ({ rows: live.rows, loading: false }),
}));

const UPLOAD = "/api/terms/abcd1234/files?name=p.png";
const PASTE = "/api/terms/abcd1234/paste";
const picture = (): File => new File([new Uint8Array(16)], "p.png", { type: "image/png" });
/** Hand a file to one of the dock's file inputs. */
const choose = (id: string, file: File): void => {
  const el = byId(m!.host, id) as HTMLInputElement;
  Object.defineProperty(el, "files", { value: [file], configurable: true });
  act(() => void el.dispatchEvent(new Event("change", { bubbles: true })));
};

let m: Mounted | null = null;
let rig: FetchRig;
// PHUI-TERM: the dock has no head row. Fit and Release are rows of the More sheet, reached through this registry.
let more: MoreActionsStore;

beforeEach(() => {
  more = createMoreActions();
  rig = rigFetch();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
  setUploadTransport(fetchTransport);
});

afterEach(() => {
  m?.unmount();
  m = null;
  // The unsent message is kept when the dock goes away: the next case would find it.
  window.localStorage.clear();
  __resetFitKept();
  live.rows = [];
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  __resetToasts();
  vi.unstubAllGlobals();
});

const MEASURE: PhoneMeasure = { visibleWidth: 390, visibleHeight: 400, cell: { w: 7.2, h: 17, dpr: 1 } };

const row = (over: Partial<TermRow> = {}): TermRow =>
  ({
    id: "abcd1234",
    harness: "omp",
    bracket_paste_flag: true,
    grid_owner: null,
    session_id: "sid-1",
    ...over,
  }) as TermRow;

// CMDKEYS: the chips read the command catalogue; a fresh cached copy keeps this test's fetch rig to its own calls.
function seededClient(): QueryClient {
  const qc = new QueryClient();
  qc.setQueryData(TERM_COMMANDS_KEY, effectiveBody(0, EMPTY_OVERLAY));
  return qc;
}

function dock(
  r: TermRow | undefined,
  measure: () => PhoneMeasure | null = () => MEASURE,
  extra: {
    ownerHint?: { owner: string | null } | null;
    onOwner?: (o: string | null) => void;
    grid?: { cols: number; rows: number } | null;
    ownerKnown?: boolean;
    /** PHIN3: the direct-typing context the panel provides while the proxy is effective. */
    direct?: DirectInput | null;
    attachRef?: { current: ((files: File[]) => void) | null };
    harness?: string;
  } = {},
) {
  const qc = seededClient();
  const { direct = null, harness = "omp", ...props } = extra;
  m = mount(
    <QueryClientProvider client={qc}>
      <MoreActionsContext.Provider value={more}>
        <DirectInputContext.Provider value={direct}>
          <DriveDock termId="abcd1234" harness={harness} viewer="ws-abc1234567" row={r} measure={measure} {...props} />
        </DirectInputContext.Provider>
      </MoreActionsContext.Provider>
    </QueryClientProvider>,
  );
  return qc;
}

/** The More sheet's "Fit to phone" row: the dock's registered handler. */
const fit = async (): Promise<void> => {
  const g = more.get().grid;
  if (!g) throw new Error("no grid actions registered");
  act(() => g.fit());
  await settle(10);
};
/** The More sheet's "Release grid" row (null when it is not offered). */
const releaseAction = (): (() => void) | null => more.get().grid?.release ?? null;

describe("DriveDock: a quote (QUOTE)", () => {
  it.each(["claude", "omp"])("goes into the message while its field is on the page (%s)", async (harness) => {
    dock(row());
    act(() => void quoteOnPrompt("abcd1234", harness, "one"));
    await settle();
    expect((byId(m!.host, "kb-drive-input") as HTMLTextAreaElement).value).toBe('"one" ');
    expect(rig.urls()).toEqual([]);
  });

  it("goes on the prompt while typing goes straight there, and the line mirror counts it", async () => {
    const line = createDirectLine();
    const feed = vi.spyOn(line, "feed");
    dock(row(), undefined, { direct: { send: () => true, mods: createStickyMods(), appCursor: () => false, harness: "omp", confirm: confirmMock, line } as DirectInput });
    const end = tellQuotePlace("abcd1234", { rowHasText: () => false, brackets: () => true });
    act(() => void quoteOnPrompt("abcd1234", "omp", "one"));
    await vi.waitFor(() => expect(feed).toHaveBeenCalledWith('"one" '));
    expect(rig.calls.map((c) => [c.url, c.json?.text])).toEqual([[PASTE, '"one" ']]);
    end();
  });
});

describe("DriveDock: Send when done", () => {
  const isLive = (state: string): void => {
    live.rows = [{ session_id: "sid-1", term: "abcd1234", state, blocked: false }];
  };

  it("is offered while the agent works, and keeps the message for this terminal", async () => {
    isLive("working");
    rig.reply(201, { project: "demo", rev: 1, items: [] });
    dock(row({ cwd: "/w/demo" }));
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "then run the tests");
    click(byId(m!.host, "kb-drive-when-done"));
    await settle();
    expect(rig.urls()).toEqual(["/api/term-prompts/demo"]);
    expect(rig.calls[0].json).toEqual({ text: "then run the tests", arm: "abcd1234" });
  });

  it("is not offered when the agent is free", () => {
    isLive("waiting");
    dock(row({ cwd: "/w/demo" }));
    expect(maybeById(m!.host, "kb-drive-when-done")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-send")).not.toBeNull();
  });
});

describe("DriveDock: the picture that was just attached", () => {
  const line = (): HTMLElement | null => maybeById(m!.host, "just-attached-line");

  it.each(["claude", "omp"])("with %s it stands in the dock, gives way to the agent's question, and goes before the view is measured", async (harness) => {
    let shown: boolean | null = null;
    dock(row({ harness }), () => {
      shown = line() !== null;
      return MEASURE;
    });
    act(() => noteAttached("abcd1234", [{ path: "/up/p.png", bytes: 4 }]));
    expect(line()!.textContent).toContain("p.png");
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    await fit();
    expect(shown).toBe(false);
    expect(line()).toBeNull();
    m!.unmount();
    live.rows = [{ session_id: "sid-1", harness, term: "abcd1234", blocked: true }];
    dock(row({ harness }));
    act(() => noteAttached("abcd1234", [{ path: "/up/q.png", bytes: 4 }]));
    expect(line()).toBeNull();
  });
});

describe("DriveDock: Fit to phone", () => {
  it("sends exactly one take-size with the measured cols and rows and the viewer", async () => {
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    dock(row());
    await fit();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size"]);
    expect(rig.calls[0].json).toEqual({ cols: 54, rows: 23, viewer: "ws-abc1234567" });
    expect(confirmMock).not.toHaveBeenCalled();
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Grid set to 54x23.");
  });

  it("asks first when another viewer owns the grid, and a refusal sends nothing", async () => {
    confirmMock.mockResolvedValue(false);
    dock(row({ grid_owner: "desk-1" }));
    await fit();
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ body: "Resizing rebuilds the screen for every viewer." });
    expect(rig.calls).toHaveLength(0);
  });

  it("goes ahead after the operator confirms, and shows a 409 grid-owned sentence verbatim", async () => {
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
    dock(row({ grid_owner: "desk-1" }));
    await fit();
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size"]);
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("grid is owned by desk-1");
  });

  it("does not ask when the web already owns the grid", async () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    await fit();
    expect(confirmMock).not.toHaveBeenCalled();
    expect(rig.calls).toHaveLength(1);
  });

  it("owner local:9 — no confirm (the web outranks a local attach), take-size posted, and it says so", async () => {
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    dock(row({ grid_owner: "local:9" }));
    await fit();
    expect(confirmMock).not.toHaveBeenCalled();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size"]);
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe(
      "Took the grid from the local attach; it now watches (54x23).",
    );
  });

  it("Release is offered only for owner kb-term, and posts release-size with an empty body", async () => {
    dock(row({ grid_owner: "local:9" }));
    expect(releaseAction()).toBeNull();
    m!.unmount();
    dock(row({ grid_owner: "kb-term" }));
    const release = releaseAction();
    expect(release).not.toBeNull();
    act(() => release!());
    await settle(10);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/release-size"]);
    expect(rig.calls[0].json).toEqual({});
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Released the grid.");
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("the runner's named owner outranks a list that cannot say (no row): Release is offered, and a take reports it", async () => {
    dock(undefined, () => MEASURE, { ownerHint: { owner: "kb-term" } });
    expect(releaseAction()).not.toBeNull();
    m!.unmount();
    const seen: Array<string | null> = [];
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    dock(row(), () => MEASURE, { onOwner: (o) => seen.push(o) });
    await fit();
    expect(seen).toEqual(["kb-term"]);
  });

  it("FUMINPHONE: while the owner is unknown Release is not offered until the row is vouched", () => {
    // The row still describes 120x40 and says the web owns it; the live grid is 54x23.
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 54, rows: 23 } });
    expect(releaseAction()).toBeNull();
    m!.unmount();
    // No row at all (the list has not loaded): unknown as well.
    dock(undefined, () => MEASURE, { grid: { cols: 54, rows: 23 } });
    expect(releaseAction()).toBeNull();
    m!.unmount();
    // Vouched: the row matches the live grid and Release is offered.
    dock(row({ grid_owner: "kb-term", cols: 54, rows: 23 }), () => MEASURE, { grid: { cols: 54, rows: 23 } });
    expect(releaseAction()).not.toBeNull();
  });

  it("PHUI-TERM: the dock has no head row: no Fit, Release, grid chip or switch row in the flow (they moved to More)", () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    for (const id of ["kb-drive-fit", "kb-drive-release", "kb-drive-grid-chip"]) expect(maybeById(m!.host, id), id).toBeNull();
    expect(m!.host.querySelector(".kb-drive__head, .kb-drive__direct")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-keybar")).not.toBeNull();
    // ...and the registry offers both verbs (the More sheet's rows).
    expect(more.get().grid).toBeDefined();
    expect(releaseAction()).not.toBeNull();
  });

  it("the row order, top to bottom: guard line, quick replies, keys, composer (Type directly is a key, not a row)", () => {
    dock(row({ session_id: null }));
    const dockEl = byId(m!.host, "kb-drive");
    const kids = [...dockEl.children].map((e) => e.className.split(" ")[0]);
    const iGuard = kids.indexOf("kb-drive__guard-slot");
    const iReplies = kids.indexOf("kb-drive__replies-slot");
    const iKeys = kids.indexOf("kb-drive__keybar-wrap");
    const iComposer = kids.indexOf("kb-drive__composer");
    expect(iGuard).toBeGreaterThanOrEqual(0);
    expect(iGuard).toBeLessThan(iReplies);
    expect(iReplies).toBeLessThan(iKeys);
    expect(iKeys).toBeLessThan(iComposer);
    // The unbound guard text lands in the guard slot, the replies in theirs.
    expect(dockEl.querySelector(".kb-drive__guard-slot")!.textContent).toBe("No session bound: Enter is disabled");
    expect(dockEl.querySelector(".kb-drive__replies-slot [data-testid='kb-drive-replies']")).not.toBeNull();
  });

  it("sends nothing when the screen cannot be measured", async () => {
    dock(row(), () => null);
    await fit();
    expect(rig.calls).toHaveLength(0);
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Cannot measure the screen yet.");
  });

  it("measures the view at rest: the line of an earlier answer is gone before the screen is read", async () => {
    // The line is in flow above the keys: a view read with it showing is one line short.
    const lineShown: boolean[] = [];
    let ready = false;
    dock(row(), () => {
      lineShown.push(maybeById(m!.host, "kb-drive-caption") !== null);
      return ready ? MEASURE : null;
    });
    await fit();
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Cannot measure the screen yet.");
    ready = true;
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    await fit();
    expect(lineShown).toEqual([false, false]);
    expect(rig.calls[0].json).toMatchObject({ cols: 54, rows: 23 });
  });

  it("with the composer, an accepted fit's line lets go by itself (it takes a line from the fitted view); a refusal stays", async () => {
    vi.useFakeTimers();
    try {
      rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
      dock(row());
      await fit();
      expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Grid set to 54x23.");
      act(() => {
        vi.advanceTimersByTime(GUARD_LINE_MS - 1);
      });
      expect(maybeById(m!.host, "kb-drive-caption")).not.toBeNull();
      act(() => {
        vi.advanceTimersByTime(1);
      });
      expect(maybeById(m!.host, "kb-drive-caption")).toBeNull();

      rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
      await fit();
      act(() => {
        vi.advanceTimersByTime(GUARD_LINE_MS * 2);
      });
      expect(byId(m!.host, "kb-drive-caption").textContent).toBe("grid is owned by desk-1");
    } finally {
      vi.useRealTimers();
    }
  });

  it("nothing but the explicit action resizes: mounting, focusing and typing send no take-size or resize", async () => {
    dock(row());
    const ta = byId(m!.host, "kb-drive-input") as HTMLTextAreaElement;
    ta.focus();
    ta.dispatchEvent(new FocusEvent("focus"));
    ta.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
    typeInto(ta, "half a message");
    window.dispatchEvent(new Event("resize"));
    (window.visualViewport ?? window).dispatchEvent(new Event("resize"));
    await settle();
    expect(rig.calls).toHaveLength(0);
  });
});

describe("DriveDock: the fit is kept", () => {
  it("from an accepted press until the grid is released; a refused one keeps nothing", async () => {
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "grid is owned by desk-1" });
    dock(row({ grid_owner: "kb-term" }));
    await fit();
    expect(keptFit("abcd1234")).toBeNull();
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    await fit();
    expect(keptFit("abcd1234")).toEqual({ width: MEASURE.visibleWidth, height: MEASURE.visibleHeight });
    act(() => releaseAction()!());
    await settle(10);
    expect(keptFit("abcd1234")).toBeNull();
  });
});

describe("DriveDock: Fit to phone while the list cannot name the owner", () => {
  const OLD = { cols: 120, rows: 40 };
  /** What MEASURE is fitted to. */
  const FITTED = { cols: 54, rows: 23 };

  /** The dock as the panel draws it again with every grid the stream shows; the list row stays the OLD grid's. */
  function streamed(): (grid: { cols: number; rows: number }, ownerKnown?: boolean) => void {
    const qc = seededClient();
    const tree = (grid: { cols: number; rows: number }, ownerKnown: boolean) => (
      <QueryClientProvider client={qc}>
        <MoreActionsContext.Provider value={more}>
          <DriveDock termId="abcd1234" harness="omp" viewer={null} row={row(OLD)} measure={() => MEASURE} grid={grid} ownerKnown={ownerKnown} />
        </MoreActionsContext.Provider>
      </QueryClientProvider>
    );
    m = mount(tree(OLD, true));
    return (grid, ownerKnown = true) => act(() => m!.root.render(tree(grid, ownerKnown)));
  }

  it("asks first, as for another owner: no row, or a row of another grid; a refusal sends nothing", async () => {
    confirmMock.mockResolvedValue(false);
    for (const r of [undefined, row(OLD)]) {
      confirmMock.mockClear();
      dock(r, () => MEASURE, { grid: FITTED });
      await fit();
      expect(confirmMock).toHaveBeenCalledTimes(1);
      expect(rig.calls).toHaveLength(0);
      m!.unmount();
    }
    m = null;
  });

  it("a second Fit does not ask while the live grid is the one this dock just took", async () => {
    const show = streamed();
    rig.reply(200, { ...FITTED, owner: "kb-term" });
    await fit();
    show(FITTED);
    await fit();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size", "/api/terms/abcd1234/take-size"]);
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("asks again once somebody else resized the session, also when the grid comes back to the same size", async () => {
    const show = streamed();
    rig.reply(200, { ...FITTED, owner: "kb-term" });
    await fit();
    show(FITTED);
    show({ cols: 100, rows: 30 });
    show(FITTED);
    await fit();
    expect(confirmMock).toHaveBeenCalledTimes(1);
  });

  it("asks again after the stream was not live: nobody saw who took the grid meanwhile", async () => {
    const show = streamed();
    rig.reply(200, { ...FITTED, owner: "kb-term" });
    await fit();
    show(FITTED);
    show(FITTED, false);
    show(FITTED);
    await fit();
    expect(confirmMock).toHaveBeenCalledTimes(1);
  });
});

describe("DriveDock: composition", () => {
  it("passes the pane's bracketed-paste flag to the composer", async () => {
    dock(row({ bracket_paste_flag: false }));
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "a\nb");
    click(byId(m!.host, "kb-drive-send"));
    await settle();
    expect(rig.calls).toHaveLength(0);
  });

  it("an unbound terminal says Enter is disabled", () => {
    dock(row({ session_id: null }));
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("No session bound: Enter is disabled");
  });

  it("has no choice bar while nothing is blocked", () => {
    dock(row());
    expect(maybeById(m!.host, "kb-drive-choicebar")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-keybar")).not.toBeNull();
  });
});

// BPHONE (e): while the stream is not live nobody can vouch for an owner.
describe("DriveDock: the owner while not live", () => {
  const GRID = { cols: 120, rows: 40 };

  it("ownerKnown=false: Release is not offered", () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 } as Partial<TermRow>), () => MEASURE, { grid: GRID, ownerKnown: false });
    expect(releaseAction()).toBeNull();
    expect(more.get().grid).toBeDefined();
  });

  it("ownerKnown defaults to true: a web-owned grid still offers Release", () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 } as Partial<TermRow>), () => MEASURE, { grid: GRID });
    expect(releaseAction()).not.toBeNull();
  });
});

function mkDirect(): DirectInput {
  const line = createDirectLine();
  return { send: vi.fn(() => true), mods: createStickyMods(() => 0), appCursor: () => false, harness: "omp", confirm: null, line };
}

describe("DriveDock PHIN3: the direct-typing opt-out", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  afterEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  const toggle = (): HTMLElement => byId(m!.host, "kb-drive-direct-toggle");

  it("default on: Type directly is pressed, flips off on a tap (stored 0) and back, never moves focus", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    expect(toggle().getAttribute("aria-label")).toBe("Type directly in the terminal");
    expect(toggle().getAttribute("aria-pressed")).toBe("true");
    const ev = tap(toggle());
    expect(ev.defaultPrevented).toBe(true);
    expect(toggle().getAttribute("aria-label")).toBe("Type directly in the terminal");
    expect(toggle().getAttribute("aria-pressed")).toBe("false");
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("0");
    expect(document.activeElement).toBe(ta);
    tap(toggle());
    expect(toggle().getAttribute("aria-pressed")).toBe("true");
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBeNull();
    ta.remove();
  });

  it("PHONEMIN2: three honest states - on and effective, off, and on but direct typing not available", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(toggle().getAttribute("data-direct")).toBe("on");
    expect(toggle().getAttribute("aria-pressed")).toBe("true");
    m!.unmount();
    setPhoneDirectPref(false);
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(toggle().getAttribute("data-direct")).toBe("off");
    expect(toggle().getAttribute("aria-pressed")).toBe("false");
    m!.unmount();
    setPhoneDirectPref(true);
    // pref on, no DirectInputContext (no sendInput, or not Watch): the inline composer is what shows
    dock(row());
    expect(toggle().getAttribute("data-direct")).toBe("paused");
    expect(toggle().getAttribute("aria-pressed")).toBe("false");
    expect(maybeById(m!.host, "kb-drive-composer")).not.toBeNull();
    // a tap still opts out
    tap(toggle());
    expect(toggle().getAttribute("data-direct")).toBe("off");
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("0");
  });

  it("is a key of the key bar, pinned left (never a row of the dock)", () => {
    dock(row(), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    const bar = byId(m!.host, "kb-drive-keybar");
    expect(bar.firstElementChild).toBe(toggle());
    expect(m!.host.querySelector(".kb-drive__direct, .kb-drive__head")).toBeNull();
  });

  it("pref on but the proxy not effective (no context): the inline composer stays, no Long key", () => {
    dock(row());
    expect(maybeById(m!.host, "kb-drive-composer")).not.toBeNull();
    expect(maybeById(m!.host, "kb-drive-key-long")).toBeNull();
  });

  it("direct off: inline composer, no Long key", () => {
    setPhoneDirectPref(false);
    dock(row());
    expect(maybeById(m!.host, "kb-drive-composer")).not.toBeNull();
    expect(maybeById(m!.host, "kb-drive-key-long")).toBeNull();
  });
});

describe("DriveDock ATTACH: files and the clipboard while typing goes straight into the terminal", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  afterEach(() => {
    Reflect.deleteProperty(navigator, "clipboard");
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  const clipboard = (read: () => Promise<unknown>): void => void Object.defineProperty(navigator, "clipboard", { value: { read }, configurable: true });
  const holds = (type: string, blob: Blob) => async () => [{ types: [type], getType: async () => blob }];
  const pasteKey = (): Event => tap(byId(m!.host, "kb-drive-key-paste"));
  const said = (): string | null => maybeById(m!.host, "kb-drive-caption")?.textContent ?? null;

  it("the paperclip opens the files; what is chosen is written on the prompt and the dock says so", async () => {
    rig.reply(200, answered("p.png", "image"));
    dock(row(), () => MEASURE, { direct: mkDirect() });
    const input = byId(m!.host, "kb-drive-key-file") as HTMLInputElement;
    const opened = vi.spyOn(input, "click");
    expect(tap(byId(m!.host, "kb-drive-key-attach")).defaultPrevented).toBe(true);
    expect(opened).toHaveBeenCalledTimes(1);
    expect(input.multiple).toBe(true);
    choose("kb-drive-key-file", picture());
    await until(() => expect(said()).toBe("p.png is on the prompt. Type your message, then send."));
    expect(rig.urls()).toEqual([UPLOAD, PASTE]);
    expect(rig.calls[1].json?.text).toBe("/up/p.png ");
  });

  it("Paste writes the clipboard's text and sends nothing", async () => {
    clipboard(holds("text/plain", { text: async () => "from the clipboard" } as Blob));
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(pasteKey().defaultPrevented).toBe(true);
    await until(() => expect(rig.urls()).toEqual([PASTE]));
    expect(rig.calls[0].json?.text).toBe("from the clipboard");
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
  });

  it.each(["claude", "omp"])("Paste writes no text while %s asks, and writes it once the answer is given", async (harness) => {
    clipboard(holds("text/plain", { text: async () => "from the clipboard" } as Blob));
    const qc = dock(row({ harness }), () => MEASURE, { direct: mkDirect(), harness });
    act(() => void qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "sid-1", harness, term: "abcd1234", blocked: true }]));
    rig.reply(200, ASKING);
    pasteKey();
    await until(() => expect(said()).toBe("The agent waits for your answer. Nothing was pasted."));
    expect(rig.urls()).not.toContain(PASTE);
    act(() => void qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "sid-1", harness, term: "abcd1234", blocked: false }]));
    pasteKey();
    await until(() => expect(rig.urls().at(-1)).toBe(PASTE));
    expect(rig.urls().filter((u) => u === PASTE)).toHaveLength(1);
  });

  it.each(["claude", "omp"])("Paste uploads a picture while %s asks, and does not write it", async (harness) => {
    rig.reply(200, answered("p.png", "image"));
    rig.reply(200, ASKING);
    clipboard(holds("image/png", picture()));
    const qc = dock(row({ harness }), () => MEASURE, { direct: mkDirect(), harness });
    act(() => void qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "sid-1", harness, term: "abcd1234", blocked: true }]));
    pasteKey();
    await until(() => expect(peekToasts().map((t) => t.msg)).toEqual(["Uploaded. The agent waits for your answer."]));
    expect(rig.urls()[0]).toMatch(/\/files\?name=/);
    expect(rig.urls()).not.toContain(PASTE);
  });

  it.each(["claude", "omp"])("Paste writes when the daemon looks and finds that %s asks no more", async (harness) => {
    clipboard(holds("text/plain", { text: async () => "from the clipboard" } as Blob));
    const qc = dock(row({ harness }), () => MEASURE, { direct: mkDirect(), harness });
    act(() => void qc.setQueryData(LIVE_SESSIONS_KEY, [{ session_id: "sid-1", harness, term: "abcd1234", blocked: true }]));
    rig.reply(200, INPUT_BOX);
    rig.reply(200, { sessions: [{ session_id: "sid-1", harness, term: "abcd1234", state: "working", blocked: false }] });
    pasteKey();
    await until(() => expect(rig.urls()).toEqual(["/api/terms/abcd1234/read", "/api/sessions/live-status", PASTE]));
  });

  it("Paste uploads the clipboard's picture", async () => {
    rig.reply(200, answered("p.png", "image"));
    clipboard(holds("image/png", picture()));
    dock(row(), () => MEASURE, { direct: mkDirect() });
    pasteKey();
    await until(() => expect(rig.urls()).toHaveLength(2));
    expect(rig.urls()[0]).toMatch(/\/files\?name=screenshot-\d{6}\.png$/);
    expect(rig.calls[1].json?.text).toBe("/up/p.png ");
  });

  it("an empty clipboard is said; one that may not be read opens the message, with the field ready for a paste", async () => {
    clipboard(async () => []);
    dock(row(), () => MEASURE, { direct: mkDirect() });
    pasteKey();
    await until(() => expect(said()).toBe("There is nothing to paste."));
    clipboard(async () => {
      throw new DOMException("no", "NotAllowedError");
    });
    pasteKey();
    await until(() => expect(maybeById(m!.host, "kb-drive-long")).not.toBeNull());
    expect(said()).toBe("Paste here");
    await until(() => expect(document.activeElement).toBe(byId(m!.host, "kb-drive-input")));
    expect(rig.calls).toHaveLength(0);
  });

  it("with the composer on the page there is one paperclip, the composer's", () => {
    dock(row());
    expect(maybeById(m!.host, "kb-drive-key-attach")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-key-paste")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-key-file")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-attach")).not.toBeNull();
  });

  it("a Long message opened meanwhile waits for the files, also when it is closed and opened again, and names them", async () => {
    let land: () => void = () => {};
    setUploadTransport(
      () => new Promise((res) => (land = () => res({ status: 200, statusText: "OK", text: JSON.stringify(answered("p.png", "image")) }))),
    );
    dock(row(), () => MEASURE, { direct: mkDirect() });
    choose("kb-drive-key-file", picture());
    const send = (): HTMLButtonElement => byId(m!.host, "kb-drive-send") as HTMLButtonElement;
    for (let i = 0; i < 2; i += 1) {
      tap(byId(m!.host, "kb-drive-key-long"));
      expect(send().disabled).toBe(true);
      if (i === 0) tap(byId(m!.host, "kb-drive-key-long"));
    }
    land();
    await until(() => expect(rig.urls()).toEqual([PASTE]));
    await until(() => expect(send().disabled).toBe(false));
    await until(() => expect(byId(m!.host, "kb-drive-chip").textContent).toBe("p.png"));
  });

  it("files pasted into the grid's own input go the same way", async () => {
    rig.reply(200, answered("p.png", "image"));
    const attachRef: { current: ((files: File[]) => void) | null } = { current: null };
    dock(row(), () => MEASURE, { direct: mkDirect(), attachRef });
    act(() => attachRef.current!([picture()]));
    await until(() => expect(rig.urls()).toEqual([UPLOAD, PASTE]));
    m!.unmount();
    m = null;
    expect(attachRef.current).toBeNull();
  });
});

describe("DriveDock PHIN3: the Long message sheet", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  afterEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  const longKey = (): HTMLElement => byId(m!.host, "kb-drive-key-long");

  it("direct effective: no inline composer; the Long key opens the composer in a sheet", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(maybeById(m!.host, "kb-drive-composer")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    const ev = tap(longKey());
    expect(ev.defaultPrevented).toBe(true);
    const sheet = byId(m!.host, "kb-drive-long");
    expect(sheet.contains(byId(m!.host, "kb-drive-composer"))).toBe(true);
    expect(maybeById(sheet, "kb-drive-send")).not.toBeNull();
    expect(maybeById(sheet, "kb-drive-attach")).not.toBeNull();
    // Quick replies are reachable here: the inline composer is gone, so the sheet is their only home.
    expect(maybeById(sheet, "kb-drive-reply-0")).not.toBeNull();
  });

  it("the draft survives close and reopen", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    tap(longKey());
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "half a thought");
    press(byId(m!.host, "kb-drive-long-close"));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    tap(longKey());
    expect((byId(m!.host, "kb-drive-input") as HTMLTextAreaElement).value).toBe("half a thought");
  });

  it("Escape and the scrim close it", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    tap(longKey());
    act(() => {
      byId(m!.host, "kb-drive-long").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    tap(longKey());
    press(byId(m!.host, "kb-drive-long-scrim"));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
  });

  it("Send pastes once over REST (the paste rules), then the sheet closes and the draft is empty", async () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    tap(longKey());
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "hello there");
    click(byId(m!.host, "kb-drive-send"));
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    tap(longKey());
    expect((byId(m!.host, "kb-drive-input") as HTMLTextAreaElement).value).toBe("");
  });

  it("PHONEMIN2: an attach inside the sheet leaves it open (path pasted); a send closes it", async () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    tap(longKey());
    rig.reply(200, answered("p.png", "image"));
    choose("kb-drive-file", picture());
    await until(() => expect(rig.urls()).toEqual([UPLOAD, PASTE]));
    expect(rig.calls[1].json?.text).toBe("/up/p.png ");
    await until(() => expect((byId(m!.host, "kb-drive-send") as HTMLButtonElement).disabled).toBe(false));
    expect(maybeById(m!.host, "kb-drive-long")).not.toBeNull();
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "now the text");
    click(byId(m!.host, "kb-drive-send"));
    await settle(12);
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
  });

  it("PHONEMIN2: the sheet's height room (--kb-drive-long-room) is set while it is open and removed on close", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    const dockEl = byId(m!.host, "kb-drive");
    expect(dockEl.style.getPropertyValue("--kb-drive-long-room")).toBe("");
    tap(longKey());
    expect(dockEl.style.getPropertyValue("--kb-drive-long-room")).toMatch(/^\d+px$/);
    press(byId(m!.host, "kb-drive-long-close"));
    expect(dockEl.style.getPropertyValue("--kb-drive-long-room")).toBe("");
  });

  it("a multi-line message without bracketed paste is refused as ever (zero requests, sheet stays)", async () => {
    dock(row({ bracket_paste_flag: false }), () => MEASURE, { direct: mkDirect() });
    tap(longKey());
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "a\nb");
    click(byId(m!.host, "kb-drive-send"));
    await settle();
    expect(rig.calls).toHaveLength(0);
    expect(maybeById(m!.host, "kb-drive-long")).not.toBeNull();
  });

  it("the sheet goes away when the proxy stops being effective", () => {
    const qc = new QueryClient();
    const direct = mkDirect();
    const tree = (d: DirectInput | null) => (
      <QueryClientProvider client={qc}>
        <DirectInputContext.Provider value={d}>
          <DriveDock termId="abcd1234" harness="omp" viewer={null} row={row()} measure={() => MEASURE} />
        </DirectInputContext.Provider>
      </QueryClientProvider>
    );
    m = mount(tree(direct));
    tap(longKey());
    expect(maybeById(m!.host, "kb-drive-long")).not.toBeNull();
    act(() => m!.root.render(tree(null)));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-composer")).not.toBeNull();
    // and it does not pop back open when the proxy returns
    act(() => m!.root.render(tree(direct)));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
  });
});

// PHUI-TERM: with direct typing there is no composer to hold a key's answer: the dock's guard line shows it.
describe("DriveDock PHUI-TERM: the guard line in direct typing", () => {
  beforeEach(() => {
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });
  afterEach(() => {
    vi.useRealTimers();
    window.localStorage.clear();
    resetPhoneDirectPrefForTest();
  });

  it("a tapped Ctrl-C says to hold it, above the keys, as a status; it clears by itself", () => {
    vi.useFakeTimers();
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(maybeById(m!.host, "kb-drive-caption")).toBeNull();
    press(byId(m!.host, "kb-drive-key-C-c"), "pointerdown");
    press(byId(m!.host, "kb-drive-key-C-c"), "pointerup");
    const g = byId(m!.host, "kb-drive-caption");
    expect(g.textContent).toBe("Hold to send Ctrl-C");
    expect(g.getAttribute("role")).toBe("status");
    expect(g.getAttribute("title")).toBeNull();
    // Above the key bar, in the dock's own flow order.
    expect(g.compareDocumentPosition(byId(m!.host, "kb-drive-keybar")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    act(() => {
      vi.advanceTimersByTime(GUARD_LINE_MS - 1);
    });
    expect(maybeById(m!.host, "kb-drive-caption")).not.toBeNull();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(maybeById(m!.host, "kb-drive-caption")).toBeNull();
  });
  it("PHUIPOL2: while the Long message sheet is open exactly one caption renders (the composer's), and one with it closed", () => {
    vi.useFakeTimers();
    dock(row(), () => MEASURE, { direct: mkDirect() });
    press(byId(m!.host, "kb-drive-key-C-c"), "pointerdown");
    press(byId(m!.host, "kb-drive-key-C-c"), "pointerup");
    const all = (): HTMLElement[] => [...m!.host.querySelectorAll<HTMLElement>('[data-testid="kb-drive-caption"]')];
    expect(all()).toHaveLength(1);
    tap(byId(m!.host, "kb-drive-key-long"));
    expect(maybeById(m!.host, "kb-drive-long")).not.toBeNull();
    expect(all()).toHaveLength(1);
    expect(all()[0]!.textContent).toBe("Hold to send Ctrl-C");
    press(byId(m!.host, "kb-drive-long-close"));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    expect(all()).toHaveLength(1);
  });
});
