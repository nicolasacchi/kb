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

export const NOW = Math.floor(Date.now() / 1000);
/** What the runner puts before a stored name. */
export const PRE = "0123456789ab-";
export const ent = (name: string, over: Record<string, unknown> = {}) => ({ name, kind: "file", bytes: 12, mtime_unix: NOW - 180, hidden: false, ...over });
export const listing = (entries: unknown[], over: Record<string, unknown> = {}) => ({ root: "cwd", dir: "/w", entries, truncated: false, skipped: 0, ...over });

/** What the pretended daemon answers. Every value can be changed by a test. */
export interface World {
  terms: TermRow[];
  /** The terminal's upload folder; null: there is none yet. */
  up: unknown[] | null;
  /** The project's folders, by root and path. */
  folder: (root: string, path: string) => Response;
  recent: () => Response;
  kept: (u: URL) => Response;
  docs: unknown[];
  turns: unknown[];
  view: () => Response;
  other: (url: string, init?: RequestInit) => Response | null;
  /** Method and address of every request. */
  asked: Array<[method: string, url: string]>;
  pasted: string[];
}

export function world(over: Partial<World> = {}): World {
  const w: World = {
    terms: [termRow("t1")],
    up: null,
    folder: () => json(200, listing([])),
    recent: () => json(200, { since_unix: 0, entries: [], truncated: false, skipped: 0 }),
    kept: () => json(200, { items: [], next_cursor: null, kb: "files", truncated: false }),
    docs: [],
    turns: [],
    view: () => json(200, { turns: w.turns }),
    other: () => null,
    asked: [],
    pasted: [],
    ...over,
  };
  return w;
}

/** `fetch` for `w`. */
export const daemonOf =
  (w: World) =>
  async (input: unknown, init?: RequestInit): Promise<Response> => {
    const url = String(input);
    w.asked.push([init?.method ?? "GET", url]);
    const own = w.other(url, init);
    if (own !== null) return own;
    const u = new URL(url, "http://kb.test");
    const q = u.searchParams;
    if (u.pathname.endsWith("/paste")) {
      w.pasted.push((JSON.parse(String(init?.body)) as { text: string }).text);
      return json(200, {});
    }
    if (u.pathname === "/api/terms") return json(200, { terms: w.terms });
    if (u.pathname === "/api/kbs") return json(200, [{ name: "notes", memory_scope: null, code_url: null }, { name: "mem", memory_scope: "global", code_url: null }, { name: "files", memory_scope: null, code_url: null }]);
    if (u.pathname === "/api/terms/files/kept") return w.kept(u);
    if (u.pathname.endsWith("/ls")) {
      if (q.get("recent") !== null) return w.recent();
      if (q.get("root") !== "up") return w.folder(q.get("root") ?? "cwd", q.get("path") ?? "");
      return w.up === null ? json(404, { type: "urn:kb:errors:terminal-not-found", detail: "no such file or directory" }) : json(200, listing(w.up, { root: "up", dir: "/run/up" }));
    }
    if (u.pathname.endsWith("/memories")) return json(200, { memories: w.docs });
    if (u.pathname.endsWith("/view")) return w.view();
    return json(404, {});
  };

export const doc = (kb: string, rel: string, over: Record<string, unknown> = {}) => ({ id: `${kb}-${rel}`, kb, title: `T ${rel}`, path: `/srv/${kb}/${rel}`, source_relative: rel, mtime_unix: NOW - 720, ...over });
export const keptFile = (id: string, over: Record<string, unknown> = {}) => ({ id, name: `${id}.txt`, size: 12, kept_at: NOW - 180, term_id: "t1", mime: null, sha256: id.padEnd(64, "0"), stub_rel: `u/${id}.html`, indexed: false, ...over });
