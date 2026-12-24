// @vitest-environment jsdom
// PHUIPOL2 - the phone panel's live-row wiring, driven with NON-default values down to the title bar's state mark
// and context bar: a blocked row says needs, a working row says working, the context bar follows the status
// (accepted only inside 0..100), and the row is found by `term` while the status comes from `sid`.
// The engine and the phone view are faked; the real PhoneTitleBar renders what the panel hands the phone view.

import { act } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => true, usePhonePanel: () => true }));
const live = vi.hoisted(() => ({ rows: [] as Array<Record<string, unknown>> }));
vi.mock("@xterm/xterm", () => ({ Terminal: class {} }));
vi.mock("@xterm/addon-image", () => ({ ImageAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class {} }));
vi.mock("@xterm/addon-unicode-graphemes", () => ({ UnicodeGraphemesAddon: class {} }));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("./session", async () => ({ TermSession: (await import("./session.testkit")).FakeTermSession }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: live.rows, loading: false }) }));
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: [], isLoading: false }), isHeldTerm: () => false }));
vi.mock("./phone/PhoneTerminal", async () => {
  const { PhoneTitleBar } = await import("./phone/PhoneTitleBar");
  return {
    PhoneTerminal: (p: { needsYou?: boolean; working?: boolean; contextPct?: number | null; chips?: never[] }) => (
      <PhoneTitleBar
        harness="omp"
        phase="live"
        chips={p.chips ?? []}
        needsYou={p.needsYou ?? false}
        working={p.working ?? false}
        contextPct={p.contextPct ?? null}
        mode="watch"
        onMode={() => {}}
        moreOpen={false}
        onMore={() => {}}
      />
    ),
    attachTerm: () => {},
  };
});
vi.mock("./phone/DriveDock", () => ({ DriveDock: () => null }));
vi.mock("./gfx", () => ({ attachGfx: () => ({}) }));
vi.mock("./Lightbox", () => ({ Lightbox: () => null }));

import { TerminalPanel } from "./TerminalPanel";
import { clearPool } from "./enginePool";

let root: Root | null = null;
let host: HTMLElement | null = null;

beforeEach(clearPool);

afterEach(() => {
  act(() => root?.unmount());
  clearPool();
  host?.remove();
  host = root = null;
  live.rows = [];
  document.body.style.overflow = "";
});

function show(): void {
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
}
const mark = (): string | null => document.querySelector(".kb-statemark")?.getAttribute("data-state") ?? null;
const ctx = (): HTMLElement | null => document.querySelector<HTMLElement>('[data-testid="kb-term-phone-ctx"]');
const row = (over: Record<string, unknown>): Record<string, unknown> => ({ session_id: "s1", term: "abcd1234", state: "waiting", blocked: false, ...over });

describe("TerminalPanel phone live-row wiring (non-default values)", () => {
  it("defaults: idle mark, no context bar", () => {
    live.rows = [row({})];
    show();
    expect(mark()).toBe("idle");
    expect(ctx()).toBeNull();
  });

  it("a blocked row drives the needs mark, and needs wins over working", () => {
    live.rows = [row({ blocked: true, state: "working" })];
    show();
    expect(mark()).toBe("needs");
  });

  it("a working row drives the working mark", () => {
    live.rows = [row({ state: "working" })];
    show();
    expect(mark()).toBe("working");
  });

  it("context_pct 85 draws the warn bar at 85%, 40 draws it without warn", () => {
    live.rows = [row({ status: { context_pct: 85 } })];
    show();
    expect(ctx()!.getAttribute("data-warn")).toBe("1");
    expect(ctx()!.querySelector<HTMLElement>(".kb-term-phone__ctx-fill")!.style.width).toBe("85%");
    act(() => root?.unmount());
    host?.remove();
    live.rows = [row({ status: { context_pct: 40 } })];
    show();
    expect(ctx()!.getAttribute("data-warn")).toBeNull();
    expect(ctx()!.querySelector<HTMLElement>(".kb-term-phone__ctx-fill")!.style.width).toBe("40%");
  });

  it.each([101, -1, Number.NaN, Number.POSITIVE_INFINITY])("context_pct %s is out of range: no bar", (v) => {
    live.rows = [row({ status: { context_pct: v } })];
    show();
    expect(ctx()).toBeNull();
  });

  it("the row is matched by term while the status comes from sid", () => {
    live.rows = [
      // the sid row carries the status but belongs to another terminal and is not blocked
      { session_id: "s1", term: "other999", state: "waiting", blocked: false, status: { context_pct: 90 } },
      // the term row carries the beat state but a different session
      { session_id: "s2", term: "abcd1234", state: "working", blocked: true },
    ];
    show();
    expect(mark()).toBe("needs");
    expect(ctx()!.getAttribute("data-warn")).toBe("1");
  });
});
