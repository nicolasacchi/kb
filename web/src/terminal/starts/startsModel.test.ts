// What the launcher offers first: the rows, their order, what each starts and
// where its last line leads. Pure rules, no DOM.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { mkTerm } from "../hub/switchTestKit";
import type { TermLaunch } from "../launches/launchesApi";
import {
  GO_ON_SECS,
  doorProject,
  goOnTarget,
  lastActive,
  rowKey,
  searchRows,
  shownFolder,
  startRows,
  startTarget,
  usualModel,
  type StartsInput,
} from "./startsModel";
import { NOW_SECS, mkProject, mkStarts } from "./startsTestKit";

const NOW_MS = NOW_SECS * 1000;

const rowsOf = (projects: ReturnType<typeof mkProject>[], o: Partial<StartsInput> = {}) => {
  const answer = o.answer ?? mkStarts(projects);
  return startRows({
    answer,
    latest: answer,
    door: null,
    terms: [],
    termsKnown: true,
    saved: [],
    made: [],
    gone: [],
    canFullscreen: [],
    fullscreen: {},
    nowMs: NOW_MS,
    ...o,
  });
};
const names = (rows: { name: string }[]) => rows.map((r) => r.name);
const ended = (reason: string, sid: string | null): TermRow["ended"] =>
  ({ reason, resume: { available: true, resume_sid: sid } }) as unknown as TermRow["ended"];

describe("what a row says", () => {
  it("shows the home folder as ~, and is called Home folder when it is that", () => {
    expect(shownFolder("/home/ada/w/garden")).toBe("~/w/garden");
    expect(shownFolder("/Users/ada")).toBe("~");
    expect(shownFolder("/root/w")).toBe("~/w");
    for (const kept of ["/rooted", "/home", "/w/home/ada", "/srv/garden"]) expect(shownFolder(kept)).toBe(kept);
    const { all } = rowsOf([mkProject("ada", { cwd: "/home/ada" }), mkProject("garden", { cwd: "/home/ada/garden" })]);
    expect(names(all)).toEqual(["Home folder", "garden"]);
    // It is sent as it is.
    expect(all.map((r) => [r.folder, r.cwd])).toEqual([["~", "/home/ada"], ["~/garden", "/home/ada/garden"]]);
  });

  it("names the tool, the usual model, the screen and the day; what is unknown is left out", () => {
    const projects = [mkProject("garden"), mkProject("kitchen", { harness: "claude", active_unix: NOW_SECS - 3 * 86_400 })];
    const { all } = rowsOf(projects, {
      answer: mkStarts(projects, { models: { omp: "luna-6" } }),
      canFullscreen: ["omp"],
      fullscreen: { omp: true },
    });
    const day = lastActive(NOW_SECS - 3600, NOW_MS);
    expect(all.map((r) => r.meta)).toEqual([`omp · usually luna-6 · full screen · ${day}`, "Claude Code · 3d ago"]);
    expect(lastActive(NOW_SECS, NOW_MS)).toBe("today");
    expect(lastActive(0, NOW_MS)).toBe("");
    expect(usualModel(mkStarts([]), "constructor")).toBeUndefined();
  });

  it("starts what it says, and never sends the model it shows", () => {
    const projects = [mkProject("garden"), mkProject("kitchen", { harness: "claude" })];
    const { all } = rowsOf(projects, {
      answer: mkStarts(projects, { models: { omp: "luna-6" } }),
      canFullscreen: ["omp"],
      fullscreen: { omp: true },
    });
    expect(all.map(startTarget)).toEqual([
      { harness: "omp", cwd: "/w/garden", renderer: "fullscreen" },
      { harness: "claude", cwd: "/w/kitchen" },
    ]);
  });
});

describe("full screen", () => {
  const full = (o: Partial<StartsInput>) => rowsOf([mkProject("garden")], o).all[0].fullscreen;
  it("is how the newest terminal of the tool runs, else what this browser started last, and off where it cannot be", () => {
    const old = mkTerm("a", { harness: "omp", started_unix: 10, renderer: "fullscreen" });
    const newer = mkTerm("b", { harness: "omp", started_unix: 20 });
    const canFullscreen = ["omp"];
    expect(full({ canFullscreen, terms: [old] })).toBe(true);
    expect(full({ canFullscreen, terms: [old, newer], fullscreen: { omp: true } })).toBe(false);
    expect(full({ canFullscreen, fullscreen: { omp: true } })).toBe(true);
    expect(full({ canFullscreen, terms: [mkTerm("c", { renderer: "fullscreen" })] })).toBe(false);
    expect(full({ terms: [old], fullscreen: { omp: true } })).toBe(false);
  });
});

describe("which rows, in which order", () => {
  const seven = ["a", "b", "c", "d", "e", "f", "g"].map((n) => mkProject(n));

  it("five first, in the daemon's order, and all of them in the full list", () => {
    const { short, all, door } = rowsOf(seven);
    expect(door).toBeNull();
    expect(names(short)).toEqual(["a", "b", "c", "d", "e"]);
    expect(names(all)).toEqual(["a", "b", "c", "d", "e", "f", "g"]);
  });

  it("a tool or a folder that cannot be launched is no row", () => {
    expect(names(rowsOf([mkProject("a", { harness: "kimi" }), mkProject("b", { cwd: "rel" }), mkProject("c")]).all)).toEqual(["c"]);
  });

  it("a saved launch hides its project in the short list only, and not when it has a prompt, a timer or another tool", () => {
    const saved = (o: Partial<TermLaunch>): TermLaunch => ({ id: "l_1", name: "x", harness: "omp", cwd: "/w/b", ...o });
    const short = (l: TermLaunch) => names(rowsOf(seven, { saved: [l] }).short);
    expect(short(saved({}))).toEqual(["a", "c", "d", "e", "f"]);
    expect(names(rowsOf(seven, { saved: [saved({})] }).all)).toContain("b");
    const timer = { at: "07:30", days: [1], zone: "UTC" } as TermLaunch["timer"];
    for (const o of [{ prompt: "go" }, { timer }, { harness: "claude" }, { cwd: "/w/z" }]) expect(short(saved(o))).toContain("b");
  });

  it("a project this browser made is first until kb has a session of it", () => {
    const made = [{ cwd: "/w/new", harness: "claude", at: NOW_SECS }];
    const [first, ...rest] = rowsOf([mkProject("a")], { made }).all;
    expect([first.name, first.harness, first.next, names(rest)]).toEqual(["new", "claude", null, ["a"]]);
    expect(names(rowsOf([mkProject("a"), mkProject("new")], { made }).all)).toEqual(["a", "new"]);
    expect(names(rowsOf([mkProject("a")], { made, gone: [{ cwd: "/w/new", at: NOW_SECS + 1 }] }).all)).toEqual(["a"]);
    expect(names(rowsOf([], { made: [{ cwd: "/w/new", harness: "nosuch", at: 1 }] }).all)).toEqual([]);
  });

  it("a folder found gone is not offered until a newer session was there", () => {
    const gone = [{ cwd: "/w/a", at: NOW_SECS - 100 }];
    expect(names(rowsOf(seven, { gone }).all)).not.toContain("a");
    const back = [mkProject("a", { last_start_unix: NOW_SECS - 50 }), mkProject("b")];
    expect(names(rowsOf(back, { gone }).all)).toEqual(["a", "b"]);
  });
});

describe("the door's project", () => {
  const answer = mkStarts(["a", "b", "c", "d", "e", "f", "g"].map((n) => mkProject(n)));
  const rows = (door: Parameters<typeof doorProject>[0], terms: TermRow[] = [], o: Partial<StartsInput> = {}) =>
    rowsOf([], { answer, terms, door: doorProject(door, answer, terms), ...o });

  it("stands first, with four more below it, wherever it is in the list", () => {
    const r = rows({ project: "g" });
    expect(r.door?.name).toBe("g");
    expect(names(r.short)).toEqual(["a", "b", "c", "d"]);
    expect(r.all).toHaveLength(7);
  });

  it("is shown although a saved launch hides it", () => {
    const r = rows({ project: "b" }, [], { saved: [{ id: "l_1", name: "x", harness: "omp", cwd: "/w/b" }] });
    expect(r.door?.name).toBe("b");
    expect(names(r.short)).not.toContain("b");
  });

  it("of a terminal is found by its folder, else by its project", () => {
    expect(doorProject({ term: "t" }, answer, [mkTerm("t", { cwd: "/w/c" })])?.id).toBe("p-c");
    expect(doorProject({ term: "t" }, answer, [mkTerm("t", { cwd: "/w/c-two", project: "c" })])?.id).toBe("p-c");
  });

  it("of an address is its id first: another project can have that word for its name", () => {
    const labelled = mkStarts([mkProject("shop", { id: "p-1", cwd: "/w/one" }), mkProject("The shop", { id: "shop", cwd: "/w/two" })]);
    expect(doorProject({ project: "shop" }, labelled, [])?.cwd).toBe("/w/two");
    expect(doorProject({ term: "t" }, labelled, [mkTerm("t", { cwd: "/t/copy", project: "shop" })])?.cwd).toBe("/w/two");
    // Without an id of that word the name still finds it.
    expect(doorProject({ project: "The shop" }, labelled, [])?.cwd).toBe("/w/two");
  });

  it("that the daemon does not know yet is made from the terminal: its folder, its tool, its screen", () => {
    const t = mkTerm("t", { cwd: "/w/new", harness: "omp", renderer: "fullscreen" });
    const r = rows({ term: "t" }, [t], { canFullscreen: ["omp"] });
    expect(r.door).toMatchObject({ name: "new", cwd: "/w/new", harness: "omp", fullscreen: true, next: null });
    expect(r.all[0].name).toBe("new");
    expect(doorProject({ project: "new" }, answer, [t])?.cwd).toBe("/w/new");
  });

  it("is nothing without a folder, a terminal or a door", () => {
    const lost = { ...mkTerm("t"), cwd: null, harness: null, stale: true } as unknown as TermRow;
    expect(doorProject({ term: "t" }, answer, [lost])).toBeNull();
    expect(doorProject({ term: "x" }, answer, [])).toBeNull();
    expect(doorProject({ project: "zzz" }, answer, [])).toBeNull();
    expect(doorProject(undefined, answer, [])).toBeNull();
  });
});

describe("the last session", () => {
  const next = (terms: TermRow[], last: Parameters<typeof mkProject>[1] = {}) => rowsOf([mkProject("garden", last)], { terms }).all[0].next;
  const other = { session_id: null };

  it("opens the terminal it runs in, however that terminal is known to be its own", () => {
    for (const o of [
      { session_id: "s-garden" },
      { ...other, resume_sid: "s-garden" },
      { ...other, session_hint: { session_id: "s-garden", via: "cwd" as const } },
    ]) {
      expect(next([mkTerm("t1", o)]), JSON.stringify(o)).toEqual({ kind: "open", term: "t1", name: "Work on garden" });
    }
  });

  it("opens a paused terminal too", () => {
    expect(next([mkTerm("t1", { ...other, ended: ended("paused_memory", "s-garden") })])).toMatchObject({ kind: "open", term: "t1" });
  });

  it("offers nothing before the list of terminals was read: the session may run in one of them", () => {
    for (const harness of ["omp", "claude"]) expect(rowsOf([mkProject("garden", { harness })], { termsKnown: false }).all[0].next).toBeNull();
  });

  it("goes on when its terminal ended, or when it had none", () => {
    expect(next([mkTerm("t1", { ...other, ended: ended("oom_kill", "s-garden") })])).toMatchObject({ kind: "goon" });
    expect(next([])).toMatchObject({ kind: "goon", label: "Work on garden" });
  });

  it("offers nothing while it runs elsewhere, or its terminal only does not answer", () => {
    expect(next([], { last: { running: true } })).toBeNull();
    expect(next([mkTerm("t1", { session_id: "s-garden", stale: true })])).toBeNull();
  });

  it("offers nothing after seven days, in a tool that cannot be launched, or for an id that cannot be resumed", () => {
    expect(next([], { last: { active_unix: NOW_SECS - GO_ON_SECS } })).not.toBeNull();
    expect(next([], { last: { active_unix: NOW_SECS - GO_ON_SECS - 1 } })).toBeNull();
    expect(next([], { last: { harness: "kimi" } })).toBeNull();
    expect(next([], { last: { session_id: "-x" } })).toBeNull();
  });

  it("goes on in its own tool and folder, and says which tool when the row's is another", () => {
    const n = next([], { harness: "omp", last: { harness: "claude", cwd: "/w/garden/shed" } });
    expect(n).toMatchObject({ kind: "goon", label: "Work on garden (Claude Code)" });
    expect(n?.kind === "goon" && goOnTarget(n.last)).toEqual({
      harness: "claude",
      cwd: "/w/garden/shed",
      sid: "s-garden",
      name: "Work on garden",
    });
  });

  it("comes from the newest answer, while the rows stay those of the first; the row is another target then", () => {
    const answer = mkStarts([mkProject("garden"), mkProject("kitchen")]);
    const latest = mkStarts([mkProject("kitchen"), mkProject("porch"), mkProject("garden", { last: { session_id: "s-new", name: "New work" } })]);
    const before = rowsOf([], { answer });
    const after = rowsOf([], { answer, latest });
    expect(names(after.all)).toEqual(["garden", "kitchen"]);
    expect(after.all[0].next).toMatchObject({ label: "New work" });
    expect(rowKey(after.all[0])).not.toBe(rowKey(before.all[0]));
    expect(rowKey(after.all[1])).toBe(rowKey(before.all[1]));
  });
});

describe("search", () => {
  const { all } = rowsOf([mkProject("Café Garden", { cwd: "/home/ada/w/cafe" }), mkProject("kitchen"), mkProject("garden-shed")]);
  it("finds every word in the name or the folder, without case or accents, and keeps the order", () => {
    expect(names(searchRows(all, "GARDEN"))).toEqual(["Café Garden", "garden-shed"]);
    expect(names(searchRows(all, "w cafe"))).toEqual(["Café Garden"]);
    expect(names(searchRows(all, "shed gard"))).toEqual(["garden-shed"]);
    expect(names(searchRows(all, "~/w"))).toEqual(["Café Garden"]);
    expect(searchRows(all, "  ")).toHaveLength(3);
    expect(searchRows(all, "attic")).toEqual([]);
  });
});
