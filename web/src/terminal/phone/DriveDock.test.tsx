// @vitest-environment jsdom
// T18 — the dock: "Fit to phone" is the ONLY thing that resizes the pty, and it
// asks first only when another viewer owns the grid.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRow } from "../../api/terms";
import { DriveDock } from "./DriveDock";
import { effectiveBody } from "../commands/settings/commandsFake.testkit";
import { EMPTY_OVERLAY } from "../commands/settings/overlayOps";
import { TERM_COMMANDS_KEY } from "../commands/settings/useTermCommands";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { DirectInputContext, type DirectInput } from "./directInput";
import { createDirectLine } from "./directLine";
import { createStickyMods } from "./stickyMods";
import type { ConfirmFn } from "./driveApi";
import type { PhoneMeasure } from "./fitPhone";
import { byId, click, maybeById, mount, press, rigFetch, settle, typeInto, type FetchRig, type Mounted } from "./driveTestkit";

const confirmMock = vi.fn<ConfirmFn>(async () => true);
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirmMock }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

let m: Mounted | null = null;
let rig: FetchRig;

beforeEach(() => {
  rig = rigFetch();
  confirmMock.mockReset();
  confirmMock.mockResolvedValue(true);
});

afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
});

const MEASURE: PhoneMeasure = { visibleWidth: 390, visibleHeight: 400, cellWidth: 7.2, cellHeight: 17 };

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
    compact?: boolean;
    ownerKnown?: boolean;
    /** PHIN3: the direct-typing context the panel provides while the proxy is effective. */
    direct?: DirectInput | null;
  } = {},
) {
  const qc = seededClient();
  const { direct = null, ...props } = extra;
  m = mount(
    <QueryClientProvider client={qc}>
      <DirectInputContext.Provider value={direct}>
        <DriveDock termId="abcd1234" harness="omp" viewer="ws-abc1234567" row={r} measure={measure} {...props} />
      </DirectInputContext.Provider>
    </QueryClientProvider>,
  );
}

const fit = async (): Promise<void> => {
  click(byId(m!.host, "kb-drive-fit"));
  await settle(10);
};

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

  it("does not ask when the web already owns the grid, and the chip names the REAL grid and owner", async () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    expect(byId(m!.host, "kb-drive-grid-chip").textContent).toBe("120x40 · web");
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

  it("Release is shown only for owner kb-term, next to Fit, and posts release-size with an empty body", async () => {
    dock(row({ grid_owner: "local:9" }));
    expect(maybeById(m!.host, "kb-drive-release")).toBeNull();
    m!.unmount();
    dock(row({ grid_owner: "kb-term" }));
    click(byId(m!.host, "kb-drive-release"));
    await settle(10);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/release-size"]);
    expect(rig.calls[0].json).toEqual({});
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Released the grid.");
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("the runner's named owner outranks a list that cannot say (no row): Release shows, and a take reports it", async () => {
    dock(undefined, () => MEASURE, { ownerHint: { owner: "kb-term" } });
    expect(maybeById(m!.host, "kb-drive-release")).not.toBeNull();
    m!.unmount();
    const seen: Array<string | null> = [];
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    dock(row(), () => MEASURE, { onOwner: (o) => seen.push(o) });
    await fit();
    expect(seen).toEqual(["kb-term"]);
  });

  it("W6b: the chip is the desktop chip's words (one helper): free, a local attach, and no suffix while the row is behind the live grid", () => {
    dock(row({ cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    expect(byId(m!.host, "kb-drive-grid-chip").textContent).toBe("120x40 · free");
    m!.unmount();
    dock(row({ grid_owner: "local:9", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    expect(byId(m!.host, "kb-drive-grid-chip").textContent).toBe("120x40 · local attach");
    m!.unmount();
    // Another viewer took 54x23; the list row still describes 120x40.
    dock(row({ grid_owner: null, cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 54, rows: 23 } });
    expect(byId(m!.host, "kb-drive-grid-chip").textContent).toBe("54x23 · checking");
  });

  it("FUMINPHONE: while the owner is unknown the chip says so and Release stays hidden until the row is vouched", () => {
    // The row still describes 120x40 and says the web owns it; the live grid is 54x23.
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 54, rows: 23 } });
    const chip = byId(m!.host, "kb-drive-grid-chip");
    expect(chip.textContent).toBe("54x23 · checking");
    expect(chip.getAttribute("data-owner")).toBe("checking");
    expect(maybeById(m!.host, "kb-drive-release")).toBeNull();
    m!.unmount();
    // No row at all (the list has not loaded): unknown as well.
    dock(undefined, () => MEASURE, { grid: { cols: 54, rows: 23 } });
    expect(byId(m!.host, "kb-drive-grid-chip").textContent).toBe("54x23 · checking");
    expect(maybeById(m!.host, "kb-drive-release")).toBeNull();
    m!.unmount();
    // Vouched: the row matches the live grid, the chip names the owner and Release shows.
    dock(row({ grid_owner: "kb-term", cols: 54, rows: 23 }), () => MEASURE, { grid: { cols: 54, rows: 23 } });
    expect(byId(m!.host, "kb-drive-grid-chip").textContent).toBe("54x23 · web");
    expect(maybeById(m!.host, "kb-drive-release")).not.toBeNull();
  });

  it("no chip before the live grid is known", () => {
    dock(row());
    expect(maybeById(m!.host, "kb-drive-grid-chip")).toBeNull();
  });

  it("W6f: in full screen the grid-controls row folds away; keys and composer stay", () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 }), () => MEASURE, { grid: { cols: 120, rows: 40 }, compact: true });
    expect(maybeById(m!.host, "kb-drive-fit")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-release")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-grid-chip")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-keybar")).not.toBeNull();
    m!.unmount();
    dock(row(), () => MEASURE, { compact: false });
    expect(maybeById(m!.host, "kb-drive-fit")).not.toBeNull();
  });

  it("sends nothing when the screen cannot be measured", async () => {
    dock(row(), () => null);
    await fit();
    expect(rig.calls).toHaveLength(0);
    expect(byId(m!.host, "kb-drive-caption").textContent).toBe("Cannot measure the screen yet.");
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
describe("DriveDock: the owner chip while not live", () => {
  const GRID = { cols: 120, rows: 40 };

  it("ownerKnown=false: the chip says the size only, marked unknown, and Release is not offered", () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 } as Partial<TermRow>), () => MEASURE, { grid: GRID, ownerKnown: false });
    const chip = byId(m!.host, "kb-drive-grid-chip");
    expect(chip.textContent).toBe("120x40");
    expect(chip.getAttribute("data-owner")).toBe("unknown");
    expect(maybeById(m!.host, "kb-drive-release")).toBeNull();
  });

  it("ownerKnown defaults to true: a web-owned grid still offers Release and names its owner", () => {
    dock(row({ grid_owner: "kb-term", cols: 120, rows: 40 } as Partial<TermRow>), () => MEASURE, { grid: GRID });
    expect(byId(m!.host, "kb-drive-grid-chip").getAttribute("data-owner")).toBe("web");
    expect(maybeById(m!.host, "kb-drive-release")).not.toBeNull();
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

  it("default on: says Use composer, flips off on pointerdown (stored 0) and back, never moves focus", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    expect(toggle().textContent).toBe("Use composer");
    expect(toggle().getAttribute("aria-label")).toBe("Use the message composer");
    expect(toggle().getAttribute("aria-pressed")).toBe("true");
    const ev = press(toggle());
    expect(ev.defaultPrevented).toBe(true);
    expect(toggle().textContent).toBe("Type directly");
    expect(toggle().getAttribute("aria-label")).toBe("Type directly in the terminal");
    expect(toggle().getAttribute("aria-pressed")).toBe("false");
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("0");
    expect(document.activeElement).toBe(ta);
    press(toggle());
    expect(toggle().textContent).toBe("Use composer");
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBeNull();
    ta.remove();
  });

  it("PHONEMIN2: three honest labels - on and effective, off, and on but direct typing not available", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(toggle().textContent).toBe("Use composer");
    expect(toggle().getAttribute("aria-pressed")).toBe("true");
    m!.unmount();
    setPhoneDirectPref(false);
    dock(row(), () => MEASURE, { direct: mkDirect() });
    expect(toggle().textContent).toBe("Type directly");
    expect(toggle().getAttribute("aria-pressed")).toBe("false");
    m!.unmount();
    setPhoneDirectPref(true);
    // pref on, no DirectInputContext (no sendInput, or not Watch): the inline composer is what shows
    dock(row());
    expect(toggle().textContent).toBe("Direct paused");
    expect(toggle().getAttribute("aria-pressed")).toBe("false");
    expect(toggle().getAttribute("aria-label")).toBe("Direct typing is on but not available now. Tap to use the composer");
    expect(maybeById(m!.host, "kb-drive-composer")).not.toBeNull();
    // a tap still opts out
    press(toggle());
    expect(toggle().textContent).toBe("Type directly");
    expect(window.localStorage.getItem("kb.term.phoneDirect")).toBe("0");
  });

  it("sits inline in the head row (a child of the row that holds Fit), never a row of its own", () => {
    dock(row(), () => MEASURE, { grid: { cols: 120, rows: 40 } });
    const head = byId(m!.host, "kb-drive-fit").parentElement!;
    expect(head.classList.contains("kb-drive__head")).toBe(true);
    expect(toggle().parentElement).toBe(head);
    expect(m!.host.querySelector(".kb-drive__direct")).toBeNull();
  });

  it("is also shown in compact (full screen) mode", () => {
    dock(row(), () => MEASURE, { compact: true });
    expect(maybeById(m!.host, "kb-drive-fit")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-direct-toggle")).not.toBeNull();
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
    const ev = press(longKey());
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
    press(longKey());
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "half a thought");
    press(byId(m!.host, "kb-drive-long-close"));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    press(longKey());
    expect((byId(m!.host, "kb-drive-input") as HTMLTextAreaElement).value).toBe("half a thought");
  });

  it("Escape and the scrim close it", () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    press(longKey());
    act(() => {
      byId(m!.host, "kb-drive-long").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    press(longKey());
    press(byId(m!.host, "kb-drive-long-scrim"));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
  });

  it("Send pastes once over REST (the paste rules), then the sheet closes and the draft is empty", async () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    press(longKey());
    typeInto(byId(m!.host, "kb-drive-input") as HTMLTextAreaElement, "hello there");
    click(byId(m!.host, "kb-drive-send"));
    await settle();
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/paste"]);
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    press(longKey());
    expect((byId(m!.host, "kb-drive-input") as HTMLTextAreaElement).value).toBe("");
  });

  it("PHONEMIN2: an attach inside the sheet leaves it open (path pasted); a send closes it", async () => {
    dock(row(), () => MEASURE, { direct: mkDirect() });
    press(longKey());
    rig.reply(200, { path: "/run/kb-term/s/abcd1234/up/x.png", bytes: 16, mime: "image/png", sha256: "0123456789abcdef".repeat(4) });
    const el = byId(m!.host, "kb-drive-file") as HTMLInputElement;
    Object.defineProperty(el, "files", { value: [new File([new Uint8Array(16)], "p.png", { type: "image/png" })], configurable: true });
    el.dispatchEvent(new Event("change", { bubbles: true }));
    await settle(12);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/upload", "/api/terms/abcd1234/paste"]);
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
    press(longKey());
    expect(dockEl.style.getPropertyValue("--kb-drive-long-room")).toMatch(/^\d+px$/);
    press(byId(m!.host, "kb-drive-long-close"));
    expect(dockEl.style.getPropertyValue("--kb-drive-long-room")).toBe("");
  });

  it("a multi-line message without bracketed paste is refused as ever (zero requests, sheet stays)", async () => {
    dock(row({ bracket_paste_flag: false }), () => MEASURE, { direct: mkDirect() });
    press(longKey());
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
    press(longKey());
    expect(maybeById(m!.host, "kb-drive-long")).not.toBeNull();
    act(() => m!.root.render(tree(null)));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
    expect(maybeById(m!.host, "kb-drive-composer")).not.toBeNull();
    // and it does not pop back open when the proxy returns
    act(() => m!.root.render(tree(direct)));
    expect(maybeById(m!.host, "kb-drive-long")).toBeNull();
  });
});
