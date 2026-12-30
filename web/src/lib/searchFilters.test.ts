import { describe, expect, it } from "vitest";
import { activeSearchFilters, NO_SEARCH_FILTERS, ofOneCorpus, searchFilters } from "./searchFilters";

const from = (s: string) => new URLSearchParams(s);
const EVERY =
  "category=note&folder=plans&tags=a,b&exclude_tags=c&status=open&severity=high&caps=code&since=week&since_field=created" +
  "&read=unread&session=s1&list=l1&read_from=1700000000&read_to=1700100000";

describe("the filters of a search", () => {
  it("are read once from the address", () => {
    expect(searchFilters(from(EVERY))).toEqual({
      category: "note",
      folder: "plans",
      tags: ["a", "b"],
      excludeTags: ["c"],
      status: ["open"],
      severity: ["high"],
      caps: ["code"],
      since: "week",
      sinceField: "created",
      read: ["unread"],
      session: "s1",
      list: "l1",
      readFrom: 1700000000,
      readTo: 1700100000,
    });
    expect(Object.values(searchFilters(from("q=x&kb=y&mode=keyword"))).every((v) => v === undefined)).toBe(true);
  });

  it("each is named in plain words", () => {
    expect(activeSearchFilters(from(EVERY)).map((f) => f.label).slice(0, 7)).toEqual([
      "Folder: plans",
      "Tag: a",
      "Tag: b",
      "Not tag: c",
      "Not read",
      "Made in the last week",
      "Contains code",
    ]);
    expect(activeSearchFilters(from("read_from=0")).map((f) => f.label)[0]).toMatch(/^Read since /);
  });

  it("each is taken away alone, and all of them together", () => {
    const apply = (off: Record<string, string | null>) => {
      const p = from(EVERY);
      for (const [k, v] of Object.entries(off)) v === null ? p.delete(k) : p.set(k, v);
      return p;
    };
    const all = activeSearchFilters(from(EVERY));
    for (const f of all) expect(activeSearchFilters(apply(f.off)).map((x) => x.key), f.key).toEqual(all.filter((x) => x.key !== f.key).map((x) => x.key));
    expect([...apply(NO_SEARCH_FILTERS).keys()]).toEqual([]);
  });

  it("a folder, a list and a session belong to one corpus", () => {
    expect(["folder=a", "list=a", "session=a", "tags=a", "read=read"].map((s) => ofOneCorpus(searchFilters(from(s))))).toEqual([
      true, true, true, false, false,
    ]);
  });
});
