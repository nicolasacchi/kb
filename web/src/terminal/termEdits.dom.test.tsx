// @vitest-environment jsdom
//
// Labels, pins and program titles kept by the runner, through the real list
// query and the real join, against a fake daemon that answers list reads and
// PATCHes. One QueryClient is one browser tab.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermPrefsPatch, TermRow } from "../api/terms";

type Answer = { label: string | null; pinned: boolean };
const d = vi.hoisted(() => ({
  rows: [] as unknown[],
  reads: 0,
  /** Set: the next list reads wait for it, holding the rows as they were when the read began. */
  gate: null as Promise<void> | null,
  patches: [] as { id: string; patch: { label?: string | null; pinned?: boolean } }[],
  /** Set: every PATCH waits for it before the daemon takes it. */
  patchGate: null as Promise<void> | null,
  fail: null as Error | null,
  live: [] as unknown[],
}));
vi.mock("../api/terms", async (orig) => ({
  ...(await orig<typeof import("../api/terms")>()),
  listTerms: async () => {
    d.reads += 1;
    const answer = d.rows.map((r) => ({ ...(r as object) }));
    if (d.gate !== null) await d.gate;
    return answer;
  },
  patchTerm: async (id: string, patch: TermPrefsPatch): Promise<Answer> => {
    d.patches.push({ id, patch });
    if (d.patchGate !== null) await d.patchGate;
    // The daemon always answers after the caller's own microtasks, as a network does.
    await new Promise((r) => setTimeout(r));
    if (d.fail !== null) throw d.fail;
    const row = d.rows.find((r) => (r as TermRow).id === id) as TermRow;
    Object.assign(row, patch);
    return { label: row.label ?? null, pinned: row.pinned ?? false };
  },
}));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: d.live, loading: false }) }));
vi.mock("./peek", () => ({ usePeekTrigger: () => ({}) }));
const badge = vi.hoisted(() => vi.fn());
vi.mock("./hub/RunBadge", () => ({
  RunBadge: () => {
    badge();
    return null;
  },
}));

import { TermsApiError } from "../api/terms";
import { peekToasts, __resetToasts } from "../lib/toast";
import { HubItem } from "./hub/HubItem";
import { mkTerm } from "./hub/switchTestKit";
import { joinHub, type WholeTermRow } from "./hub/termHub";
import { __resetOscMemo, loadPrefs, setLabel, togglePin } from "./hub/termPrefs";
import { useSwitchRows } from "./hub/useSwitchRows";
import { MOVE_RETRY_MS, REBIND_LAG_MS, noteTermTitle, placeTermRow, writeTermPrefs } from "./termEdits";
import { termsQueryOptions } from "./useTerms";

/** A row of a runner that keeps labels, pins and titles. */
const kept = (id: string, o: Partial<WholeTermRow> = {}): TermRow =>
  mkTerm(id, { cwd: "/w/proj", label: null, pinned: false, title: null, ...o });
const stale = (id: string): TermRow =>
  ({ ...mkTerm(id), harness: null, cwd: null, started_unix: null, cols: null, rows: null, session_id: null, stale: true }) as unknown as TermRow;

function gate(): { wait: Promise<void>; open: () => void } {
  let open = (): void => {};
  const wait = new Promise<void>((r) => (open = r));
  return { wait, open };
}
const settle = () => new Promise((r) => setTimeout(r, 5));

/** The clock moves on by `ms` (timers do not run for it). */
function later(ms: number): void {
  const now = Date.now() + ms;
  const from = performance.now();
  vi.spyOn(Date, "now").mockImplementation(() => Math.round(now + performance.now() - from));
}

const cleanups: (() => void)[] = [];
/** One browser tab reading the list; `shown` is what its surfaces join from. */
function tab() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const observer = new QueryObserver(client, termsQueryOptions);
  const stop = observer.subscribe(() => {});
  cleanups.push(() => {
    stop();
    client.clear();
  });
  const row = (id = "a") => observer.getCurrentResult().data?.find((r) => r.id === id);
  return {
    client,
    row,
    read: () => client.invalidateQueries({ queryKey: ["terms"] }),
    name: (id = "a") => joinHub([row(id)!], [], loadPrefs())[0].title,
  };
}

function memStorage(init: Record<string, string> = {}): Storage {
  const m = new Map(Object.entries(init));
  return {
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
  } as Storage;
}

beforeEach(() => {
  localStorage.clear();
  __resetOscMemo();
  __resetToasts();
  Object.assign(d, { rows: [], reads: 0, gate: null, patches: [], patchGate: null, fail: null, live: [] });
  badge.mockClear();
});
afterEach(() => {
  cleanup();
  for (const c of cleanups.splice(0)) c();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the move of a browser-local label and pin to the runner", () => {
  it("sends them once, shows them meanwhile, and forgets the local copy", async () => {
    setLabel("a", "build box");
    togglePin("a");
    d.rows = [kept("a")];
    const t = tab();
    await waitFor(() => expect(t.row()).toMatchObject({ label: "build box", pinned: true }));
    await settle();
    expect(d.patches).toEqual([{ id: "a", patch: { label: "build box", pinned: true } }]);
    expect(loadPrefs().labels).toEqual({});
    expect(loadPrefs().pins.size).toBe(0);
    await t.read();
    await t.read();
    expect(d.patches).toHaveLength(1);
    expect(t.row()).toMatchObject({ label: "build box", pinned: true });
  });

  it("a label the server already has wins; only what it lacks is sent", async () => {
    setLabel("a", "mine");
    togglePin("a");
    d.rows = [kept("a", { label: "theirs" })];
    const t = tab();
    await waitFor(() => expect(d.patches).toEqual([{ id: "a", patch: { pinned: true } }]));
    await settle();
    expect(t.row()).toMatchObject({ label: "theirs", pinned: true });
    expect(loadPrefs().labels).toEqual({});
    expect(loadPrefs().pins.size).toBe(0);
  });

  it("a move the daemon could not make shows the local label and goes out again after a pause, not on every read", async () => {
    setLabel("a", "build box");
    togglePin("a");
    d.rows = [kept("a")];
    d.fail = new TermsApiError(503, null, "Service Unavailable: runner down");
    const t = tab();
    await waitFor(() => expect(d.patches).toHaveLength(1));
    await settle();
    expect(t.name()).toBe("build box");
    await t.read();
    await t.read();
    expect(d.patches).toHaveLength(1);
    expect(joinHub([t.row()!], [], loadPrefs())[0]).toMatchObject({ title: "build box", tier: "pinned" });
    expect(peekToasts()).toEqual([]);

    // A network error counts the same, and doubles the pause.
    d.fail = new TypeError("Failed to fetch");
    later(MOVE_RETRY_MS);
    await t.read();
    await settle();
    expect(d.patches).toHaveLength(2);
    later(MOVE_RETRY_MS);
    await t.read();
    expect(d.patches).toHaveLength(2);

    d.fail = null;
    later(MOVE_RETRY_MS);
    await t.read();
    await settle();
    expect(d.patches).toHaveLength(3);
    expect(t.row()).toMatchObject({ label: "build box", pinned: true });
    expect(loadPrefs().labels).toEqual({});
    expect(loadPrefs().pins.size).toBe(0);
  });

  it("a move the daemon refused keeps showing the copy and waits for the next page load", async () => {
    setLabel("a", "build box");
    d.rows = [kept("a")];
    d.fail = new TermsApiError(409, null, "Conflict: old");
    const t = tab();
    await waitFor(() => expect(d.patches).toHaveLength(1));
    await settle();
    later(24 * 3_600_000);
    await t.read();
    expect(d.patches).toHaveLength(1);
    expect(t.name()).toBe("build box");

    d.fail = null;
    const reloaded = tab();
    await waitFor(() => expect(reloaded.row()?.label).toBe("build box"));
    await settle();
    expect(d.patches).toHaveLength(2);
    expect(loadPrefs().labels).toEqual({});
  });

  it("never sends for a stale row, a held row, or a runner that does not report the fields", async () => {
    setLabel("a", "build box");
    setLabel("old", "old runner");
    d.rows = [stale("a"), mkTerm("old")];
    const t = tab();
    await waitFor(() => expect(t.row("old")).toBeDefined());
    expect([t.name("a"), t.name("old")]).toEqual(["build box", "old runner"]);
    await t.read();
    expect(d.patches).toEqual([]);
    expect(loadPrefs().labels).toEqual({ a: "build box", old: "old runner" });

    // It answers: now, and only now, it moves.
    d.rows = [kept("a"), mkTerm("old")];
    await t.read();
    await settle();
    expect(d.patches).toEqual([{ id: "a", patch: { label: "build box" } }]);
    expect(loadPrefs().labels).toEqual({ old: "old runner" });

    // A copy that appears while the row is held waits too.
    d.rows = [stale("a"), mkTerm("old")];
    togglePin("a");
    await t.read();
    expect(t.row("a")?.stale).toBe(false);
    expect(d.patches).toHaveLength(1);
  });

  it("two browsers at once end in one value, and neither keeps a copy", async () => {
    const a = memStorage({ "kb-term-labels": '[["a","from A"]]' });
    const b = memStorage({ "kb-term-labels": '[["a","from B"]]' });
    d.rows = [kept("a")];
    const answers = [gate(), gate()];

    vi.stubGlobal("localStorage", a);
    d.patchGate = answers[0].wait;
    const one = tab();
    await waitFor(() => expect(d.patches).toHaveLength(1));
    vi.stubGlobal("localStorage", b);
    d.patchGate = answers[1].wait;
    const two = tab();
    await waitFor(() => expect(d.patches).toHaveLength(2));
    // Each shows its own until the daemon has spoken.
    expect([one.row()?.label, two.row()?.label]).toEqual(["from A", "from B"]);

    vi.stubGlobal("localStorage", a);
    answers[0].open();
    await settle();
    vi.stubGlobal("localStorage", b);
    answers[1].open();
    await settle();
    // The daemon tells every page that the list changed.
    for (let i = 0; i < 3; i += 1) {
      vi.stubGlobal("localStorage", a);
      await one.read();
      vi.stubGlobal("localStorage", b);
      await two.read();
    }
    expect([one.row()?.label, two.row()?.label]).toEqual(["from B", "from B"]);
    expect(d.patches).toHaveLength(2);
    expect([a.getItem("kb-term-labels"), b.getItem("kb-term-labels")]).toEqual([null, null]);
  });
});

describe("an optimistic write", () => {
  async function open(rows: TermRow[] = [kept("a", { label: "old" })]) {
    d.rows = rows;
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    const seen: unknown[] = [];
    cleanups.push(t.client.getQueryCache().subscribe(() => seen.push(t.row()?.label)));
    return { ...t, seen };
  }

  it("shows at once, and no read that began before the answer brings the old value back", async () => {
    const t = await open();
    const patch = gate();
    const slow = gate();
    d.gate = slow.wait;
    const reading = t.read(); // began before the act, holds the old label
    d.patchGate = patch.wait;
    const saving = writeTermPrefs(t.client, "a", { label: "new" });
    expect(t.row()?.label).toBe("new");
    patch.open();
    await saving;
    slow.open();
    await reading;
    expect(t.row()?.label).toBe("new");
    d.gate = null;
    await t.read();
    expect(t.row()?.label).toBe("new");
    expect(new Set(t.seen.slice(t.seen.indexOf("new")))).toEqual(new Set(["new"]));
    expect(d.patches).toHaveLength(1);
    // After that the server is the truth again: another device's rename shows.
    d.rows = [kept("a", { label: "elsewhere" })];
    await t.read();
    expect(t.row()?.label).toBe("elsewhere");
  });

  it("another device's rename, brought by a read that began before the answer, is not masked", async () => {
    const t = await open();
    // The event of our own save starts the read; the answer comes while that read is under way.
    const slow = gate();
    d.gate = slow.wait;
    d.rows = [kept("a", { label: "elsewhere" })];
    const reading = t.read();
    d.rows = [kept("a", { label: "old" })];
    await writeTermPrefs(t.client, "a", { label: "new" });
    expect(t.row()?.label).toBe("new");
    slow.open();
    await reading;
    expect(t.row()?.label).toBe("elsewhere");
  });

  it("the same when that read lands before the answer", async () => {
    const t = await open();
    const patch = gate();
    d.patchGate = patch.wait;
    const saving = writeTermPrefs(t.client, "a", { label: "new" });
    d.rows = [kept("a", { label: "elsewhere" })];
    await t.read();
    expect(t.row()?.label).toBe("new");
    d.rows = [kept("a", { label: "old" })];
    patch.open();
    await saving;
    expect(t.row()?.label).toBe("elsewhere");
  });

  it("two quick acts: a read that still carries the first value, or the one before it, changes nothing", async () => {
    for (const carried of ["old", "one"]) {
      const t = await open();
      const slow = gate();
      d.gate = slow.wait;
      d.rows = [kept("a", { label: carried })];
      const reading = t.read();
      await Promise.all([writeTermPrefs(t.client, "a", { label: "one" }), writeTermPrefs(t.client, "a", { label: "two" })]);
      slow.open();
      await reading;
      expect(t.row()?.label).toBe("two");
      d.gate = null;
    }
  });

  it("shows on a terminal that is not listed yet, through a first read that does not have it", async () => {
    const t = await open();
    const slow = gate();
    d.gate = slow.wait;
    d.rows = [kept("a"), kept("fresh")];
    const reading = t.read();
    await writeTermPrefs(t.client, "fresh", { label: "carried", pinned: true });
    slow.open();
    await reading;
    expect(t.row("fresh")).toMatchObject({ label: "carried", pinned: true });
  });

  it("stays on a row that is held, and on the stale row after it", async () => {
    const t = await open();
    await writeTermPrefs(t.client, "a", { label: "new" });
    d.rows = [stale("a")];
    await t.read();
    expect(t.row()).toMatchObject({ label: "new", stale: false });
    await t.read();
    expect(t.row()).toMatchObject({ label: "new", stale: true });
    expect(new Set(t.seen.slice(t.seen.indexOf("new")))).toEqual(new Set(["new"]));
  });

  it("a failure puts back what the server last said, even if that changed meanwhile", async () => {
    const t = await open();
    const patch = gate();
    d.patchGate = patch.wait;
    d.fail = new Error("down");
    const saving = writeTermPrefs(t.client, "a", { label: "new" });
    d.rows = [kept("a", { label: "elsewhere" })];
    await t.read();
    expect(t.row()?.label).toBe("new");
    patch.open();
    await expect(saving).rejects.toThrow("down");
    expect(t.row()?.label).toBe("elsewhere");
  });

  it("two acts go out one after the other; the older one's failure does not undo the newer", async () => {
    const t = await open();
    const patch = gate();
    d.patchGate = patch.wait;
    d.fail = new Error("down");
    const first = writeTermPrefs(t.client, "a", { label: "one" });
    const second = writeTermPrefs(t.client, "a", { label: "two" });
    await settle();
    expect(d.patches).toHaveLength(1);
    patch.open();
    await expect(first).rejects.toThrow("down");
    d.fail = null;
    expect(t.row()?.label).toBe("two");
    await second;
    expect(d.patches.map((p) => p.patch)).toEqual([{ label: "one" }, { label: "two" }]);
    expect(t.row()?.label).toBe("two");
  });

  it("does not make a failed list read look like a good one", async () => {
    const t = await open();
    d.gate = Promise.reject(new Error("list down"));
    d.gate.catch(() => {});
    await t.read();
    expect(t.client.getQueryState(["terms"])?.status).toBe("error");
    await writeTermPrefs(t.client, "a", { label: "new" });
    expect(t.row()?.label).toBe("new");
    expect(t.client.getQueryState(["terms"])?.status).toBe("error");
  });

  it("clearing a label shows at once over a local copy that never moved, which a failure brings back", async () => {
    setLabel("a", "local");
    togglePin("a");
    d.fail = new Error("down");
    const t = await open([kept("a")]);
    await settle();
    const failing = writeTermPrefs(t.client, "a", { label: null, pinned: false });
    expect(joinHub([t.row()!], [], loadPrefs())[0]).toMatchObject({ label: null, pinned: false });
    await expect(failing).rejects.toThrow("down");
    expect(joinHub([t.row()!], [], loadPrefs())[0]).toMatchObject({ label: "local", pinned: true });
    d.fail = null;
    await writeTermPrefs(t.client, "a", { label: null, pinned: false });
    expect(loadPrefs().pins.size).toBe(0);
    expect(loadPrefs().labels).toEqual({});
    const reloaded = tab();
    await waitFor(() => expect(reloaded.row()).toBeDefined());
    expect(reloaded.row()?.label).toBeNull();
  });
});

describe("what a stale terminal keeps", () => {
  it("its label, pin and title, also after a reload", async () => {
    d.rows = [kept("a", { label: "release", pinned: true, title: "Fix login" })];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    d.rows = [stale("a")];
    await t.read();
    await t.read();
    expect(t.row()).toMatchObject({ stale: true, label: "release", pinned: true, title: "Fix login" });
    const reloaded = tab();
    await waitFor(() => expect(reloaded.row()).toMatchObject({ stale: true, label: "release", pinned: true, title: "Fix login" }));
  });
});

describe("the program title", () => {
  it("names the terminal, tidied; a title that says nothing is none", async () => {
    d.rows = [
      kept("a", { title: "\u2810 Fix login" }),
      kept("b", { title: "dev@box: ~/w" }),
      kept("c", { title: "claude" }),
      kept("e", { title: "/w/proj" }),
    ];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    expect(["a", "b", "c", "e"].map((id) => t.row(id)?.title)).toEqual(["Fix login", null, null, null]);
    expect(t.name()).toBe("Fix login");
  });

  it("belongs to the session it was seen under, also after a reload", async () => {
    d.rows = [kept("a", { title: "Task A", session_id: "s-1" })];
    const t = tab();
    await waitFor(() => expect(t.row()?.title).toBe("Task A"));
    d.rows = [kept("a", { title: "Task A", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBeNull();
    const reloaded = tab();
    await waitFor(() => expect(reloaded.row()).toBeDefined());
    expect(reloaded.row()?.title).toBeNull();
    d.rows = [kept("a", { title: "Task B", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBe("Task B");
  });

  it("seen before the first session is bound, it goes to that session and to no later one", async () => {
    d.rows = [kept("a", { title: "Task A", session_id: null })];
    const t = tab();
    await waitFor(() => expect(t.row()?.title).toBe("Task A"));
    for (const [sid, title] of [["s-1", "Task A"], ["s-2", null]] as const) {
      d.rows = [kept("a", { title: "Task A", session_id: sid })];
      await t.read();
      expect(t.row()?.title).toBe(title);
    }
  });

  it("a new title and a new session in one read: the title stays with the previous session", async () => {
    d.rows = [kept("a", { title: "T1", session_id: "s-1" })];
    const t = tab();
    await waitFor(() => expect(t.row()?.title).toBe("T1"));
    d.rows = [kept("a", { title: "T2", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBeNull();
    // Now the new session has a title of its own.
    d.rows = [kept("a", { title: "T3", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBe("T3");
  });

  it("the new session's own title, reported while the row still says the old session, is corrected and stays so", async () => {
    d.rows = [kept("a", { title: "Task A", session_id: "s-1" })];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    noteTermTitle(t.client, "a", "Task B", "s-1");
    d.rows = [kept("a", { title: "Task B", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBe("Task B");
    const reloaded = tab();
    await waitFor(() => expect(reloaded.row()?.title).toBe("Task B"));
  });

  it("the same when the read that brings the new session began before the title", async () => {
    d.rows = [kept("a", { title: "Task A", session_id: "s-1" })];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    const slow = gate();
    d.gate = slow.wait;
    d.rows = [kept("a", { title: "Task A", session_id: "s-2" })];
    const reading = t.read();
    noteTermTitle(t.client, "a", "Task B", "s-1");
    slow.open();
    await reading;
    expect(t.row()?.title).toBe("Task B");
  });

  it("a title a panel reported long before the new session stays the old session's", async () => {
    d.rows = [kept("a", { title: "T1", session_id: "s-1" })];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    noteTermTitle(t.client, "a", "T2", "s-1");
    later(REBIND_LAG_MS + 1_000);
    d.rows = [kept("a", { title: "T2", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBeNull();
  });

  it("a title that says nothing ends the name at once", async () => {
    d.rows = [kept("a", { title: "Fix login" })];
    const t = tab();
    await waitFor(() => expect(t.name()).toBe("Fix login"));
    noteTermTitle(t.client, "a", "\u2733 Claude Code", "s-a");
    expect(t.row()?.title).toBeNull();
    expect(t.name()).not.toBe("Fix login");
  });

  it("a panel's newer title shows at once, over a read that began before it, and keeps its session", async () => {
    d.rows = [kept("a", { title: "Task A", session_id: "s-1" })];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    const slow = gate();
    d.gate = slow.wait;
    const reading = t.read();
    noteTermTitle(t.client, "a", "\u2733 Task B", "s-1");
    expect(t.row()?.title).toBe("Task B");
    slow.open();
    await reading;
    expect(t.row()?.title).toBe("Task B");
    // A read that began after it settles whose it is: another session does not take it over.
    d.gate = null;
    d.rows = [kept("a", { title: "\u2733 Task B", session_id: "s-1" })];
    await t.read();
    d.rows = [kept("a", { title: "\u2733 Task B", session_id: "s-2" })];
    await t.read();
    expect(t.row()?.title).toBeNull();
  });

  it("a panel teaches nothing to the row of a runner that reports no titles", async () => {
    d.rows = [mkTerm("a")];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    noteTermTitle(t.client, "a", "Task B", "s-a");
    expect(t.row()?.title).toBeUndefined();
  });
});

describe("putting a terminal in a named group", () => {
  const corpora = { group: "g1", group_name: "Corpora", group_by: "you" as const };

  it("shows at once, and a read that began before the answer cannot take it back; the next one is the truth", async () => {
    d.rows = [kept("a")];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    const slow = gate();
    d.gate = slow.wait;
    const reading = t.read();
    const taken = gate();
    const move = placeTermRow(t.client, "a", corpora, () => taken.wait);
    expect(t.row()).toMatchObject(corpora);
    taken.open();
    await move;
    slow.open();
    await reading;
    expect(t.row()).toMatchObject(corpora);
    d.gate = null;
    d.rows = [kept("a", { group: "g2", group_name: "Elsewhere" })];
    await t.read();
    expect(t.row()?.group_name).toBe("Elsewhere");
  });

  it("a refusal puts back where it was; back under its project no field is left", async () => {
    d.rows = [kept("a", corpora)];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    const answered = gate();
    const move = placeTermRow(t.client, "a", {}, async () => {
      await answered.wait;
      throw new Error("no");
    });
    expect(Object.keys(t.row()!).filter((k) => k.startsWith("group"))).toEqual([]);
    answered.open();
    await expect(move).rejects.toThrow("no");
    expect(t.row()).toMatchObject(corpora);
  });

  it("two moves go out one after the other, and the second one refused leaves it where the first put it", async () => {
    d.rows = [kept("a")];
    const t = tab();
    await waitFor(() => expect(t.row()).toBeDefined());
    const sent: string[] = [];
    const first = placeTermRow(t.client, "a", corpora, async () => void sent.push("first"));
    const second = placeTermRow(t.client, "a", { group: "g2", group_name: "Fonts" }, async () => {
      sent.push("second");
      throw new Error("no");
    });
    await first;
    await expect(second).rejects.toThrow("no");
    expect(sent).toEqual(["first", "second"]);
    expect(t.row()?.group).toBe("g1");
  });
});

describe("the list on the page", () => {
  const noBusy = (): void => {};
  let joins = 0;
  function List() {
    const rows = useSwitchRows();
    joins += 1;
    return (
      <ul>
        {rows.map((r) => (
          <HubItem key={r.term.id} row={r} now={0} phone={false} onBusy={noBusy} />
        ))}
      </ul>
    );
  }
  async function page(rows: TermRow[]) {
    d.rows = rows;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <List />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getAllByTestId("hub-item")).toHaveLength(rows.length));
    await act(settle);
    // The query client tells its readers in a task of its own.
    return {
      read: () =>
        act(async () => {
          await client.invalidateQueries({ queryKey: ["terms"] });
          await settle();
        }),
    };
  }
  const item = (id: string) => screen.getAllByTestId("hub-item").find((e) => e.dataset.term === id)!;
  const order = () => screen.getAllByTestId("hub-item").map((e) => e.dataset.term);
  /** Acts while the daemon has not answered yet: what shows now is this tab's own doing. */
  async function before(patch: { open: () => void }, check: () => void) {
    await act(settle);
    check();
    patch.open();
    await act(settle);
    await act(settle);
  }
  function rename(id: string, value: string) {
    fireEvent.click(within(item(id)).getByTestId("hub-actions-menu"));
    fireEvent.click(within(item(id)).getByTestId("hub-act-rename"));
    const input = within(item(id)).getByTestId<HTMLInputElement>("hub-rename-input");
    fireEvent.change(input, { target: { value } });
    fireEvent.keyDown(input, { key: "Enter" });
  }

  it("renders nothing again while only the spinner of a title moves, and once when the title changes", async () => {
    const p = await page([kept("a", { title: "\u2810 Fix login" }), kept("b", { title: "Other" })]);
    joins = 0;
    badge.mockClear();
    for (const frame of ["\u2819", "\u2839", "\u2733"]) {
      (d.rows[0] as TermRow).title = `${frame} Fix login`;
      await p.read();
    }
    expect([joins, badge.mock.calls.length]).toEqual([0, 0]);
    (d.rows[0] as TermRow).title = "\u2819 Write tests";
    await p.read();
    expect(item("a").textContent).toContain("Write tests");
    expect(badge).toHaveBeenCalledTimes(1);
  });

  it("rename and pin show at once, send one request each and store nothing here", async () => {
    await page([kept("a"), kept("b", { started_unix: 2000 })]);
    expect(order()).toEqual(["b", "a"]);
    const patch = gate();
    d.patchGate = patch.wait;
    rename("a", "  build box ");
    fireEvent.click(within(item("a")).getByTestId("hub-pin"));
    await before(patch, () => {
      expect(item("a").textContent).toContain("build box");
      expect(order()).toEqual(["a", "b"]);
    });
    expect(d.patches.map((p) => p.patch)).toEqual([{ label: "build box", name_session: true }, { pinned: true }]);
    expect(loadPrefs()).toMatchObject({ labels: {}, pins: new Set() });
    expect(peekToasts()).toEqual([]);
    // Saving the name it has is no act.
    rename("a", "build box");
    await act(settle);
    expect(d.patches).toHaveLength(2);
  });

  it.each([
    [new TermsApiError(409, "urn:kb:errors:terminal-runner-too-old", "Conflict: old"), "the terminal runner on the host is too old to keep it"],
    [new TermsApiError(404, null, "Not Found: x"), "the terminal is gone"],
    [new TermsApiError(502, null, "Bad Gateway: runner down"), "runner down"],
  ])("a refused rename goes back with a sentence (%s)", async (fail, why) => {
    await page([kept("a", { label: "old name" })]);
    d.fail = fail;
    const patch = gate();
    d.patchGate = patch.wait;
    rename("a", "new name");
    await before(patch, () => expect(item("a").textContent).toContain("new name"));
    expect(item("a").textContent).toContain("old name");
    expect(peekToasts().map((t) => t.msg)).toEqual([`The label was not saved, so the old one is back: ${why}`]);
  });

  it("a refused pin goes back with a sentence", async () => {
    await page([kept("a", { pinned: true })]);
    d.fail = new Error("down");
    const pin = within(item("a")).getByTestId("hub-pin");
    const patch = gate();
    d.patchGate = patch.wait;
    fireEvent.click(pin);
    await before(patch, () => expect(pin.getAttribute("aria-pressed")).toBe("false"));
    expect(pin.getAttribute("aria-pressed")).toBe("true");
    expect(peekToasts().map((t) => t.msg)).toEqual(["The terminal was not unpinned: down"]);
  });

  it("with an older runner rename and pin stay in this browser", async () => {
    await page([mkTerm("a"), mkTerm("b", { started_unix: 2000 })]);
    rename("a", "build box");
    fireEvent.click(within(item("a")).getByTestId("hub-pin"));
    await act(settle);
    expect(order()).toEqual(["a", "b"]);
    expect(item("a").textContent).toContain("build box");
    expect(d.patches).toEqual([]);
    expect(loadPrefs()).toMatchObject({ labels: { a: "build box" }, pins: new Set(["a"]) });
  });
});
