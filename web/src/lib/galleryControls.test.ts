import { describe, expect, it } from "vitest";
import { GALLERY_VIEWS, hasOrder, MAIN_VIEWS, parseGalleryView, SORT_OPTIONS, sortOptions, sortToParams, viewToParam } from "./galleryControls";

describe("the Library's views", () => {
  it("reads every ?view= value and falls back to the List", () => {
    for (const v of GALLERY_VIEWS) expect(parseGalleryView(v.value)).toBe(v.value);
    expect(parseGalleryView(null)).toBe("docs");
    expect(parseGalleryView("nonsense")).toBe("docs");
  });

  it("offers three at once and keeps the front page, the table and the canvas one step further", () => {
    expect(GALLERY_VIEWS.slice(0, MAIN_VIEWS).map((v) => v.label)).toEqual(["List", "Cards", "Map"]);
    expect(GALLERY_VIEWS.slice(MAIN_VIEWS).map((v) => v.label)).toEqual(["Timeline", "Front page", "Table", "Canvas"]);
  });

  it("the List stays out of the address; the values that were in links stay the same", () => {
    expect(viewToParam("docs")).toBeNull();
    for (const v of ["grid", "list", "atlas", "history", "press", "canvas"] as const) expect(viewToParam(v)).toBe(v);
  });

  it("an order is offered where rows are listed", () => {
    expect(GALLERY_VIEWS.filter((v) => hasOrder(v.value)).map((v) => v.value)).toEqual(["docs", "grid", "list"]);
  });
});

describe("the order", () => {
  it("names an order that only an address can ask for, while it is in force", () => {
    expect(sortOptions("recent")).toEqual(SORT_OPTIONS);
    expect(sortOptions("created").at(-1)).toEqual({ value: "created", label: "Last created" });
  });

  it("keeps the defaults out of the address and puts the direction back", () => {
    expect(sortToParams("recent")).toEqual({ sort: null, dir: null });
    expect(sortToParams("title")).toEqual({ sort: "title", dir: null });
    expect(sortToParams("title", "desc")).toEqual({ sort: "title", dir: "desc" });
  });
});
