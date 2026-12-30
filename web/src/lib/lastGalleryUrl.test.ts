// Where the reader's back arrow leads (#31): the exact URL of the results or of the Library, and only when the open
// document came from there.
import { beforeEach, describe, expect, it } from "vitest";
import { docKey, forgetLastViews, getLastGalleryUrl, returnTarget, setLastGalleryUrl, setLastResult, setLastSearchUrl } from "./lastGalleryUrl";

const shows = (...ids: [string, string][]) => new Set(ids.map(([kb, id]) => docKey(kb, id)));

beforeEach(forgetLastViews);

describe("returnTarget", () => {
  it("with no record, the Library of the document's corpus", () => {
    expect(returnTarget("my notes", "a1")).toEqual({ to: "/?kb=my%20notes", label: "Back to Library" });
  });

  it("the exact URL of the Library, for a document of its corpus only", () => {
    setLastGalleryUrl("/?kb=notes&folder=pm&sort=title", "notes");
    expect(returnTarget("notes", "a1").to).toBe("/?kb=notes&folder=pm&sort=title");
    expect(returnTarget("papers", "a1").to).toBe("/?kb=papers");
  });

  it("the exact URL of a search, for a document it showed, also from another corpus", () => {
    setLastSearchUrl("/search?q=tide%20table&scope=all&kb=notes", "notes", shows(["papers", "p1"], ["notes", "a1"]));
    const back = { to: "/search?q=tide%20table&scope=all&kb=notes", label: "Back to search results" };
    expect(returnTarget("papers", "p1")).toEqual(back);
    expect(returnTarget("notes", "a1")).toEqual(back);
  });

  it("not a search that did not show the document, nor one that showed the same id in another corpus", () => {
    setLastSearchUrl("/search?q=tide&kb=notes", "notes", shows(["notes", "a1"]));
    expect(returnTarget("notes", "a2")).toEqual({ to: "/?kb=notes", label: "Back to Library" });
    expect(returnTarget("papers", "a1")).toEqual({ to: "/?kb=papers", label: "Back to Library" });
  });

  it("a search does not cost the way back to the Library, and the newer of two that fit wins", () => {
    setLastGalleryUrl("/?kb=notes&view=list", "notes");
    setLastSearchUrl("/search?q=tide&kb=notes", "notes", shows(["notes", "a1"]));
    expect(returnTarget("notes", "a1").to).toBe("/search?q=tide&kb=notes");
    expect(returnTarget("notes", "a2").to).toBe("/?kb=notes&view=list");
    expect(getLastGalleryUrl()?.url).toBe("/?kb=notes&view=list");
    setLastGalleryUrl("/?kb=notes", "notes");
    expect(returnTarget("notes", "a1")).toEqual({ to: "/?kb=notes", label: "Back to Library" });
  });

  it("a conversation found by a search: the page it was found on, for that one document, until it is opened from elsewhere", () => {
    setLastGalleryUrl("/?kb=notes", "notes");
    setLastResult(docKey("notes", "a1"), { to: "/sessions", state: { entry: "k1" } });
    expect(returnTarget("notes", "a1")).toEqual({ to: "/sessions", state: { entry: "k1" }, label: "Back to search results" });
    expect(returnTarget("notes", "a2").to).toBe("/?kb=notes");
    setLastResult(docKey("notes", "a2"), null);
    expect(returnTarget("notes", "a1").to).toBe("/sessions");
    setLastResult(docKey("notes", "a1"), null);
    expect(returnTarget("notes", "a1")).toEqual({ to: "/?kb=notes", label: "Back to Library" });
  });

  it("what the entry of the history says itself comes first: it is all there is after a reload", () => {
    expect(returnTarget("notes", "a1", { to: "/search?q=tide" })).toEqual({ to: "/search?q=tide", label: "Back to search results" });
  });
});
