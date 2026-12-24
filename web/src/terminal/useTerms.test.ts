// The list read as presented (HELD READ, LAST-KNOWN FACTS), with the daemon's
// real shape for a terminal that does not answer: every runner fact an explicit null.
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryObserver } from "@tanstack/react-query";
import type { TermRow } from "../api/terms";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";

// `list` is what the daemon answers; `script`, when set, answers by read number (1-based) instead,
// and a read it answers with null fails.
const h = vi.hoisted(() => ({
  list: [] as unknown[],
  reads: 0,
  script: null as ((read: number) => unknown[] | null) | null,
}));
vi.mock("../api/terms", async (orig) => ({
  ...(await orig<typeof import("../api/terms")>()),
  listTerms: async () => {
    h.reads += 1;
    const answer = h.script === null ? h.list : h.script(h.reads);
    if (answer === null) throw new Error("daemon down");
    return answer;
  },
}));

import { groupHub } from "./hub/hubGroups";
import { UNPLACED_PROJECT, joinHub, orderHub } from "./hub/termHub";
import { loadPrefs, loadTermFacts, rememberNames, type StorageLike } from "./hub/termPrefs";
import {
  MAX_HELD_READS,
  STALE_CONFIRM_MS,
  carryTermFacts,
  holdStale,
  isHeldTerm,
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
    // Its heading says "Not answering"; its own line says something else.
    expect(rows[0].activity).toMatchObject({
      headline: "Nothing else is known about this terminal",
      exitCode: null,
      since: null,
    });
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
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/elsewhere", harness: "codex", started: 500, sid: "s-a" });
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
  const b = live("b");
  const NONE = new Set<string>();
  const calm = (rows: TermRow[]) => ({ rows, held: NONE, chain: 0 });

  it("holds a row that answered last time and is stale now as its previous row", () => {
    const read = holdStale(calm([a, b]), [staleWire("a"), live("b")]);
    expect(read.rows[0]).toBe(a);
    expect([...read.held]).toEqual(["a"]);
    expect(read.chain).toBe(1);
  });

  it("does not hold a row that was already a held row: a second stale read is the truth", () => {
    const read = holdStale({ rows: [a], held: new Set(["a"]), chain: 1 }, [staleWire("a")]);
    expect(read.rows[0].stale).toBe(true);
    expect(read.held.size).toBe(0);
    expect(read.chain).toBe(0);
  });

  it("the settling read holds ANOTHER terminal that misses its first probe just then", () => {
    // A was held; in the read that settles A, B is stale for the first time. B is alive as far as
    // anyone knows: shown as ended here it could stay so until some unrelated read.
    const read = holdStale({ rows: [a, b], held: new Set(["a"]), chain: 1 }, [live("a"), staleWire("b")]);
    expect(read.rows[1]).toBe(b);
    expect([...read.held]).toEqual(["b"]);
    expect(read.chain).toBe(2);
  });

  it("in one settling read: the one held before is stale now, the newly stale one is held", () => {
    const read = holdStale({ rows: [a, b], held: new Set(["a"]), chain: 1 }, [staleWire("a"), staleWire("b")]);
    expect([read.rows[0].stale, read.rows[1]]).toEqual([true, b]);
    expect([...read.held]).toEqual(["b"]);
  });

  it("after MAX_HELD_READS held reads in a row the next read holds nothing", () => {
    const last = { rows: [a, b], held: new Set(["a"]), chain: MAX_HELD_READS };
    const read = holdStale(last, [live("a"), staleWire("b")]);
    expect(read.rows[1].stale).toBe(true);
    expect([read.held.size, read.chain]).toEqual([0, 0]);
    // One short of the cap it still holds.
    expect(holdStale({ ...last, chain: MAX_HELD_READS - 1 }, [live("a"), staleWire("b")]).rows[1]).toBe(b);
  });

  it("has nothing to hold on the first read, for a new id, for a dead pane, or after an ended row", () => {
    expect(holdStale(null, [staleWire("a")]).rows[0].stale).toBe(true);
    expect(holdStale(calm([live("b")]), [staleWire("a")]).rows[0].stale).toBe(true);
    expect(holdStale(calm([a]), [staleWire("a", { pane_dead: true })]).rows[0].pane_dead).toBe(true);
    const ended = live("a", { pane_dead: true });
    expect(holdStale(calm([ended]), [staleWire("a")]).rows[0].stale).toBe(true);
    const wasStale = staleWire("a");
    expect(holdStale(calm([wasStale]), [staleWire("a")]).held.size).toBe(0);
  });

  it("passes a read with no stale row through untouched", () => {
    const raw = [live("a"), live("b", { pane_dead: true })];
    expect(holdStale(calm([a]), raw).rows).toBe(raw);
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
    expect(loadTermFacts(s).get("a")).toEqual({ cwd: "/w/a-proj", harness: "codex", started: 500, sid: "s-a" });
  });
});

describe("a stale terminal keeps its session, so every surface names it the same", () => {
  // The exact sequence of the report: alive with a native session name, then `{id, stale: true}` with
  // every other fact null (the session id too), while the session's live row is still reported.
  const alive = live("st1", { harness: "claude", cwd: "/home/dev/project/folio", session_id: "s-st-1" });
  const gone = (): TermRow => staleWire("st1", { session_id: null });
  const liveRow = {
    session_id: "s-st-1",
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    confidence: "observed",
    since_unix: 500,
    since_secs: 10,
    resume: "r",
    blocked: false,
    name: "Importer that will go stale",
    name_source: "native",
    last_tool: "Edit",
  } as LiveStatusRow;
  const named = (rows: TermRow[], prefs = NOPREFS) => {
    const [r] = joinHub(rows, [liveRow], prefs);
    return [r.title, r.titleSource, r.project, r.run, r.activity.headline];
  };

  it("the name comes from the session's live row on a surface with no name memory at all", () => {
    const m = newTermsMemory();
    expect(named(presentTerms(m, [alive], null))).toEqual([
      "Importer that will go stale",
      "native",
      "folio",
      "working",
      "Last tool started: Edit",
    ]);
    presentTerms(m, [gone()], null); // the held read
    const rows = presentTerms(m, [gone()], null);
    expect(rows[0]).toMatchObject({ stale: true, session_id: "s-st-1", cwd: "/home/dev/project/folio" });
    // No remembered names here (the Terminals page never wrote any): same title as everywhere else.
    expect(named(rows)).toEqual(["Importer that will go stale", "native", "folio", "ended", "Not answering"]);
    // And with them (the list, the preview card): the same row, the same title.
    const withMemory = {
      ...NOPREFS,
      names: { st1: { name: "Importer that will go stale", source: "native" as const, sid: "s-st-1", at: 1 } },
    };
    expect(named(rows, withMemory)).toEqual(named(rows));
  });

  it("a reload keeps the session too", () => {
    const s = mem();
    presentTerms(newTermsMemory(), [alive], s);
    const rows = presentTerms(newTermsMemory(), [gone()], s);
    expect(rows[0].session_id).toBe("s-st-1");
    expect(named(rows).slice(0, 2)).toEqual(["Importer that will go stale", "native"]);
  });

  it("a session the terminal had already lost while it answered is not brought back", () => {
    const s = mem();
    const m = newTermsMemory();
    carryTermFacts(m, [alive], s);
    carryTermFacts(m, [{ ...alive, session_id: null }], s);
    expect(loadTermFacts(s).get("st1")).toEqual({ cwd: "/home/dev/project/folio", harness: "claude", started: 500 });
    const [row] = carryTermFacts(m, [gone()], s);
    expect(row.session_id).toBeNull();
    // Its carried harness and start time still tell it from another terminal of the project.
    expect(named([row])).toEqual(["folio, claude, 00:08", "fallback", "folio", "ended", "Not answering"]);
    // Nor after a reload.
    expect(carryTermFacts(newTermsMemory(), [gone()], s)[0].session_id).toBeNull();
  });

  it("a stale row that names a session itself is left as it is, and that session is the one carried after it", () => {
    const s = mem();
    const m = newTermsMemory();
    carryTermFacts(m, [alive], s);
    expect(carryTermFacts(m, [staleWire("st1", { session_id: "s-other" })], s)[0].session_id).toBe("s-other");
    // The next stale read names none: the newest known session is carried, not the one before it.
    expect(carryTermFacts(m, [gone()], s)[0].session_id).toBe("s-other");
    expect(loadTermFacts(s).get("st1")?.sid).toBe("s-other");
    // A stale terminal never seen answering that names a session keeps it the same way.
    expect(carryTermFacts(m, [gone(), staleWire("nv1", { session_id: "s-nv" })], s)[1].session_id).toBe("s-nv");
    expect(carryTermFacts(m, [gone(), staleWire("nv1")], s)[1].session_id).toBe("s-nv");
  });
});

describe("the settling read is never a poll", () => {
  afterEach(() => {
    vi.useRealTimers();
    h.script = null;
  });

  function watch(retry: boolean | number = false) {
    vi.useFakeTimers();
    h.reads = 0;
    const client = new QueryClient({ defaultOptions: { queries: { retry, retryDelay: 100 } } });
    const observer = new QueryObserver(client, termsQueryOptions);
    const stop = observer.subscribe(() => {});
    return {
      client,
      result: () => observer.getCurrentResult(),
      row: (id: string): TermRow | undefined => observer.getCurrentResult().data?.find((r) => r.id === id),
      done: () => {
        stop();
        client.clear();
      },
    };
  }
  const both = (a: TermRow, b: TermRow) => [a, b];

  it("a live terminal that misses one probe during another's settling read is never shown as ended", async () => {
    // Read 2: A misses a probe. Read 3 (A's settling read): A answers, B misses one. Then both answer.
    h.script = (n) =>
      n === 2
        ? both(staleWire("a"), live("b"))
        : n === 3
          ? both(live("a"), staleWire("b"))
          : both(live("a"), live("b"));
    const w = watch();
    const everStale = new Set<string>();
    const stop = w.client.getQueryCache().subscribe(() => {
      for (const r of w.result().data ?? []) if (r.stale) everStale.add(r.id);
    });
    await vi.advanceTimersByTimeAsync(0);
    await w.client.invalidateQueries({ queryKey: ["terms"] }); // read 2
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS); // read 3: B is stale, and held
    expect(h.reads).toBe(3);
    expect([w.row("a")?.stale, w.row("b")?.stale]).toEqual([false, false]);
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS); // read 4 settles B
    expect(h.reads).toBe(4);
    expect([w.row("a")?.stale, w.row("b")?.stale]).toEqual([false, false]);
    expect([...everStale]).toEqual([]);
    // Settled: nothing reads the list by itself any more.
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(h.reads).toBe(4);
    stop();
    w.done();
  });

  it("two holders missing probes in turn for ever cost MAX_HELD_READS settling reads, not a read every three seconds", async () => {
    // Read 1: both answer. From then on they take turns being stale: A, B, A, B, ...
    h.script = (n) =>
      n === 1
        ? both(live("a"), live("b"))
        : n % 2 === 0
          ? both(staleWire("a"), live("b"))
          : both(live("a"), staleWire("b"));
    const w = watch();
    await vi.advanceTimersByTimeAsync(0);
    await w.client.invalidateQueries({ queryKey: ["terms"] }); // read 2: A is stale, and held
    expect([h.reads, w.row("a")?.stale]).toEqual([2, false]);

    await vi.advanceTimersByTimeAsync(10 * 60_000);
    // One settling read per held read, and the last of them holds nothing.
    expect(h.reads).toBe(2 + MAX_HELD_READS);
    w.done();
  });

  it("the same pattern as a pure sequence: never more than MAX_HELD_READS held reads in a row", () => {
    const m = newTermsMemory();
    let run = 0;
    let longest = 0;
    let unheld = 0;
    for (let n = 1; n <= 200; n++) {
      presentTerms(
        m,
        n === 1 ? both(live("a"), live("b")) : n % 2 === 0 ? both(staleWire("a"), live("b")) : both(live("a"), staleWire("b")),
        null,
      );
      const held = (m.last?.held.size ?? 0) > 0;
      run = held ? run + 1 : 0;
      longest = Math.max(longest, run);
      if (!held) unheld += 1;
    }
    expect(longest).toBe(MAX_HELD_READS);
    expect(unheld).toBeGreaterThanOrEqual(Math.floor(200 / (MAX_HELD_READS + 1)));
  });

  it("a settling read that fails is tried once more, and a success then settles it", async () => {
    h.script = (n) => (n === 1 ? [live("a")] : n === 2 ? [staleWire("a")] : n === 3 ? null : [live("a")]);
    const w = watch();
    await vi.advanceTimersByTimeAsync(0);
    await w.client.invalidateQueries({ queryKey: ["terms"] });
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS); // read 3 fails
    expect([h.reads, w.result().isError, w.row("a")?.stale]).toEqual([3, true, false]);
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS); // read 4, the one retry
    expect([h.reads, w.result().isError, w.row("a")?.stale]).toEqual([4, false, false]);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(h.reads).toBe(4);
    w.done();
  });

  it("after the retry fails too the held row reads stale, the failure still shows, and nothing more is read", async () => {
    h.script = (n) => (n === 1 ? [live("a")] : n === 2 ? [staleWire("a")] : null);
    const w = watch();
    await vi.advanceTimersByTimeAsync(0);
    await w.client.invalidateQueries({ queryKey: ["terms"] });
    const readAt = w.result().dataUpdatedAt;
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS);
    expect([h.reads, w.row("a")?.stale]).toEqual([3, false]); // one failure does not give up
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS);
    expect(h.reads).toBe(4);
    expect(w.row("a")).toMatchObject({ stale: true, cwd: "/w/a-proj", harness: "codex" });
    expect(w.result().isError).toBe(true);
    // The rows were rewritten, not read: they are as old as the last read that succeeded.
    expect(w.result().dataUpdatedAt).toBe(readAt);
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    expect(h.reads).toBe(4);
    w.done();
  });

  it("a row shown from the previous read is told apart from one that answered, until the next read settles it", async () => {
    h.script = (n) => (n === 1 ? both(live("a"), live("b")) : both(staleWire("a"), live("b")));
    const w = watch();
    expect(isHeldTerm(w.client, "a")).toBe(false);
    await vi.advanceTimersByTimeAsync(0);
    expect(isHeldTerm(w.client, "a")).toBe(false);
    await w.client.invalidateQueries({ queryKey: ["terms"] });
    expect(w.row("a")?.stale).toBe(false);
    expect([isHeldTerm(w.client, "a"), isHeldTerm(w.client, "b")]).toEqual([true, false]);
    expect(isHeldTerm(new QueryClient(), "a")).toBe(false);
    await vi.advanceTimersByTimeAsync(STALE_CONFIRM_MS);
    expect([w.row("a")?.stale, isHeldTerm(w.client, "a")]).toEqual([true, false]);
    w.done();
  });

  it("a read that succeeds after the give-up tells the truth again", async () => {
    h.script = (n) => (n === 1 ? [live("a")] : n === 2 ? [staleWire("a")] : n <= 4 ? null : [live("a")]);
    const w = watch();
    await vi.advanceTimersByTimeAsync(0);
    await w.client.invalidateQueries({ queryKey: ["terms"] });
    await vi.advanceTimersByTimeAsync(2 * STALE_CONFIRM_MS);
    expect(w.row("a")?.stale).toBe(true);
    await w.client.invalidateQueries({ queryKey: ["terms"] });
    expect([h.reads, w.row("a")?.stale, w.result().isError]).toEqual([5, false, false]);
    w.done();
  });

  it("the client's own retry of a failing read does not add settling reads", async () => {
    // Every read after the held one fails, and each is retried once by the client (as the app's is).
    h.script = (n) => (n === 1 ? [live("a")] : n === 2 ? [staleWire("a")] : null);
    const w = watch(1);
    await vi.advanceTimersByTimeAsync(0);
    await w.client.invalidateQueries({ queryKey: ["terms"] });
    await vi.advanceTimersByTimeAsync(10 * 60_000);
    // Two settling reads, each two attempts.
    expect(h.reads).toBe(6);
    expect(w.row("a")?.stale).toBe(true);
    expect(w.result().isError).toBe(true);
    w.done();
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
