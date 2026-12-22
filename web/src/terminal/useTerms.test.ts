// The list read as presented (HELD READ, LAST-KNOWN FACTS), with the daemon's
// real shape for a terminal that does not answer: every runner fact an explicit null.
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryObserver } from "@tanstack/react-query";
import type { TermRow } from "../api/terms";

const h = vi.hoisted(() => ({ list: [] as unknown[], reads: 0 }));
vi.mock("../api/terms", async (orig) => ({
  ...(await orig<typeof import("../api/terms")>()),
  listTerms: async () => {
    h.reads += 1;
    return h.list;
  },
}));

import { groupHub } from "./hub/hubGroups";
import { UNPLACED_PROJECT, joinHub, orderHub } from "./hub/termHub";
import { loadPrefs, loadTermFacts, rememberNames, type StorageLike } from "./hub/termPrefs";
import {
  STALE_CONFIRM_MS,
  carryTermFacts,
  holdStale,
  newTermsMemory,
  presentTerms,
  termsQueryOptions,
} from "./useTerms";

/** Byte for byte what the runner lists for a socket whose holder is gone (kb-server wire.rs, the stale golden). */
function staleWire(id: string, o: Partial<TermRow> = {}): TermRow {
  const row = JSON.parse(
    `{"id":"${id}","harness":null,"cwd":null,"started_unix":null,"resume_sid":null,"pane_pid":null,"cols":null,"rows":null,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":0,"anchor_pid":null,"stale":true}`,
  ) as TermRow;
  return { ...row, ...o };
}

function live(id: string, o: Partial<TermRow> = {}): TermRow {
  return {
    id,
    harness: "codex",
    cwd: `/w/${id}-proj`,
    started_unix: 500,
    resume_sid: null,
    pane_pid: 7,
    cols: 120,
    rows: 40,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 1,
    anchor_pid: null,
    stale: false,
    session_id: `s-${id}`,
    state: "working",
    blocked: false,
    ...o,
  };
}

function mem(): StorageLike & { reads: number; writes: number } {
  const data = new Map<string, string>();
  const s = {
    reads: 0,
    writes: 0,
    getItem: (k: string) => {
      s.reads++;
      return data.get(k) ?? null;
    },
    setItem: (k: string, v: string) => {
      s.writes++;
      data.set(k, v);
    },
    removeItem: (k: string) => {
      s.writes++;
      data.delete(k);
    },
  };
  return s;
}

const NOPREFS = { labels: {}, pins: new Set<string>() };
const facts = (r: TermRow) => [r.cwd, r.harness, r.started_unix, r.cols, r.rows, r.pane_pid];

describe("carryTermFacts", () => {
  it("a terminal that stops answering keeps the cwd, harness, start time and size it last reported", () => {
    const m = newTermsMemory();
    carryTermFacts(m, [live("a"), live("b", { cwd: "/w/other" })], null);
    const [a, b] = carryTermFacts(m, [staleWire("a"), live("b", { cwd: "/w/other" })], null);
    expect(facts(a)).toEqual(["/w/a-proj", "codex", 500, 120, 40, 0]);
    expect(a.stale).toBe(true);
    expect(b.cwd).toBe("/w/other");

    const rows = joinHub([a, b], [], NOPREFS);
    expect(rows[0]).toMatchObject({ project: "a-proj", run: "ended", tier: "ended" });
    expect(rows[0].activity.headline).toBe("Not answering");
    expect(rows[0].term).toMatchObject({ harness: "codex", started_unix: 500 });
  });

  it("carries the same way when the list arrives with '' and 0 instead of nulls", () => {
    const m = newTermsMemory();
    carryTermFacts(m, [live("a")], null);
    const filled = staleWire("a", { harness: "", cwd: "", started_unix: 0, pane_pid: 0, cols: 0, rows: 0 });
    expect(facts(carryTermFacts(m, [filled], null)[0])).toEqual(["/w/a-proj", "codex", 500, 120, 40, 0]);
  });

  it("a stale terminal nobody saw answering is whole (no null) and files under its own heading, not '/'", () => {
    const [gone, a] = carryTermFacts(newTermsMemory(), [staleWire("deadbeef"), live("a")], null);
    expect(facts(gone)).toEqual(["", "", 0, 0, 0, 0]);

    const rows = joinHub([gone, a], [], NOPREFS);
    expect(rows[0]).toMatchObject({
      project: UNPLACED_PROJECT,
      run: "ended",
      title: "deadbeef",
      titleSource: "fallback",
    });
    expect(rows[0].activity).toMatchObject({ headline: "Not answering", exitCode: null, since: null });
    const groups = groupHub(orderHub(rows).rows);
    expect(groups.map((g) => [g.project, g.live.length, g.ended.length])).toEqual([
      ["a-proj", 1, 0],
      ["Not answering", 0, 1],
    ]);
  });

  it("the carry-over stops the moment the row answers again with real facts", () => {
    const m = newTermsMemory();
    carryTermFacts(m, [live("a")], null);
    carryTermFacts(m, [staleWire("a")], null);
    const back = live("a", { cwd: "/w/moved", harness: "claude", started_unix: 900, cols: 80, rows: 24 });
    expect(carryTermFacts(m, [back], null)[0]).toBe(back); // a row that answers is taken at its word, untouched
    // And what it said is what a later silence carries.
    expect(facts(carryTermFacts(m, [staleWire("a")], null)[0])).toEqual(["/w/moved", "claude", 900, 80, 24, 0]);
  });

  it("a row that answers is never patched, even with a fact missing", () => {
    const m = newTermsMemory();
    carryTermFacts(m, [live("a")], null);
    expect(carryTermFacts(m, [live("a", { cwd: "" })], null)[0].cwd).toBe("");
  });

  it("a dead pane keeps the facts it reports itself", () => {
    const dead = live("a", { pane_dead: true, exit_code: 1 });
    expect(carryTermFacts(newTermsMemory(), [dead], null)[0]).toBe(dead);
  });

  it("the facts are forgotten when the id leaves the list, in memory and in storage", () => {
    const m = newTermsMemory();
    const s = mem();
    carryTermFacts(m, [live("a"), live("b")], s);
    expect([...loadTermFacts(s).keys()]).toEqual(["a", "b"]);
    carryTermFacts(m, [live("b")], s);
    expect([...loadTermFacts(s).keys()]).toEqual(["b"]);
    const [a] = carryTermFacts(m, [staleWire("a"), live("b")], s);
    expect(facts(a)).toEqual(["", "", 0, 0, 0, 0]);
    expect(joinHub([a], [], NOPREFS)[0].project).toBe(UNPLACED_PROJECT);
  });

  it("forgetting the facts keeps the terminal's remembered name for the names store to prune", () => {
    const m = newTermsMemory();
    const s = mem();
    carryTermFacts(m, [live("a")], s);
    rememberNames([{ id: "a", title: "Fix login", source: "derived" }], s);
    carryTermFacts(m, [], s);
    expect(loadPrefs(s).names.a).toMatchObject({ name: "Fix login" });
    expect(loadPrefs(s).names.a).not.toHaveProperty("facts");
  });

  it("a reload still files a stale terminal in its project", () => {
    const s = mem();
    carryTermFacts(newTermsMemory(), [live("a", { cwd: "/w/alpha", harness: "omp", started_unix: 777 })], s);
    // The page reloads: a new memory, only storage remembers. The size was page-life memory.
    const [a] = carryTermFacts(newTermsMemory(), [staleWire("a")], s);
    expect(facts(a)).toEqual(["/w/alpha", "omp", 777, 0, 0, 0]);
    const [row] = joinHub([a], [], NOPREFS);
    expect(row).toMatchObject({ project: "alpha", run: "ended" });
    expect(row.term.harness).toBe("omp");
  });

  it("writes storage only when a remembered fact changes, never per read", () => {
    const m = newTermsMemory();
    const s = mem();
    carryTermFacts(m, [live("a"), live("b")], s);
    expect(s.writes).toBe(1);
    const { reads, writes } = s;
    carryTermFacts(m, [live("a"), live("b")], s);
    carryTermFacts(m, [live("a", { cols: 200, rows: 50 }), live("b", { state: "waiting", blocked: true })], s);
    carryTermFacts(m, [staleWire("a"), live("b")], s);
    expect(s.reads).toBe(reads);
    expect(s.writes).toBe(writes);
    carryTermFacts(m, [live("a", { cwd: "/w/elsewhere" }), live("b")], s);
    expect(s.writes).toBe(writes + 1);
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/elsewhere", harness: "codex", started: 500 });
  });

  it("asks storage once for a stale id it knows nothing about, not on every read", () => {
    const m = newTermsMemory();
    const s = mem();
    carryTermFacts(m, [staleWire("z")], s);
    const { reads } = s;
    expect(reads).toBeGreaterThan(0);
    carryTermFacts(m, [staleWire("z")], s);
    carryTermFacts(m, [staleWire("z")], s);
    expect(s.reads).toBe(reads);
    expect(s.writes).toBe(0);
  });

  it("storage that refuses everything changes nothing for the page's own memory", () => {
    const refusing: StorageLike = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("quota");
      },
      removeItem: () => {
        throw new Error("denied");
      },
    };
    const m = newTermsMemory();
    carryTermFacts(m, [live("a")], refusing);
    expect(carryTermFacts(m, [staleWire("a")], refusing)[0].cwd).toBe("/w/a-proj");
  });
});

describe("holdStale", () => {
  const a = live("a");
  const NONE = new Set<string>();

  it("holds a row that answered last time and is stale now as its previous row", () => {
    const read = holdStale({ rows: [a, live("b")], held: NONE }, [staleWire("a"), live("b")]);
    expect(read.rows[0]).toBe(a);
    expect([...read.held]).toEqual(["a"]);
  });

  it("does not hold a row that was already a held row", () => {
    const read = holdStale({ rows: [a], held: new Set(["a"]) }, [staleWire("a")]);
    expect(read.rows[0].stale).toBe(true);
    expect(read.held.size).toBe(0);
  });

  it("has nothing to hold on the first read, for a new id, for a dead pane, or after an ended row", () => {
    expect(holdStale(null, [staleWire("a")]).rows[0].stale).toBe(true);
    expect(holdStale({ rows: [live("b")], held: NONE }, [staleWire("a")]).rows[0].stale).toBe(true);
    expect(holdStale({ rows: [a], held: NONE }, [staleWire("a", { pane_dead: true })]).rows[0].pane_dead).toBe(true);
    const ended = live("a", { pane_dead: true });
    expect(holdStale({ rows: [ended], held: NONE }, [staleWire("a")]).rows[0].stale).toBe(true);
    const wasStale = staleWire("a");
    expect(holdStale({ rows: [wasStale], held: NONE }, [staleWire("a")]).held.size).toBe(0);
  });

  it("passes a read with no stale row through untouched", () => {
    const raw = [live("a"), live("b", { pane_dead: true })];
    expect(holdStale({ rows: [a], held: NONE }, raw).rows).toBe(raw);
  });
});

describe("presentTerms: a one-read blip is not shown", () => {
  const shown = (seq: TermRow[][], s: StorageLike | null = null): string[] => {
    const m = newTermsMemory();
    return seq.map((raw) => {
      const [row] = presentTerms(m, raw, s);
      return row.pane_dead ? "ended" : row.stale ? "stale" : "alive";
    });
  };

  it("alive, stale, alive shows alive three times", () => {
    expect(shown([[live("a")], [staleWire("a")], [live("a")]])).toEqual(["alive", "alive", "alive"]);
  });

  it("alive, stale, stale shows alive, alive, stale", () => {
    expect(shown([[live("a")], [staleWire("a")], [staleWire("a")], [staleWire("a")]])).toEqual([
      "alive",
      "alive",
      "stale",
      "stale",
    ]);
  });

  it("stale in the first read is stale at once", () => {
    expect(shown([[staleWire("a")], [staleWire("a")]])).toEqual(["stale", "stale"]);
  });

  it("a dead pane is never held back", () => {
    expect(shown([[live("a")], [staleWire("a", { pane_dead: true })]])).toEqual(["alive", "ended"]);
    expect(shown([[live("a")], [live("a", { pane_dead: true })]])).toEqual(["alive", "ended"]);
  });

  it("every blip gets its own one-read hold", () => {
    expect(shown([[live("a")], [staleWire("a")], [live("a")], [staleWire("a")], [staleWire("a")]])).toEqual([
      "alive",
      "alive",
      "alive",
      "alive",
      "stale",
    ]);
  });

  it("the held read is the previous row itself, and the stale read after it carries its facts", () => {
    const m = newTermsMemory();
    const [first] = presentTerms(m, [live("a")], null);
    const [held] = presentTerms(m, [staleWire("a")], null);
    expect(held).toBe(first);
    const [gone] = presentTerms(m, [staleWire("a")], null);
    expect(gone.stale).toBe(true);
    expect(facts(gone)).toEqual(["/w/a-proj", "codex", 500, 120, 40, 0]);
  });

  it("a terminal first seen stale beside a held one is stale at once", () => {
    const m = newTermsMemory();
    presentTerms(m, [live("a")], null);
    const [a, b] = presentTerms(m, [staleWire("a"), staleWire("b")], null);
    expect([a.stale, b.stale]).toEqual([false, true]);
  });

  it("a held read writes nothing to storage and teaches the memory nothing", () => {
    const s = mem();
    const m = newTermsMemory();
    presentTerms(m, [live("a")], s);
    const { reads, writes } = s;
    presentTerms(m, [staleWire("a")], s);
    expect([s.reads, s.writes]).toEqual([reads, writes]);
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/a-proj", harness: "codex", started: 500 });
  });
});

describe("the terms query settles a held read", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("reads once more after a held read, shows the truth, and then stops reading", async () => {
    vi.useFakeTimers();
    h.reads = 0;
    h.list = [live("a")];
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const observer = new QueryObserver(client, termsQueryOptions);
    const stop = observer.subscribe(() => {});
    const row = (): TermRow | undefined => observer.getCurrentResult().data?.[0];

    await vi.advanceTimersByTimeAsync(0);
    expect([h.reads, row()?.stale]).toEqual([1, false]);
    // Nothing reads the list by itself while every terminal answers.
    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.reads).toBe(1);

    h.list = [staleWire("a")];
    await client.invalidateQueries({ queryKey: ["terms"] });
    expect([h.reads, row()?.stale]).toEqual([2, false]); // the blip is held

    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS);
    expect(h.reads).toBe(3);
    expect(row()).toMatchObject({ stale: true, cwd: "/w/a-proj", harness: "codex" });

    await vi.advanceTimersByTimeAsync(60_000);
    expect(h.reads).toBe(3);
    stop();
    client.clear();
  });

  it("a blip that passes costs one extra read and never shows", async () => {
    vi.useFakeTimers();
    h.reads = 0;
    h.list = [live("a")];
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const observer = new QueryObserver(client, termsQueryOptions);
    const seen: boolean[] = [];
    const stop = observer.subscribe((r) => {
      const a = r.data?.[0];
      if (a !== undefined) seen.push(a.stale);
    });
    await vi.advanceTimersByTimeAsync(0);
    h.list = [staleWire("a")];
    await client.invalidateQueries({ queryKey: ["terms"] });
    h.list = [live("a")];
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS + 60_000);
    expect(h.reads).toBe(3);
    expect(seen.length).toBeGreaterThan(0);
    expect(seen).not.toContain(true);
    stop();
    client.clear();
  });
});
