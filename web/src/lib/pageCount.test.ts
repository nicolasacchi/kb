import { describe, expect, it } from "vitest";
import { pageKey, pageOf, type PageWord } from "./pageCount";

// The web tsconfig carries no Node types, so the source is read the repo's usual way (?raw glob).
const app = Object.values(
  import.meta.glob("../app.tsx", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
)[0];

/// Every route of app.tsx: an address of it, and the word it counts as. A new
/// route fails the first test until it is listed here, as "other" if on purpose.
const ROUTES: [route: string, address: string, word: PageWord][] = [
  ["/", "/", "front"],
  ["/a/:kb/*", "/a/notes/folder/page.html", "document"],
  ["/settings", "/settings", "settings"],
  ["/anchors", "/anchors", "other"],
  ["/stale-anchors", "/stale-anchors", "other"],
  ["/memory", "/memory", "memory"],
  ["/lists", "/lists", "lists"],
  ["/lists/:kb/:id", "/lists/notes/l1", "list"],
  ["/board/:kb/:listId", "/board/notes/l1", "list"],
  ["/sessions", "/sessions", "worklog"],
  ["/day", "/day", "day"],
  ["/dispatch", "/dispatch", "dispatch"],
  ["/guests", "/guests", "guests"],
  ["/terminals", "/terminals", "terminals"],
  ["/terminals/_review", "/terminals/_review", "other"],
  ["/terminals/_ideas", "/terminals/_ideas", "other"],
  ["/terminals/_compare", "/terminals/_compare", "other"],
  ["/terminals/_before-off", "/terminals/_before-off", "other"],
  ["/terminals/:id", "/terminals/t1", "terminal"],
  ["/term/:id", "/term/t1", "terminal"],
  ["/w/p/:project", "/w/p/garden", "terminals"],
  ["/w/g/:group", "/w/g/g_0123456789ab", "terminals"],
  ["/send-file", "/send-file", "other"],
  ["/sessions/:sid", "/sessions/s1", "session"],
  ["/notes", "/notes", "notes"],
  ["/review-notes", "/review-notes", "other"],
  ["/replay/:kb/:sid", "/replay/notes/s1", "other"],
  ["/ambient", "/ambient", "other"],
  ["/inbox", "/inbox", "inbox"],
  ["/slates", "/slates", "slates"],
  ["/slates/:slug", "/slates/garden", "slate"],
  ["/search", "/search", "search"],
  ["*", "/no/such/page", "other"],
];

describe("pageOf", () => {
  it("has a row for every route of the app", () => {
    const single = [...app.matchAll(/<Route\s+path="([^"]+)"/g)].map((m) => m[1]);
    // Several addresses of one page: `{["/a", "/b"].map((path) => (<Route …`.
    const shared = [...app.matchAll(/\{\[([^\]]+)\]\.map\(\(path\) => \(\s*<Route\s/g)].map((m) =>
      [...m[1].matchAll(/"([^"]+)"/g)].map((p) => p[1]),
    );
    // No route is written in a third way, unseen by this test.
    expect(single.length + shared.length).toBe([...app.matchAll(/<Route\s/g)].length);
    const declared = [...single, ...shared.flat()];
    expect(declared.length).toBeGreaterThan(20);
    expect(declared.sort()).toEqual(ROUTES.map((r) => r[0]).sort());
  });

  it.each(ROUTES)("%s", (_route, address, word) => {
    expect(pageOf(address, "")).toBe(word);
  });

  it("tells the Library from the front page by its corpus", () => {
    expect(pageOf("/", "?kb=notes")).toBe("library");
    expect(pageOf("/", "?view=list")).toBe("front");
    expect(pageOf("/sessions/", "")).toBe("worklog");
    expect(pageOf("/constructor", "")).toBe("other");
  });
});

describe("pageKey", () => {
  it("is the same for a filter, another for a second document", () => {
    expect(pageKey("/", "?kb=notes&tag=a")).toBe(pageKey("/", "?kb=other"));
    expect(pageKey("/search", "?q=one")).toBe(pageKey("/search", "?q=two"));
    expect(pageKey("/a/notes/one.html", "")).not.toBe(pageKey("/a/notes/two.html", ""));
    expect(pageKey("/terminals/t1", "")).not.toBe(pageKey("/terminals/t2", ""));
  });
});
