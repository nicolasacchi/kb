// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import GalleryViewBar, { phoneGalleryClusters, phoneGalleryTriggers, type PhoneFolderVerbs } from "./GalleryViewBar";
import { buildGalleryClusters } from "../lib/galleryControls";
import { QueryStatsProvider, useReportQueryStats } from "./chrome/queryStats";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

// `useIsMobile` reads `matchMedia`; jsdom has none, so a test that wants the phone branch stubs it.
function setPhone(on: boolean) {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: on,
    media: q,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }));
}

const stats = { total: 1234, ms: 7, warnings: [] as string[] };

function Report({ warn = false }: { warn?: boolean }) {
  useReportQueryStats({ ...stats, warnings: warn ? ["bad token"] : [] });
  return null;
}
function Loc() {
  return <output data-testid="loc">{useLocation().search}</output>;
}

function mount(url: string, opts: { warn?: boolean; chromeless?: boolean; folder?: PhoneFolderVerbs } = {}) {
  return render(
    <MemoryRouter initialEntries={[url]}>
      <QueryStatsProvider>
        <Report warn={opts.warn} />
        <GalleryViewBar scope="canon" chromeless={opts.chromeless ?? false} folder={opts.folder} />
        <Loc />
      </QueryStatsProvider>
    </MemoryRouter>,
  );
}

const search = (c: ReturnType<typeof render>) => c.getByTestId("loc").textContent;

describe("GalleryViewBar", () => {
  it("names the scope, the match count and a labelled View choice", () => {
    const c = mount("/");
    expect(c.container.querySelector(".kb-viewbar__title")?.textContent).toBe("canon");
    expect(c.container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches · 7 ms");
    const legends = Array.from(c.container.querySelectorAll(".kb-viewbar__legend")).map((e) => e.textContent);
    expect(legends).toEqual(["View", "Arrange", "Density"]);
    const sel = c.container.querySelector<HTMLSelectElement>('[data-kb-viewbar-control="view"]')!;
    expect(sel.value).toBe("grid");
    expect(sel.getAttribute("aria-label")).toBe("View");
    expect(Array.from(sel.options).map((o) => o.textContent)).toContain("Timeline");
    // the e2e-pinned sort select survives
    expect(c.container.querySelector(".sort-control__select")).not.toBeNull();
  });

  it("switches views through ?view= and drops Arrange where it means nothing", () => {
    const c = mount("/?kb=canon&sort=title");
    const sel = () => c.container.querySelector<HTMLSelectElement>('[data-kb-viewbar-control="view"]')!;
    fireEvent.change(sel(), { target: { value: "atlas" } });
    expect(search(c)).toContain("view=atlas");
    expect(search(c)).toContain("kb=canon");
    expect(c.container.querySelector(".sort-control__select")).toBeNull();
    fireEvent.change(sel(), { target: { value: "grid" } });
    expect(search(c)).not.toContain("view=");
    expect(c.container.querySelector(".sort-control__select")).not.toBeNull();
  });

  it("sorts with the key's default direction", () => {
    const c = mount("/?sort=words&dir=asc");
    fireEvent.change(c.container.querySelector(".sort-control__select")!, { target: { value: "title" } });
    expect(search(c)).toContain("sort=title");
    expect(search(c)).not.toContain("dir=");
  });

  it("renders active filters as removable chips and shows query warnings", () => {
    const c = mount("/?tags=a,b&folder=x/y&view=list", { warn: true });
    // two tag chips; the folder is named by the header breadcrumb, not a chip
    expect(c.container.querySelectorAll(".kb-fchip").length).toBe(2);
    expect(c.container.querySelector(".kb-gallery-viewbar__filters")?.textContent).not.toContain("x/y");
    expect(c.container.querySelector(".kb-gallery-viewbar__warn")?.getAttribute("title")).toBe("bad token");
    fireEvent.click(c.getByLabelText("remove a"));
    expect(search(c)).toContain("tags=b");
    fireEvent.click(c.getByLabelText("remove b"));
    expect(search(c)).not.toContain("tags=");
  });

  const withProps = (props: { shown?: number; notes?: boolean }, onToggle = vi.fn()) =>
    render(
      <MemoryRouter initialEntries={["/"]}>
        <QueryStatsProvider>
          <Report />
          <GalleryViewBar
            scope="canon"
            chromeless={false}
            notesOpen
            onToggleNotes={props.notes === false ? undefined : onToggle}
            shown={props.shown}
          />
        </QueryStatsProvider>
      </MemoryRouter>,
    );

  it("carries Notes as a real ViewBar control: the last cluster, inside the toolbar, with its class and aria-pressed", () => {
    const onToggle = vi.fn();
    const c = withProps({}, onToggle);
    const btn = c.container.querySelector<HTMLButtonElement>(
      '[data-kb-viewbar] [data-kb-viewbar-cluster]:last-of-type .gallery-notes-toggle',
    )!;
    expect(btn).not.toBeNull();
    expect(btn.getAttribute("aria-pressed")).toBe("true");
    expect(btn.getAttribute("title")).toBe("notes for the current folder / kb");
    fireEvent.click(btn);
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(c.container.querySelector(".kb-gallery-viewbar__row")).toBeNull();
  });

  it("says 'M matches' when everything is loaded and 'showing N of M' under a partial page", () => {
    expect(withProps({ shown: 1234 }).container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches · 7 ms");
    cleanup();
    expect(withProps({ shown: 200 }).container.querySelector(".kb-viewbar__count")?.textContent).toBe("showing 200 of 1,234 · 7 ms");
  });

  it("has no filter line when nothing is filtered, and hides stats on chromeless views", () => {
    expect(mount("/").container.querySelector(".kb-gallery-viewbar__filters")).toBeNull();
    cleanup();
    const c = mount("/?view=history&tags=a", { chromeless: true });
    expect(c.container.querySelector(".kb-viewbar__count")).toBeNull();
    expect(c.container.querySelector(".kb-gallery-viewbar__filters")).toBeNull();
  });
});

describe("GalleryViewBar on a phone (PHUI2 LIB)", () => {
  const folder = (over: Partial<PhoneFolderVerbs> = {}): PhoneFolderVerbs => ({
    exact: false,
    onExact: vi.fn(),
    onRename: vi.fn(),
    onDownload: vi.fn(),
    ...over,
  });
  const trigger = (c: ReturnType<typeof render>, id: string) =>
    c.container.querySelector<HTMLButtonElement>(`[data-kb-viewbar-trigger="${id}"]`)!;

  it("is one row: scope + count (no ms) and two icon triggers, no controls in the bar", () => {
    setPhone(true);
    const c = mount("/?sort=title");
    expect(Array.from(c.container.querySelectorAll("[data-kb-viewbar-trigger]")).map((e) => e.getAttribute("data-kb-viewbar-trigger"))).toEqual([
      "sort",
      "view",
    ]);
    expect(c.container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches");
    expect(c.container.querySelector("[data-kb-viewbar-cluster]")).toBeNull();
    expect(c.container.querySelector(".sort-control__select")).toBeNull();
    // the sort caption is a custom property (generated content), not a node
    const bar = c.container.querySelector<HTMLElement>(".kb-gallery-viewbar")!;
    expect(bar.getAttribute("style")).toContain('--kb-sort-caption: "title"');
    expect(trigger(c, "sort").getAttribute("aria-label")).toBe("Sort");
  });

  it("Sort opens a sheet with the sort select and a direction row that flips ?dir=", () => {
    setPhone(true);
    const c = mount("/?sort=words");
    fireEvent.click(trigger(c, "sort"));
    const dlg = c.getByRole("dialog");
    expect(dlg.querySelector('[data-kb-viewbar-control="sort"]')).not.toBeNull();
    // ONE direction control in the sheet: the glyph button of SortControl is not drawn beside the icon toggle
    expect(dlg.querySelector(".sort-control__dir")).toBeNull();
    expect(dlg.querySelectorAll('[aria-label="descending"], [aria-label="ascending"]').length).toBe(1);
    fireEvent.click(dlg.querySelector('[data-kb-viewbar-control="sort-dir"]')!);
    expect(search(c)).toContain("dir=asc");
  });

  it("View holds View, Group and Density; Notes joins when offered", () => {
    setPhone(true);
    const c = mount("/");
    fireEvent.click(trigger(c, "view"));
    const dlg = c.getByRole("dialog");
    for (const id of ["view", "group", "density"]) expect(dlg.querySelector(`[data-kb-viewbar-control="${id}"]`)).not.toBeNull();
  });

  it("moves the folder verbs into the View sheet with their data-kb-act hooks", () => {
    setPhone(true);
    const f = folder({ exact: true });
    const c = mount("/?folder=pm", { folder: f });
    expect(c.container.querySelector('[data-kb-act="folder-exact"]')).toBeNull();
    fireEvent.click(trigger(c, "view"));
    const dlg = c.getByRole("dialog");
    const exact = dlg.querySelector<HTMLButtonElement>('[data-kb-act="folder-exact"]')!;
    expect(exact.getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(dlg.querySelector('[data-kb-act="rename-folder"]')!);
    expect(f.onRename).toHaveBeenCalledTimes(1);
  });

  it("turns query warnings into a tappable icon that lists them", () => {
    setPhone(true);
    const c = mount("/?tags=a", { warn: true });
    expect(c.container.querySelector("span.kb-gallery-viewbar__warn")).toBeNull();
    fireEvent.click(c.getByRole("button", { name: "query warnings" }));
    expect(c.getByRole("dialog").textContent).toContain("bad token");
  });

  it("desktop renders no triggers and keeps its legends", () => {
    setPhone(false);
    const c = mount("/");
    expect(c.container.querySelector("[data-kb-viewbar-trigger]")).toBeNull();
    expect(c.container.querySelector(".kb-gallery-viewbar")?.getAttribute("style")).toBeNull();
    expect(c.container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches · 7 ms");
  });

  it("phoneGalleryClusters regroups Arrange into Sort and Group and adds Folder only with a folder", () => {
    const base = buildGalleryClusters({
      view: "grid",
      sort: "recent",
      dir: "desc",
      group: "none",
      density: "comfy",
      onView: () => {},
      onSort: () => {},
      onGroup: () => {},
      onDensity: () => {},
    });
    const plain = phoneGalleryClusters(base, { sort: "recent", dir: "desc", onSort: () => {} });
    expect(plain.map((c) => c.label)).toEqual(["View", "Sort", "Group", "Density"]);
    expect(plain.find((c) => c.label === "Sort")!.controls.map((x) => x.id)).toEqual(["sort", "sort-dir"]);
    const withFolder = phoneGalleryClusters(base, { sort: "recent", dir: "desc", onSort: () => {}, folder: folder() });
    expect(withFolder.map((c) => c.label)).toEqual(["View", "Sort", "Group", "Density", "Folder"]);
    expect(phoneGalleryTriggers(withFolder).map((t) => [t.id, t.clusters])).toEqual([
      ["sort", ["Sort"]],
      ["view", ["View", "Group", "Density", "Folder"]],
    ]);
    // a view with no Arrange (atlas) has no Sort trigger
    const atlas = buildGalleryClusters({ view: "atlas", sort: "recent", dir: "desc", group: "none", density: "comfy", onView: () => {}, onSort: () => {}, onGroup: () => {}, onDensity: () => {} });
    expect(phoneGalleryTriggers(phoneGalleryClusters(atlas, { sort: "recent", dir: "desc", onSort: () => {} })).map((t) => t.id)).toEqual(["view"]);
  });
});
