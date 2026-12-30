// @vitest-environment jsdom
// FUTERMFULL — the phone mount of the panel: the sheet's full detent is the whole
// dynamic viewport, and the Sheet's own title is name-only (the phone bar carries
// the visible one). The engine, the session and the phone view are faked.

import { act } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => true, usePhonePanel: () => true }));
// BPHONE: what the panel hands the dock, and the callbacks it gave the session.
const seam = vi.hoisted(() => ({
  dockProps: [] as Array<{ ownerKnown?: boolean }>,
  phoneProps: [] as Array<Record<string, unknown>>,
  onState: null as null | ((s: Record<string, unknown>) => void),
}));

vi.mock("@xterm/xterm", () => ({ Terminal: class {} }));
vi.mock("@xterm/addon-image", () => ({ ImageAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class {} }));
vi.mock("@xterm/addon-unicode-graphemes", () => ({ UnicodeGraphemesAddon: class {} }));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("./session", async () => {
  const { FakeTermSession } = await import("./session.testkit");
  return {
    TermSession: class extends FakeTermSession {
      constructor(opts: { callbacks: { onState: (s: Record<string, unknown>) => void } }) {
        super();
        seam.onState = opts.callbacks.onState;
      }
      sendInput(d: string): boolean {
        live.sent.push(d);
        return true;
      }
    },
  };
});
const live = vi.hoisted(() => ({ rows: [] as Array<Record<string, unknown>>, sent: [] as string[] }));
vi.mock("../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../hooks/useLiveSessions")>()),
  useLiveSessions: () => ({ rows: live.rows, loading: false }),
}));
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: [], isLoading: false }), isHeldTerm: () => false }));
vi.mock("./phone/PhoneTerminal", () => ({
  PhoneTerminal: (p: {
    onClose?: () => void;
    onStreamEl?: (el: HTMLElement | null) => void;
    renderDrive?: (api: { measure: () => null; fullscreen: boolean }) => unknown;
  }) => {
    seam.phoneProps.push(p as Record<string, unknown>);
    return (
    <div data-testid="phone-stub" ref={p.onStreamEl}>
      <button type="button" data-testid="kb-term-close" onClick={p.onClose} />
      {p.renderDrive?.({ measure: () => null, fullscreen: false }) as never}
    </div>
    );
  },
  attachTerm: () => {},
}));
vi.mock("./phone/DriveDock", () => ({
  DriveDock: (p: { ownerKnown?: boolean }) => {
    seam.dockProps.push(p);
    return null;
  },
}));
vi.mock("./gfx", () => ({ attachGfx: () => ({}) }));
vi.mock("./Lightbox", () => ({ Lightbox: () => null }));

import { TerminalPanel } from "./TerminalPanel";
import { clearPool } from "./enginePool";
import type { MoreItem } from "./phone/moreItem";
import { resetTermStylesForTest, terminalKind } from "./termStyles";

let root: Root | null = null;
let host: HTMLElement | null = null;

beforeEach(clearPool);

afterEach(() => {
  act(() => root?.unmount());
  clearPool();
  host?.remove();
  host = root = null;
  document.body.style.overflow = "";
});

describe("phone sheet", () => {
  it("opens at the whole dynamic viewport (--sheet-h 100dvh) with a name-only title", () => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" />
        </QueryClientProvider>,
      ),
    );
    const sheet = document.querySelector("[data-kb-sheet]") as HTMLElement;
    expect(sheet.style.getPropertyValue("--sheet-h")).toBe("100dvh");
    const title = sheet.querySelector(".kb-sheet__title") as HTMLElement;
    expect(title.className).toContain("kb-sheet__title--sr");
    expect(title.textContent).toBe("Terminal");
    expect(sheet.getAttribute("aria-labelledby")).toBe(title.id);
  });

  it("takes the focus when it opens, unless the reader is in the panels above it already", () => {
    for (const first of [false, true]) {
      const panels = document.createElement("div");
      panels.className = "kb-termshell__sheet";
      const field = panels.appendChild(document.createElement("input"));
      document.body.appendChild(panels);
      if (first) field.focus();
      host = document.body.appendChild(document.createElement("div"));
      root = createRoot(host);
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <TerminalPanel termId="abcd1234" sid="s1" harness="omp" />
          </QueryClientProvider>,
        ),
      );
      expect(document.activeElement).toBe(first ? field : document.querySelector('[role="dialog"]'));
      act(() => root!.unmount());
      host.remove();
      panels.remove();
    }
  });

  // PHUI-TERM: the phone Sheet is the slim one (a 12 px handle strip), and the host's slots reach the phone view.
  it("uses the slim sheet and hands the host's switcher, binding, End request and More rows to the phone view", () => {
    seam.phoneProps.length = 0;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    const onRequestEnd = vi.fn();
    const menuItems = [{ id: "x", label: "X", icon: "Info" as const, onSelect: () => {} }];
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel
            termId="abcd1234"
            sid="s1"
            harness="omp"
            switcher={<i data-testid="sw" />}
            binding={<i data-testid="bd" />}
            onRequestEnd={onRequestEnd}
            menuItems={menuItems}
            headerActions={<i data-testid="desktop-only" />}
          />
        </QueryClientProvider>,
      ),
    );
    expect(document.querySelector("[data-kb-sheet]")!.className).toContain("kb-sheet--slim");
    const p = seam.phoneProps[seam.phoneProps.length - 1]!;
    expect(p.onRequestEnd).toBe(onRequestEnd);
    expect(p.menuItems).toBe(menuItems);
    expect(p.switcher).toBeTruthy();
    expect(p.binding).toBeTruthy();
    // The desktop header slot never reaches the phone view, and the old host row props are gone.
    expect("headerActions" in p).toBe(false);
    expect("headerExtra" in p).toBe(false);
    expect(p.needsYou).toBe(false);
    expect(p.contextPct).toBeNull();
  });

  it("its More sheet has the Colours row on every page that opens it, after the page's own rows", () => {
    seam.phoneProps.length = 0;
    host = document.body.appendChild(document.createElement("div"));
    root = createRoot(host);
    const draw = (viewItems?: MoreItem[]): MoreItem[] => {
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <TerminalPanel termId="abcd1234" sid="s1" harness="omp" viewItems={viewItems} />
          </QueryClientProvider>,
        ),
      );
      return seam.phoneProps[seam.phoneProps.length - 1]!.viewItems as MoreItem[];
    };
    try {
      const [row] = draw();
      expect(row.label).toBe("Colours: dark");
      act(() => row.onSelect());
      expect(terminalKind("abcd1234")).toBe("light");
      const rows = draw([{ id: "x", label: "X", icon: "Info", onSelect: () => {} }]);
      expect(rows.map((r) => r.label)).toEqual(["X", "Colours: light"]);
    } finally {
      localStorage.clear();
      resetTermStylesForTest();
    }
  });

  // M1 (FUPHONEMODE r1): without a CloseWatcher the sheet owns one history entry
  // above the router's ?term= entry. The Close button must pop it first; closing
  // by a router replace on top of it strands the entry and Back re-opens the sheet.
  it("Close pops the sheet's history entry first, so Back does not bring ?term= back", async () => {
    delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    window.history.replaceState({ idx: 3 }, "", "/sessions");
    window.history.pushState({ idx: 4 }, "", "/sessions?term=abcd1234");
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    const onClose = vi.fn(() => {
      // what the sessions page does: replace ?term= away, which unmounts the panel
      window.history.replaceState({ idx: 4 }, "", "/sessions");
      act(() => root!.render(<div />));
    });
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" onClose={onClose} />
        </QueryClientProvider>,
      ),
    );
    expect((window.history.state as { kbSheet?: string } | null)?.kbSheet).toBeTruthy();
    const tick = () => new Promise<void>((r) => setTimeout(r, 40));
    await act(async () => {
      (document.querySelector('[data-testid="kb-term-close"]') as HTMLElement).click();
      await tick();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    // The sheet's entry went by a Back, but it was the button that asked for it.
    expect(onClose).toHaveBeenCalledWith(false, false);
    expect(window.location.search).toBe("");
    await act(async () => {
      window.history.back();
      await tick();
    });
    expect(window.location.search).toBe("");
    expect(window.location.pathname).toBe("/sessions");
  });

  // BPHONE (e): the dock is told whether an owner can be vouched for at all.
  it("passes ownerKnown=false to the dock while the stream is not live, and true while it is", () => {
    seam.dockProps.length = 0;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" />
        </QueryClientProvider>,
      ),
    );
    const last = (): boolean | undefined => seam.dockProps[seam.dockProps.length - 1]?.ownerKnown;
    const base = { epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "x", exitCode: null, blockedReason: null };
    expect(last()).toBe(true);
    act(() => seam.onState!({ ...base, phase: "live" }));
    expect(last()).toBe(true);
    for (const phase of ["reconnecting", "ended", "expired", "blocked", "sleeping"]) {
      act(() => seam.onState!({ ...base, phase }));
      expect(last(), phase).toBe(false);
    }
    act(() => seam.onState!({ ...base, phase: "live" }));
    expect(last()).toBe(true);
  });

  // TERMPERF: the offset moves with every stream message; the panel writes it on the element the phone view
  // hands over and renders nothing.
  it("offset-only stream states never render the phone view; the element it handed over shows the last offset", () => {
    seam.phoneProps.length = 0;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="omp" />
        </QueryClientProvider>,
      ),
    );
    const live = { phase: "live", epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "live", exitCode: null, blockedReason: null };
    const el = document.querySelector<HTMLElement>('[data-testid="phone-stub"]')!;
    expect(el.getAttribute("data-kb-term-offset")).toBe("0");
    act(() => seam.onState!(live));
    const renders = seam.phoneProps.length;
    for (let i = 1; i <= 50; i += 1) act(() => seam.onState!({ ...live, applied: i * 4096 }));
    expect(el.getAttribute("data-kb-term-offset")).toBe(String(50 * 4096));
    expect(seam.phoneProps.length).toBe(renders);
    // A state the view shows (a reconnect) still reaches it, with the offset that came with it.
    act(() => seam.onState!({ ...live, phase: "reconnecting", caption: "reconnecting in 1s", applied: 0 }));
    expect(seam.phoneProps.length).toBeGreaterThan(renders);
    expect(seam.phoneProps[seam.phoneProps.length - 1]!.stream).toMatchObject({ phase: "reconnecting" });
    expect(el.getAttribute("data-kb-term-offset")).toBe("0");
  });

  // TERMEXPAND: the panel computes the Expand state and hands the phone sheet a state plus a send.
  it("hands the phone view an Expand row for claude and omp, and its send is exactly Ctrl-O", () => {
    const mountWithHarness = (harness: string): Record<string, unknown> => {
      seam.phoneProps.length = 0;
      host = document.createElement("div");
      document.body.appendChild(host);
      root = createRoot(host);
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <TerminalPanel termId="abcd1234" sid="s1" harness={harness} />
          </QueryClientProvider>,
        ),
      );
      return seam.phoneProps[seam.phoneProps.length - 1]!;
    };
    const base = { epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "x", exitCode: null, blockedReason: null };
    live.rows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
    live.sent.length = 0;
    const p = mountWithHarness("claude");
    // Not live yet: offered, disabled.
    expect((p.expand as { state: unknown }).state).toEqual({ offered: true, enabled: false, reason: "Not attached" });
    act(() => seam.onState!({ ...base, phase: "live" }));
    const live1 = seam.phoneProps[seam.phoneProps.length - 1]!.expand as { state: unknown; send: () => boolean };
    expect(live1.state).toEqual({ offered: true, enabled: true });
    expect(live1.send()).toBe(true);
    expect(live.sent).toEqual(["\u000f"]);
    // A blocked beat: disabled, and a stale send is refused at activation time.
    live.rows = [{ session_id: "s1", term: "abcd1234", blocked: true }];
    act(() => seam.onState!({ ...base, phase: "live", caption: "y" }));
    const blocked = seam.phoneProps[seam.phoneProps.length - 1]!.expand as { state: unknown; send: () => boolean };
    expect(blocked.state).toEqual({ offered: true, enabled: false, reason: "Waiting on your answer" });
    expect(live1.send()).toBe(false);
    expect(live.sent).toEqual(["\u000f"]);
    act(() => root!.unmount());
    host!.remove();
    host = root = null;
    live.rows = [];
    expect((mountWithHarness("omp").expand as { state: unknown }).state).toMatchObject({ offered: true });
    act(() => root!.unmount());
    host!.remove();
    host = root = null;
    expect(mountWithHarness("codex").expand).toBeUndefined();
  });

  it("hands the phone view the rows of omp's own keys: off in Read, and each sends its bytes in Watch", () => {
    const show = (harness: string): void => {
      seam.phoneProps.length = 0;
      host = document.createElement("div");
      document.body.appendChild(host);
      root = createRoot(host);
      act(() =>
        root!.render(
          <QueryClientProvider client={new QueryClient()}>
            <TerminalPanel termId="abcd1234" sid="s1" harness={harness} />
          </QueryClientProvider>,
        ),
      );
    };
    type Rows = { keys: Array<{ id: string }>; state: unknown; send: (k: unknown) => boolean };
    const last = (): Record<string, unknown> => seam.phoneProps[seam.phoneProps.length - 1]!;
    const own = (): Rows => last().extraKeys as Rows;
    live.sent.length = 0;
    show("omp");
    expect(own().keys.map((k) => k.id)).toEqual(["tool-activity", "queued-message"]);
    expect(own().state).toEqual({ enabled: false, reason: "Not attached" });
    act(() => seam.onState!({ epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "x", exitCode: null, blockedReason: null, phase: "live" }));
    act(() => (last().onMode as (m: string) => void)("read"));
    expect(own().state).toEqual({ enabled: false, reason: "Switch to Watch to use this" });
    expect(own().send(own().keys[0])).toBe(false);
    act(() => (last().onMode as (m: string) => void)("watch"));
    for (const k of own().keys) expect(own().send(k)).toBe(true);
    expect(live.sent).toEqual(["\u001b[111;6u", "\u001b[1;2A"]);
    act(() => root!.unmount());
    host!.remove();
    host = root = null;
    show("claude");
    expect(last().extraKeys).toBeUndefined();
  });

  // TERMEXPAND: Read mode disables the row through the panel's own wiring (phoneMode), and Watch re-enables it.
  it("Read mode disables the Expand row with its reason, sends nothing, and Watch re-enables it", () => {
    seam.phoneProps.length = 0;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    live.rows = [{ session_id: "s1", term: "abcd1234", blocked: false }];
    live.sent.length = 0;
    act(() =>
      root!.render(
        <QueryClientProvider client={new QueryClient()}>
          <TerminalPanel termId="abcd1234" sid="s1" harness="claude" />
        </QueryClientProvider>,
      ),
    );
    const base = { epoch: null, applied: 0, resets: 0, gaps: 0, attempt: 0, caption: "x", exitCode: null, blockedReason: null };
    act(() => seam.onState!({ ...base, phase: "live" }));
    const lastProps = (): Record<string, unknown> => seam.phoneProps[seam.phoneProps.length - 1]!;
    const exp = (): { state: unknown; send: () => boolean } => lastProps().expand as { state: unknown; send: () => boolean };
    expect(exp().state).toEqual({ offered: true, enabled: true });
    act(() => (lastProps().onMode as (m: string) => void)("read"));
    expect(exp().state).toEqual({ offered: true, enabled: false, reason: "Switch to Watch to use this" });
    expect(exp().send()).toBe(false);
    expect(live.sent).toEqual([]);
    act(() => (lastProps().onMode as (m: string) => void)("watch"));
    expect(exp().state).toEqual({ offered: true, enabled: true });
    expect(exp().send()).toBe(true);
    expect(live.sent).toEqual(["\u000f"]);
    act(() => root!.unmount());
    host!.remove();
    host = root = null;
    live.rows = [];
  });
});
