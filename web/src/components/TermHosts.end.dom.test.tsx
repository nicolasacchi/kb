// @vitest-environment jsdom
//
// FUTERMLIST — End lives once on every panel host: above the panel on a
// desktop, in the phone sheet's header row on a phone, never both and never
// before the panel is open. The phone sheet also gets the terminal switcher.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ReactNode } from "react";
import type { TermRow } from "../api/terms";

const confirmMock = vi.fn(async () => true);
vi.mock("./ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => confirmMock,
}));
vi.mock("../terminal/TerminalPanel.lazy", () => ({
  __esModule: true,
  default: (props: { onClose?: () => void; headerExtra?: ReactNode }) => (
    <div data-testid="mock-panel">
      <div data-testid="mock-header-extra">{props.headerExtra}</div>
      <button type="button" data-testid="mock-panel-close" onClick={() => props.onClose?.()}>
        Close
      </button>
    </div>
  ),
}));

import { TerminalSlot } from "./TerminalSlot";

let posts: string[];

function row(patch: Partial<TermRow>): TermRow {
  return {
    id: "t1",
    harness: "claude",
    cwd: "/srv/a",
    started_unix: 1,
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
    ...patch,
  } as TermRow;
}

function phone(on: boolean) {
  vi.stubGlobal(
    "matchMedia",
    (q: string) =>
      ({ matches: on, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
}

beforeEach(() => {
  posts = [];
  confirmMock.mockClear();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string | URL, init?: RequestInit) => {
      if ((init?.method ?? "GET") === "POST") {
        posts.push(String(url));
        return new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } });
      }
      return new Response(
        JSON.stringify({
          terms: [
            row({ id: "t1" }),
            row({ id: "t2", harness: "omp", cwd: "/srv/beta", blocked: true }),
            row({ id: "t3", harness: "codex", pane_dead: true }),
            row({ id: "t4", harness: "grok", stale: true }),
          ],
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const wrap = (ui: ReactNode) => (
  <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter>{ui}</MemoryRouter>
  </QueryClientProvider>
);
const lane = { available: true, term_id: "t1", harness: "claude", state: "working", admitted: true } as const;

describe("TerminalSlot (BSHELL: a door, End lives on the /term page)", () => {
  it("renders no End and no panel, only the link", () => {
    phone(false);
    render(wrap(<TerminalSlot sid="s" harness="claude" lane={lane} />));
    expect(screen.queryByTestId("kb-term-end")).toBeNull();
    expect(screen.queryByTestId("mock-panel")).toBeNull();
    expect(screen.getByTestId("kb-term-open").getAttribute("href")).toBe("/terminals/t1");
  });
});
