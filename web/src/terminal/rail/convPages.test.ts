import { describe, expect, it } from "vitest";
import {
  LOAD_ALL_CAP,
  PAGE,
  TOO_MANY_MESSAGE,
  loadHead,
  loadOlder,
  mergeById,
  mergeNewest,
  mergeOlder,
  probeStart,
  windowContinues,
  type HeldState,
} from "./convPages";
import { mkRow, mkRows, stubFetchPage } from "./convServer.testkit";

const held = (rows: ReturnType<typeof mkRows>, total: number, over: Partial<HeldState> = {}): HeldState => ({
  rows,
  total,
  gen: "g1",
  reset: false,
  ...over,
});
const win = (rows: ReturnType<typeof mkRows>, total: number, gen = "g2") => ({ rows, total, gen });

describe("merge by id", () => {
  it("orders by n, dedupes by id and lets the later list win", () => {
    const a = mkRows(3);
    const b = [mkRow(2, a[1].n, { prompt: "newer" }), mkRow(4, 12)];
    const m = mergeById(a, b);
    expect(m.map((r) => r.n)).toEqual([3, 6, 9, 12]);
    expect(m[1].prompt).toBe("newer");
  });
  it("mergeOlder never replaces a held row", () => {
    const heldRows = mkRows(5).slice(2);
    const older = [mkRow(1, 3), mkRow(2, 6), mkRow(3, 9, { prompt: "stale" })];
    const m = mergeOlder(heldRows, older);
    expect(m.map((r) => r.id)).toEqual(mkRows(5).map((r) => r.id));
    expect(m[2].prompt).toBe("synthetic prompt 3");
  });
});

describe("mergeNewest", () => {
  it("the first window becomes the held rows", () => {
    const rows = mkRows(5);
    const h = mergeNewest(null, win(rows, 5));
    expect(h.rows).toEqual(rows);
    expect(h.reset).toBe(false);
    expect(h.gen).toBe("g2");
  });

  it("a window that overlaps the held rows is UNIONED, older rows kept", () => {
    const all = mkRows(301);
    const h = mergeNewest(held(all.slice(100, 300), 300), win(all.slice(201, 301), 301));
    expect(h.rows).toHaveLength(201);
    expect(h.rows[0].id).toBe(all[100].id);
    expect(h.rows[200].id).toBe(all[300].id);
    expect(h.total).toBe(301);
    expect(h.reset).toBe(false);
  });

  it("a new generation with the SAME total keeps what is held (capture time is in the gen)", () => {
    const all = mkRows(300);
    const h = mergeNewest(held(all.slice(100), 300), win(all.slice(200), 300, "g-later"));
    expect(h.rows).toHaveLength(200);
    expect(h.reset).toBe(false);
    expect(h.gen).toBe("g-later");
  });

  it("a window that abuts the held rows (every appended row is in it) is unioned", () => {
    const all = mkRows(150);
    const h = mergeNewest(held(all.slice(0, 100), 100), win(all.slice(100), 150));
    expect(h.rows).toHaveLength(150);
    expect(h.reset).toBe(false);
  });

  it("a window with a GAP after the held rows drops the older rows and raises reset", () => {
    const all = mkRows(300);
    const h = mergeNewest(held(all.slice(0, 100), 100), win(all.slice(200), 300));
    expect(h.rows).toEqual(all.slice(200));
    expect(h.reset).toBe(true);
  });

  it("a shared n with a different id (rewind) drops the older rows and raises reset", () => {
    const all = mkRows(300);
    const rewritten = [...all.slice(200)];
    rewritten[50] = mkRow(9999, rewritten[50].n);
    const h = mergeNewest(held(all.slice(100), 300), win(rewritten, 300));
    expect(h.rows).toEqual(rewritten);
    expect(h.reset).toBe(true);
  });

  it("a smaller total (shrink) drops the older rows and raises reset", () => {
    const all = mkRows(300);
    const h = mergeNewest(held(all.slice(100), 300), win(all.slice(199, 299), 299));
    expect(h.rows).toEqual(all.slice(199, 299));
    expect(h.reset).toBe(true);
  });

  it("a held row inside the window's range that the window lacks is a mismatch", () => {
    const all = mkRows(30);
    const holes = [...all.slice(10, 20), ...all.slice(21, 30)];
    const h = mergeNewest(held(all.slice(0, 30), 30), win(holes, 30));
    expect(h.rows).toEqual(holes);
    expect(h.reset).toBe(true);
  });

  it("nothing older held: a mismatch just replaces the window and raises no caption", () => {
    const all = mkRows(300);
    const other = all.slice(200).map((r, k) => mkRow(5000 + k, r.n));
    const h = mergeNewest(held(all.slice(200), 300), win(other, 300));
    expect(h.rows).toEqual(other);
    expect(h.reset).toBe(false);
  });

  it("an earlier reset flag survives a continuing window", () => {
    const all = mkRows(301);
    const h = mergeNewest(held(all.slice(100, 300), 300, { reset: true }), win(all.slice(201), 301));
    expect(h.reset).toBe(true);
  });

  it("windowContinues is false for an empty window", () => {
    expect(windowContinues(held(mkRows(3), 3), win([], 3))).toBe(false);
  });
});

describe("probing older pages against the server's windowing", () => {
  it("one probe lands a page that abuts the first held row (sparse ordinals)", async () => {
    const all = mkRows(300, 3);
    const calls: [number, number][] = [];
    const res = await loadOlder(all.slice(200), stubFetchPage(all, "g", calls), { expectGen: "g" });
    expect(res.kind).toBe("ok");
    if (res.kind !== "ok") return;
    expect(res.rows.map((r) => r.id)).toEqual(all.slice(100, 200).map((r) => r.id));
    expect(res.total).toBe(300);
    expect(calls).toEqual([[all[200].n - PAGE * 3, PAGE]]);
  });

  it("a dense older region follows next_cursor forward and still commits one page that abuts", async () => {
    const dense = Array.from({ length: 400 }, (_, k) => mkRow(k + 1, k + 1));
    const sparse = Array.from({ length: 100 }, (_, k) => mkRow(1000 + k, 1000 + (k + 1) * 10));
    const all = [...dense, ...sparse];
    const calls: [number, number][] = [];
    const res = await loadOlder(sparse, stubFetchPage(all, "g", calls), { expectGen: "g" });
    expect(res.kind).toBe("ok");
    if (res.kind !== "ok") return;
    expect(res.rows).toHaveLength(PAGE);
    expect(res.rows[PAGE - 1].id).toBe(dense[399].id);
    expect(calls.length).toBeGreaterThan(1);
  });

  it("a probe that lands past the boundary finds zero rows and doubles the span", async () => {
    const older = [mkRow(1, 0), mkRow(2, 300), mkRow(3, 600)];
    const heldRows = Array.from({ length: 100 }, (_, k) => mkRow(10 + k, 1000 + k));
    const all = [...older, ...heldRows];
    const calls: [number, number][] = [];
    const res = await loadOlder(heldRows, stubFetchPage(all, "g", calls), { expectGen: "g" });
    expect(res.kind).toBe("ok");
    if (res.kind !== "ok") return;
    expect(res.rows.map((r) => r.n)).toEqual([600]);
    expect(calls.map((c) => c[0])).toEqual([900, 800, 600]);
  });

  it("nothing older after probing down to ordinal 0 is `empty`", async () => {
    const all = mkRows(50);
    const calls: [number, number][] = [];
    const res = await loadOlder(all, stubFetchPage(all, "g", calls), { expectGen: "g" });
    expect(res.kind).toBe("empty");
    expect(calls[calls.length - 1][0]).toBe(0);
  });

  it("an answer from another capture generation is `changed`, never merged", async () => {
    const all = mkRows(300);
    const res = await loadOlder(all.slice(200), stubFetchPage(all, "g-other"), { expectGen: "g" });
    expect(res.kind).toBe("changed");
  });

  it("a vanished capture (null page) is `changed`", async () => {
    const res = await loadOlder(mkRows(5), async () => null, { expectGen: "g" });
    expect(res.kind).toBe("changed");
  });

  it("an answer whose cursor skips past the first held row is `changed`", async () => {
    const all = mkRows(300);
    const lying = async () => ({ rows: [all[10]], next_cursor: all[290].n, total: 300, capture_gen: "g" });
    const res = await loadOlder(all.slice(200), lying, { expectGen: "g" });
    expect(res.kind).toBe("changed");
  });

  it("loadHead walks from ordinal 0 to the first held row in one chain", async () => {
    const all = mkRows(300);
    const calls: [number, number][] = [];
    const res = await loadHead(all.slice(100), stubFetchPage(all, "g", calls), { expectGen: "g" });
    expect(res.kind).toBe("ok");
    if (res.kind !== "ok") return;
    expect(res.rows.map((r) => r.id)).toEqual(all.slice(0, 100).map((r) => r.id));
    expect(calls[0]).toEqual([0, 200]);
  });

  it("probeStart widens with the span and never goes below 0", () => {
    const rows = mkRows(300, 3).slice(200);
    expect(probeStart(rows)).toBe(rows[0].n - 300);
    expect(probeStart(rows, 2)).toBe(rows[0].n - 600);
    expect(probeStart(rows, 4)).toBe(0);
    expect(probeStart(mkRows(2), 1000)).toBe(0);
  });
});

describe("cap message", () => {
  it("names the total and the cap", () => {
    expect(LOAD_ALL_CAP).toBe(2000);
    expect(TOO_MANY_MESSAGE(2500)).toBe("Too many turns to load (2,500 above 2,000)");
  });
});
