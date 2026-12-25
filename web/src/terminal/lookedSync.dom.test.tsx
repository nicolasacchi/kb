// @vitest-environment jsdom
// What was looked at on one device is known on the other: the marks of this browser and the daemon's list.

import { act, cleanup, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermLook } from "../api/generated/TermLook";
import type { TermLookedWrite } from "../api/generated/TermLookedWrite";

const identity = vi.hoisted(() => ({ terminal_admitted: true }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => identity }));

import { __resetLooked, LOOKED_KEY, readMark, restoreMark, UNSENT_KEY, useLookedAt, writeMark } from "./looked";
import { LookedSync } from "./LookedSync";
import { BATCH, TERM_LOOKED_KEY } from "./lookedSync";

/** The daemon, with the rules of `terminal/looked.rs`. */
const daemon = { rev: 0, looks: [] as TermLook[], status: 200 };
const writes: TermLookedWrite[] = [];
const seenOf = (sid: string): number | undefined => daemon.looks.find((l) => l.session === sid)?.at;
const other = (sid: string, at: number, turn: string | null = null): void => {
  daemon.looks = [...daemon.looks.filter((l) => l.session !== sid), { session: sid, at, turn }];
  daemon.rev += 1;
};
function answer(init?: RequestInit): Response {
  if (daemon.status !== 200) return new Response(null, { status: daemon.status });
  if (init?.method === "POST") {
    const body = JSON.parse(String(init.body)) as TermLookedWrite;
    writes.push(body);
    for (const l of body.looks) if ((seenOf(l.session) ?? 0) < l.at) other(l.session, l.at, l.turn);
    for (const u of body.undo) {
      if (seenOf(u.session) !== u.at) continue;
      daemon.looks = daemon.looks.filter((l) => l.session !== u.session);
      if (u.was !== null) daemon.looks.push(u.was);
      daemon.rev += 1;
    }
  }
  return new Response(JSON.stringify({ rev: daemon.rev, looks: daemon.looks }), { headers: { "Content-Type": "application/json" } });
}

let qc: QueryClient;
let visibility: DocumentVisibilityState = "visible";
const Reader = (): null => {
  useLookedAt("s-any");
  return null;
};
const open = (reads = true) =>
  render(
    <QueryClientProvider client={qc}>
      <LookedSync />
      {reads ? <Reader /> : null}
    </QueryClientProvider>,
  );
/** As the event bridge does it. */
const event = (): Promise<void> => act(() => qc.invalidateQueries({ queryKey: TERM_LOOKED_KEY }));
const known = (): Promise<void> => waitFor(() => expect(qc.getQueryData(TERM_LOOKED_KEY)).toBeDefined());

beforeEach(() => {
  window.localStorage.clear();
  __resetLooked();
  Object.assign(daemon, { rev: 0, looks: [], status: 200 });
  writes.length = 0;
  identity.terminal_admitted = true;
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  vi.stubGlobal("fetch", vi.fn(async (_url: string, init?: RequestInit) => answer(init)));
});
afterEach(() => {
  cleanup();
  delete (document as unknown as Record<string, unknown>).visibilityState;
  vi.unstubAllGlobals();
});

describe("what was looked at, on every device", () => {
  it("the first time this browser's marks and the daemon's come together, the later look of each session", async () => {
    writeMark("s-both", { at: 10, turn: null });
    writeMark("s-here", { at: 20, turn: "t-0a" });
    other("s-both", 30);
    other("s-there", 5);
    open();
    await waitFor(() => expect(seenOf("s-here")).toBe(20), { timeout: 4_000 });
    expect(seenOf("s-both")).toBe(30);
    expect(["s-both", "s-here", "s-there"].map((s) => readMark(s)?.at)).toEqual([30, 20, 5]);
    await waitFor(() => expect(window.localStorage.getItem(UNSENT_KEY)).toBe("[]"));
  });

  it("a look here goes out a moment later, one there arrives with the event", async () => {
    open();
    await known();
    act(() => writeMark("s-a", { at: 100, turn: "t-0a" }));
    expect(writes).toEqual([]);
    await waitFor(() => expect(writes).toEqual([{ looks: [{ session: "s-a", at: 100, turn: "t-0a" }], undo: [] }]), { timeout: 4_000 });
    other("s-a", 200);
    await event();
    await waitFor(() => expect(readMark("s-a")?.at).toBe(200));
  });

  it("leaving the page sends at once, with a request that outlives it", async () => {
    open();
    await known();
    writeMark("s-a", { at: 100, turn: null });
    visibility = "hidden";
    document.dispatchEvent(new Event("visibilitychange", { bubbles: true }));
    expect(writes).toHaveLength(1);
    expect(vi.mocked(fetch).mock.calls.at(-1)?.[1]).toMatchObject({ method: "POST", keepalive: true });
  });

  it("Undo is one for every device, and not of a look that came after", async () => {
    other("s-a", 50);
    open();
    await waitFor(() => expect(readMark("s-a")?.at).toBe(50));
    act(() => writeMark("s-a", { at: 100, turn: null }));
    await waitFor(() => expect(seenOf("s-a")).toBe(100), { timeout: 4_000 });
    act(() => restoreMark("s-a", { at: 50, turn: null }));
    // What the daemon still says until it hears of it does not bring the mark back.
    await event();
    expect(readMark("s-a")?.at).toBe(50);
    await waitFor(() => expect(seenOf("s-a")).toBe(50), { timeout: 4_000 });

    act(() => writeMark("s-a", { at: 300, turn: null }));
    await waitFor(() => expect(seenOf("s-a")).toBe(300), { timeout: 4_000 });
    other("s-a", 400);
    act(() => restoreMark("s-a", null));
    await waitFor(() => expect(readMark("s-a")?.at).toBe(400), { timeout: 4_000 });
    expect(seenOf("s-a")).toBe(400);
  }, 20_000);

  it("one the daemon has forgotten is forgotten here; one it never heard of is not", async () => {
    other("s-old", 1);
    open();
    await waitFor(() => expect(readMark("s-old")?.at).toBe(1));
    daemon.status = 503;
    act(() => writeMark("s-new", { at: 100, turn: null }));
    await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([, i]) => i?.method === "POST")).toBe(true), { timeout: 4_000 });
    expect(JSON.parse(window.localStorage.getItem(UNSENT_KEY)!)).toEqual(["s-new"]);
    daemon.status = 200;
    daemon.looks = [];
    daemon.rev += 1;
    await event();
    await waitFor(() => expect(readMark("s-old")).toBeNull());
    expect(readMark("s-new")?.at).toBe(100);
    // The next one written takes it along.
    act(() => writeMark("s-newer", { at: 200, turn: null }));
    await waitFor(() => expect(seenOf("s-new")).toBe(100), { timeout: 4_000 });
  }, 20_000);

  it("many go out in parts", async () => {
    const all = Array.from({ length: BATCH + 10 }, (_, n) => [`s-${n}`, n + 1, null]);
    window.localStorage.setItem(LOOKED_KEY, JSON.stringify(all));
    __resetLooked();
    open();
    await waitFor(() => expect(daemon.looks).toHaveLength(BATCH + 10), { timeout: 8_000 });
    expect(writes.map((w) => w.looks.length)).toEqual([BATCH, 10]);
  }, 10_000);

  it("a daemon that keeps no marks leaves this browser its own, and is told nothing", async () => {
    daemon.status = 404;
    open();
    await waitFor(() => expect(fetch).toHaveBeenCalled());
    act(() => writeMark("s-a", { at: 100, turn: null }));
    await new Promise((r) => setTimeout(r, 1_700));
    expect(vi.mocked(fetch).mock.calls.every(([, i]) => i?.method === undefined)).toBe(true);
    expect(readMark("s-a")?.at).toBe(100);
    expect(window.localStorage.getItem(UNSENT_KEY)).toBeNull();
  });

  it("nothing is asked for a caller that is not admitted", async () => {
    identity.terminal_admitted = false;
    open();
    await new Promise((r) => setTimeout(r, 20));
    expect(fetch).not.toHaveBeenCalled();
  });
});
