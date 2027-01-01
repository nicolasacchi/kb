import { beforeEach, describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { finds, holdOrder, inOrder, openingChoice, rowTexts } from "./jumpRows";
import { buildSwitcher, type SwitcherModel, type SwitcherRow } from "./switcherModel";

const PREFS = { labels: {}, pins: new Set<string>() };
const build = (terms: TermRow[], cur: string | null = "a", live: ReturnType<typeof mkLive>[] = []): SwitcherModel =>
  buildSwitcher(terms, live, PREFS, {}, cur);
const at = (id: string, unix: number, o: Parameters<typeof mkTerm>[1] = {}) => mkTerm(id, { cwd: "/w/p", started_unix: unix, ...o });

describe("the row chosen when the list opens", () => {
  const rows = build([at("a", 1), at("b", 2), at("c", 3), at("d", 4, { blocked: true })]).flat;

  it("the one that was open before this one", () => expect(openingChoice(rows, "b")!.id).toBe("b"));
  it("without one, or with one that has ended, the one that needs him", () => {
    expect(openingChoice(rows, null)!.id).toBe("d");
    expect(openingChoice(rows, "gone")!.id).toBe("d");
  });
  it("nobody needs him: the first that is not this one; alone, this one", () => {
    const calm = build([at("a", 9), at("b", 2)]).flat;
    expect(openingChoice(calm, null)!.id).toBe("b");
    expect(openingChoice(build([at("a", 1)]).flat, null)!.id).toBe("a");
    expect(openingChoice([], "b")).toBeUndefined();
  });
});

describe("what a text finds", () => {
  it("no capitals, no accents, every word somewhere", () => {
    expect(finds("PERCHE citta", ["Perché la Città"])).toBe(true);
    expect(finds("città", ["CITTA"])).toBe(true);
    expect(finds("city la", ["Città", "la"])).toBe(false);
    expect(finds("  ", [])).toBe(true);
  });

  it("a row by its name, its project, its group and its session's name", () => {
    const row = build([at("a", 1, { group: "g1", group_name: "Exams", title: "vim" })], "z", [mkLive("s-a", { name: "Fix the importer", title: "Beat title" })]).flat[0];
    for (const q of ["importer", "p", "exam", "beat", "vim"]) expect(finds(q, rowTexts(row)), q).toBe(true);
    expect(finds("claude", rowTexts(row))).toBe(false);
  });
});

describe("the order while the list is open", () => {
  let last = new Map<string, SwitcherRow>();
  beforeEach(() => void (last = new Map()));
  const ids = (m: ReturnType<typeof inOrder>): string[] => m.flatMap((g) => g.rows.map((r) => r.id));

  it("the first nine have a number", () => {
    const many = build(Array.from({ length: 11 }, (_, i) => at(`t${i}`, i)), null);
    const o = holdOrder(null, many.groups)!;
    expect([...o.numbers.values()]).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9]);
    expect([...o.numbers.keys()]).toEqual(many.flat.slice(0, 9).map((r) => r.id));
  });

  it("a row that is moved elsewhere meanwhile moves nothing here; what is said of the row is new", () => {
    const o = holdOrder(null, build([at("a", 1), at("b", 2), at("c", 3)]).groups)!;
    const before = ids(inOrder(o, build([at("a", 1), at("b", 2), at("c", 3)]).groups, last));
    const moved = (n: number) => ({ order_fixed: true, order_at: n });
    const now = build([at("a", 1, { blocked: true, ...moved(2) }), at("b", 2, moved(0)), at("c", 3, moved(1))]);
    expect(now.flat.map((r) => r.id)).toEqual(["b", "c", "a"]);
    expect(holdOrder(o, now.groups)).toBe(o);
    expect(ids(inOrder(o, now.groups, last))).toEqual(before);
    expect(inOrder(o, now.groups, last)[0].rows.find((r) => r.id === "a")!.asks).toBe(true);
  });

  it("one that ends keeps its place and says so, one that starts goes under all the others without a number", () => {
    const first = build([at("a", 1), at("b", 2), at("c", 3)]).groups;
    const o = holdOrder(null, first)!;
    inOrder(o, first, last);
    const order = [...o.numbers.keys()];
    const gone = order[0];
    const left = [at("a", 1), at("b", 2), at("c", 3)].filter((t) => t.id !== gone);
    const next = holdOrder(o, build([...left, at("new", 9)], order[1]).groups)!;
    const rows = inOrder(next, build([...left, at("new", 9)], order[1]).groups, last);
    expect(ids(rows)).toEqual([...order, "new"]);
    expect(rows[0].rows[0]).toMatchObject({ run: "ended", asks: false, headline: "" });
    expect(rows.at(-1)!.label).toBe("Just started");
    expect(next.numbers.get(order[1])).toBe(2);
    expect(next.numbers.has("new")).toBe(false);
  });

  it("nothing to order yet: the first rows that come are the order", () => expect(holdOrder(null, [])).toBeNull());
});
