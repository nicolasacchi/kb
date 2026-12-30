// FILESTAB - what the tests of the Files tab's lists share. Not a test file. Every name is invented.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import type { MediaCacheOptions } from "../gfx/media";
import { TermRailContext, type TermRailContextValue } from "../rail/context";

export const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

export const media: MediaCacheOptions = {
  createObjectURL: () => "blob:good",
  revokeObjectURL: () => undefined,
  decode: () => Promise.resolve(),
  sleep: () => Promise.resolve(),
};

/** jsdom knows the element, not how to open it. */
export function stubDialog(): void {
  HTMLDialogElement.prototype.showModal = function showModal(this: HTMLDialogElement) {
    this.setAttribute("open", "");
  };
  HTMLDialogElement.prototype.close = function close(this: HTMLDialogElement) {
    this.removeAttribute("open");
  };
}

/** `ui` in the panel of terminal t1. */
export function mountIn(ctx: Partial<TermRailContextValue>, ui: ReactElement) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const r = render(
    <MemoryRouter>
      <QueryClientProvider client={qc}>
        <TermRailContext.Provider value={{ termId: "t1", harness: "claude", ...ctx }}>{ui}</TermRailContext.Provider>
      </QueryClientProvider>
    </MemoryRouter>,
  );
  return { ...r, qc };
}

export const termRow = (id: string, over: Partial<TermRow> = {}): TermRow => ({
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
  ...over,
});
