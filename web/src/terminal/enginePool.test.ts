// @vitest-environment jsdom
// The rules for keeping terminals open: who stays, who sleeps, who goes, and who hears the page.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient } from "@tanstack/react-query";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";

const premint = vi.hoisted(() => vi.fn<(id: string) => void>());
vi.mock("./ticketStash", () => ({ premintTicket: premint }));

import {
  COMING_MS,
  POOL_LIMITS,
  acquireEngine,
  clearPool,
  closeOpenTerminal,
  forgetMissing,
  lastShownOther,
  noteAsleep,
  openTerminals,
  peekEngine,
  prepareTerminal,
  releaseEngine,
  subscribeOpenTerminals,
  type EngineKind,
} from "./enginePool";
import { startBackAgain } from "./backAgain";
import { fakeEngine, type FakeEngine } from "./enginePool.testkit";
import { mkTerm } from "./hub/switchTestKit";
import { chooseView, noteTerms, resetOpenAsForTest } from "./openAs";

const D = POOL_LIMITS.desktop;

let visibility: string;

/** Show a terminal, as a panel does; the returned function is the panel leaving. */
function show(id: string, over: Parameters<typeof fakeEngine>[1] = {}): { engine: FakeEngine; leave: () => void; reused: boolean } {
  const got = acquireEngine(id, over.kind ?? "desktop", () => fakeEngine(id, over));
  return { engine: got.engine, reused: got.reused, leave: () => releaseEngine(id, got.token) };
}
/** Show it and leave it again. */
function visit(id: string, over: Parameters<typeof fakeEngine>[1] = {}): FakeEngine {
  const { engine, leave } = show(id, over);
  leave();
  return engine;
}
const ids = (): string[] => openTerminals().map((t) => t.id);
const asleep = (): string[] =>
  openTerminals()
    .filter((t) => t.asleep)
    .map((t) => t.id);
function turn(to: "visible" | "hidden"): void {
  visibility = to;
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers();
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  premint.mockReset();
});
afterEach(() => {
  clearPool();
  delete (document as unknown as Record<string, unknown>).visibilityState;
  vi.useRealTimers();
});

describe("shown, parked, asleep, gone", () => {
  it("a terminal that is left is parked and handed out again as it is", () => {
    const { engine, leave } = show("a");
    expect(openTerminals()).toEqual([{ id: "a", shown: true, asleep: false }]);
    leave();
    expect(engine.log).toEqual(["park"]);
    expect(openTerminals()).toEqual([{ id: "a", shown: false, asleep: false }]);
    expect(peekEngine("a", "desktop")).toBe(engine);
    const again = show("a");
    expect(again.engine).toBe(engine);
    expect(again.reused).toBe(true);
    expect(engine.disposed).toBe(false);
  });

  it("one that never went live, or was refused since, is not kept", () => {
    const never = visit("a", { live: false });
    expect(never.disposed).toBe(true);
    expect(ids()).toEqual([]);
    const refused = visit("b");
    refused.live = false;
    expect(peekEngine("b", "desktop")).toBeNull();
    const again = show("b");
    expect(again.engine).not.toBe(refused);
    expect(refused.disposed).toBe(true);
  });

  it("parked for a minute it sleeps, and half an hour later it is gone", () => {
    const engine = visit("a");
    vi.advanceTimersByTime(D.sleepAfterMs - 1);
    expect(engine.log).toEqual(["park"]);
    vi.advanceTimersByTime(1);
    expect(engine.log).toEqual(["park", "sleep"]);
    expect(asleep()).toEqual(["a"]);
    vi.advanceTimersByTime(D.dropAfterMs - 1);
    expect(engine.disposed).toBe(false);
    vi.advanceTimersByTime(1);
    expect(engine.disposed).toBe(true);
    expect(ids()).toEqual([]);
  });

  it("a socket that carries nothing while parked stays open until the terminal is dropped", () => {
    const engine = visit("a", { quiet: true });
    vi.advanceTimersByTime(D.dropAfterMs - 1);
    expect(engine.log).toEqual(["park"]);
    vi.advanceTimersByTime(1);
    expect(engine.disposed).toBe(true);
  });

  it("showing it stops its clock", () => {
    const engine = visit("a");
    show("a");
    vi.advanceTimersByTime(D.sleepAfterMs + D.dropAfterMs);
    expect(engine.log).toEqual(["park"]);
    expect(engine.disposed).toBe(false);
  });

  it("at most three parked sockets on a desktop, one on a phone: the older ones sleep at once", () => {
    const [a, , , d] = ["a", "b", "c", "d"].map((id) => visit(id));
    expect(asleep()).toEqual(["a"]);
    expect(a.log).toEqual(["park", "sleep"]);
    expect(d.log).toEqual(["park"]);
    clearPool();
    visit("p", { kind: "phone" });
    visit("q", { kind: "phone" });
    expect(asleep()).toEqual(["p"]);
  });

  it("an ended one has no socket to keep: it counts as asleep at once and is still shown again", () => {
    const { engine, leave } = show("a");
    engine.over = true;
    leave();
    expect(asleep()).toEqual(["a"]);
    expect(show("a").engine).toBe(engine);
  });

  it("an engine that lost its connection by itself is asleep, and goes when its time is up", () => {
    const engine = visit("a");
    noteAsleep(engine);
    expect(asleep()).toEqual(["a"]);
    vi.advanceTimersByTime(D.dropAfterMs);
    expect(engine.disposed).toBe(true);
    // Said of a shown one it means nothing.
    const { engine: b } = show("b");
    noteAsleep(b);
    expect(asleep()).toEqual([]);
  });
});

describe("limits", () => {
  it("six are kept on a desktop: the one not looked at for longest goes, whatever the opening order", () => {
    const held = ["a", "b", "c", "d", "e", "f"].map((id) => visit(id));
    visit("a");
    show("g");
    expect(ids()).toEqual(["a", "c", "d", "e", "f", "g"]);
    expect(held[1].disposed).toBe(true);
    expect(held[0].disposed).toBe(false);
  });

  it("an ended one goes before any other", () => {
    ["a", "b", "c", "d", "e", "f"].forEach((id) => visit(id, { over: id === "e" }));
    show("g");
    expect(ids()).toEqual(["a", "b", "c", "d", "f", "g"]);
  });

  it("two on screen are never the ones to go: neither for the count, nor for the memory, nor with their rows", () => {
    show("left", { size: D.bytes });
    show("right", { size: D.bytes });
    for (const id of ["1", "2", "3", "4", "5", "6", "7"]) visit(id);
    expect(ids()).toEqual(["left", "right"]);
    forgetMissing(new Set());
    expect(ids()).toEqual(["left", "right"]);
    expect(openTerminals().map((t) => t.shown)).toEqual([true, true]);
  });

  it("the parked sockets are counted without the two on screen", () => {
    show("left");
    show("right");
    for (const id of ["1", "2", "3"]) visit(id);
    expect(asleep()).toEqual([]);
    visit("4");
    expect(asleep()).toEqual(["1"]);
  });

  it("one of the two leaves: only that one is parked, and the other is the last one shown", () => {
    const { engine: left, leave } = show("left");
    const { engine: right } = show("right");
    right.log.length = 0;
    leave();
    expect(left.log).toEqual(["park"]);
    expect(right.log).toEqual([]);
    expect(lastShownOther("left")).toBe("right");
  });

  it("over the memory budget parked ones go, never the one on screen", () => {
    const a = visit("a", { size: D.bytes / 2 });
    const b = show("b", { size: D.bytes });
    expect(a.disposed).toBe(true);
    expect(b.engine.disposed).toBe(false);
    expect(ids()).toEqual(["b"]);
  });

  it("a phone's engine is not handed to a desktop panel, nor the reverse; the terminal keeps its place", () => {
    const phone = visit("a", { kind: "phone" });
    visit("b");
    expect(peekEngine("a", "desktop")).toBeNull();
    const { engine } = show("a");
    expect(phone.disposed).toBe(true);
    expect(engine.kind).toBe<EngineKind>("desktop");
    expect(ids()).toEqual(["a", "b"]);
  });
});

describe("who holds it", () => {
  it("a late cleanup with an old token does not park what a newer panel shows", () => {
    const first = show("a");
    first.leave();
    const second = show("a");
    first.leave();
    expect(openTerminals()).toEqual([{ id: "a", shown: true, asleep: false }]);
    expect(first.engine.log).toEqual(["park"]);
    second.leave();
    expect(first.engine.log).toEqual(["park", "park"]);
  });

  it("a second panel for a terminal on screen gets an engine of its own, unlisted and gone with the panel", () => {
    const first = show("a");
    const second = show("a");
    expect(second.engine).not.toBe(first.engine);
    expect(ids()).toEqual(["a"]);
    second.leave();
    expect(second.engine.disposed).toBe(true);
    expect(first.engine.log).toEqual([]);
    expect(openTerminals()).toEqual([{ id: "a", shown: true, asleep: false }]);
  });

  it("Close forgets it, shown or not, and the panel's own cleanup after it changes nothing", () => {
    const { engine, leave } = show("a");
    closeOpenTerminal("a");
    closeOpenTerminal("nobody");
    expect(engine.log).toEqual(["dispose"]);
    leave();
    expect(engine.log).toEqual(["dispose"]);
    expect(ids()).toEqual([]);
  });

  it("rows that left the list take their engines along, except the one on screen", () => {
    const a = visit("a");
    visit("b");
    const c = show("c");
    forgetMissing(new Set(["b"]));
    expect(ids()).toEqual(["b", "c"]);
    expect(a.disposed).toBe(true);
    c.leave();
    forgetMissing(new Set(["b"]));
    expect(ids()).toEqual(["b"]);
  });

  it("lastShownOther follows the reader, not the opening order", () => {
    visit("a");
    visit("b");
    visit("a");
    show("c");
    expect(lastShownOther("c")).toBe("a");
    expect(lastShownOther("a")).toBe("c");
    clearPool();
    expect(lastShownOther("c")).toBeNull();
  });
});

describe("prepareTerminal", () => {
  it("wakes a sleeping one; without one it fetches a ticket ahead; the shown one is left alone", () => {
    const engine = visit("a");
    vi.advanceTimersByTime(D.sleepAfterMs);
    prepareTerminal("a");
    expect(engine.log).toEqual(["park", "sleep", "wake"]);
    expect(asleep()).toEqual([]);
    expect(premint).not.toHaveBeenCalled();
    prepareTerminal("b");
    expect(premint.mock.calls).toEqual([["b"]]);
    const shown = show("c");
    prepareTerminal("c");
    expect(shown.engine.log).toEqual([]);
  });

  it("a press that may be a scroll connects nothing: the sleeping one gets its ticket, and the one seen last stays connected", () => {
    const a = visit("a", { kind: "phone" });
    const b = visit("b", { kind: "phone", quiet: true });
    expect(asleep()).toEqual(["a"]);
    prepareTerminal("a", true);
    expect(a.log).toEqual(["park", "sleep"]);
    expect(asleep()).toEqual(["a"]);
    expect(premint.mock.calls).toEqual([["a"]]);
    // The connected one goes on at such a press as at any other.
    prepareTerminal("b", true);
    expect(b.log).toEqual(["park", "unpark early", "wake"]);
    expect(premint).toHaveBeenCalledTimes(1);
  });

  it("one that opens as its conversation is not made ready: no ticket, and its kept engine sleeps on", () => {
    noteTerms([mkTerm("a", { harness: "omp" }), mkTerm("b", { harness: "omp" })]);
    chooseView("a", "conversation");
    chooseView("b", "conversation");
    const engine = visit("a");
    vi.advanceTimersByTime(D.sleepAfterMs);
    prepareTerminal("a");
    prepareTerminal("b");
    expect(engine.log).toEqual(["park", "sleep"]);
    expect(premint).not.toHaveBeenCalled();
    resetOpenAsForTest();
    prepareTerminal("b");
    expect(premint.mock.calls).toEqual([["b"]]);
  });

  it("a press that leads nowhere: it sleeps again after its minute", () => {
    const engine = visit("a");
    vi.advanceTimersByTime(D.sleepAfterMs);
    prepareTerminal("a");
    vi.advanceTimersByTime(D.sleepAfterMs);
    expect(engine.log).toEqual(["park", "sleep", "wake", "sleep"]);
  });

  it("a silent one goes on at the press; when that leads nowhere it is silent again and keeps its half hour", () => {
    const engine = visit("a", { quiet: true });
    prepareTerminal("a");
    expect(engine.log).toEqual(["park", "unpark early", "wake"]);
    expect(engine.quietSocket()).toBe(false);
    vi.advanceTimersByTime(COMING_MS - 1);
    expect(engine.log).toEqual(["park", "unpark early", "wake"]);
    vi.advanceTimersByTime(1);
    expect(engine.log).toEqual(["park", "unpark early", "wake", "park again"]);
    expect(engine.quietSocket()).toBe(true);
    vi.advanceTimersByTime(D.dropAfterMs - COMING_MS - 1);
    expect(engine.log).not.toContain("sleep");
    expect(engine.disposed).toBe(false);
    vi.advanceTimersByTime(1);
    expect(engine.disposed).toBe(true);
  });

  it("shown in time it is not silenced; when another one was opened instead it is; a second press counts anew", () => {
    const a = visit("a", { quiet: true });
    const b = visit("b", { quiet: true });
    prepareTerminal("a");
    show("a");
    vi.advanceTimersByTime(COMING_MS * 2);
    expect(a.log).toEqual(["park", "unpark early", "wake"]);
    prepareTerminal("b");
    show("c");
    vi.advanceTimersByTime(COMING_MS - 1);
    prepareTerminal("b");
    vi.advanceTimersByTime(COMING_MS - 1);
    expect(b.log).toEqual(["park", "unpark early", "wake", "wake"]);
    vi.advanceTimersByTime(1);
    expect(b.log).toEqual(["park", "unpark early", "wake", "wake", "park again"]);
  });

  it("a silent one that opens as its conversation stays silent", () => {
    noteTerms([mkTerm("a", { harness: "omp" })]);
    chooseView("a", "conversation");
    const engine = visit("a", { quiet: true });
    prepareTerminal("a");
    expect(engine.log).toEqual(["park"]);
    resetOpenAsForTest();
  });

  it("a switch back puts one parked terminal to sleep, not two: the old panel leaves before the new one shows", () => {
    for (const id of ["a", "b", "c", "d"]) visit(id);
    const e = show("e");
    expect(asleep()).toEqual(["a"]);
    prepareTerminal("a");
    expect(asleep()).toEqual(["b"]);
    e.leave();
    show("a");
    expect(asleep()).toEqual(["b"]);
  });

  it("a phone, with room for one, keeps the pressed terminal awake through the switch", () => {
    const a = visit("a", { kind: "phone" });
    visit("b", { kind: "phone" });
    const c = show("c", { kind: "phone" });
    expect(asleep()).toEqual(["a"]);
    prepareTerminal("a");
    c.leave();
    show("a", { kind: "phone" });
    expect(a.log).toEqual(["park", "sleep", "wake"]);
    expect(asleep()).toEqual(["b"]);
  });

  it("pressed, but another one was opened: it counts as parked again", () => {
    for (const id of ["a", "b", "c", "d"]) visit(id);
    const e = show("e");
    prepareTerminal("a");
    e.leave();
    expect(asleep()).toEqual(["b"]);
    show("b");
    // Behind b the three used last stay open: e, a and d.
    expect(asleep()).toEqual(["c"]);
  });
});

describe("the page", () => {
  it("only the shown one is woken by the network, and by a tab that comes back", () => {
    const a = visit("a");
    const { engine: b } = show("b");
    a.log.length = 0;
    window.dispatchEvent(new Event("online"));
    window.dispatchEvent(new Event("pageshow"));
    expect(b.log).toEqual(["wake", "wake"]);
    expect(a.log).toEqual([]);
    turn("hidden");
    expect(a.log).toEqual(["hidden", "sleep"]);
    expect(b.log).toEqual(["wake", "wake", "hidden"]);
    turn("visible");
    expect(a.log).toEqual(["hidden", "sleep", "visible"]);
    expect(b.log.slice(3)).toEqual(["visible", "wake"]);
  });

  it("two side by side are both woken, both keep running in a hidden tab, and the ones parked behind them sleep", () => {
    const parked = visit("parked");
    const { engine: left } = show("left");
    const { engine: right } = show("right");
    for (const e of [parked, left, right]) e.log.length = 0;
    window.dispatchEvent(new Event("online"));
    expect([left.log, right.log, parked.log]).toEqual([["wake"], ["wake"], []]);
    turn("hidden");
    expect([left.log, right.log, parked.log]).toEqual([["wake", "hidden"], ["wake", "hidden"], ["hidden", "sleep"]]);
    expect(asleep()).toEqual(["parked"]);
  });

  it("a theme change reaches the parked ones too", () => {
    const a = visit("a");
    window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    expect(a.log).toEqual(["park", "theme"]);
  });

  it("the daemon answers again: the terminals on screen are told, the kept ones and a hidden tab are not", async () => {
    vi.useRealTimers();
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const stop = startBackAgain(client, { subscribe: () => () => undefined });
    const cutAndBack = async (): Promise<void> => {
      const down = { queryKey: ["x"], queryFn: () => Promise.reject(new TypeError("Failed to fetch")) };
      await client.fetchQuery(down).catch(() => undefined);
      await client.fetchQuery({ queryKey: ["y"], queryFn: () => 1, staleTime: 0 });
    };
    const kept = visit("a");
    const { engine } = show("b");
    kept.log.length = 0;
    await cutAndBack();
    expect(engine.log).toEqual(["nudge"]);
    expect(kept.log).toEqual([]);
    turn("hidden");
    engine.log.length = 0;
    await cutAndBack();
    expect(engine.log).not.toContain("nudge");
    turn("visible");
    clearPool();
    engine.log.length = 0;
    await cutAndBack();
    expect(engine.log).toEqual([]);
    stop();
  });

  it("with nothing held it listens to nothing", () => {
    const { engine } = show("a");
    clearPool();
    engine.log.length = 0;
    window.dispatchEvent(new Event("online"));
    turn("hidden");
    window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    expect(engine.log).toEqual([]);
  });
});

describe("the list", () => {
  it("keeps its identity until something in it changes, and says so once per change", () => {
    const heard = vi.fn();
    const stop = subscribeOpenTerminals(heard);
    const { leave } = show("a");
    const first = openTerminals();
    expect(heard).toHaveBeenCalledTimes(1);
    window.dispatchEvent(new Event("online"));
    forgetMissing(new Set(["a"]));
    expect(openTerminals()).toBe(first);
    expect(heard).toHaveBeenCalledTimes(1);
    leave();
    expect(openTerminals()).not.toBe(first);
    expect(heard).toHaveBeenCalledTimes(2);
    stop();
    clearPool();
    expect(heard).toHaveBeenCalledTimes(2);
  });
});
