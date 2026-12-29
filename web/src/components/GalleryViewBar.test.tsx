// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import GalleryViewBar, {
  desktopBarVisible,
  desktopGalleryClusters,
  phoneGalleryClusters,
  phoneGalleryTriggers,
  type PhoneFolderVerbs,
} from "./GalleryViewBar";
import { loadPrefs } from "../api/prefs";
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

function mount(url: string, opts: { warn?: boolean; chromeless?: boolean; folder?: PhoneFolderVerbs; folderPath?: string } = {}) {
  return render(
    <MemoryRouter initialEntries={[url]}>
      <QueryStatsProvider>
        <Report warn={opts.warn} />
        <GalleryViewBar scope="canon" chromeless={opts.chromeless ?? false} folder={opts.folder} folderPath={opts.folderPath} />
        <Loc />
      </QueryStatsProvider>
    </MemoryRouter>,
  );
}

const search = (c: ReturnType<typeof render>) => c.getByTestId("loc").textContent;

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

describe("GalleryViewBar", () => {
  it("names the scope, the match count and a labelled View choice", () => {
    const c = mount("/");
    expect(c.container.querySelector(".kb-viewbar__title")?.textContent).toBe("canon");
    expect(c.container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches");
    const legends = Array.from(c.container.querySelectorAll(".kb-viewbar__legend")).map((e) => e.textContent);
    expect(legends).toEqual(["View", "Arrange", "Density"]);
    // quiet bar: the legends stay in the DOM for assistive tech but are never painted
    for (const l of c.container.querySelectorAll(".kb-viewbar__legend")) expect(l.classList.contains("kb-viewbar__sr")).toBe(true);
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
    expect(withProps({ shown: 1234 }).container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches");
    cleanup();
    expect(withProps({ shown: 200 }).container.querySelector(".kb-viewbar__count")?.textContent).toBe("showing 200 of 1,234");
  });

  it("has no filter line when nothing is filtered, and hides stats on chromeless views", () => {
    expect(mount("/").container.querySelector(".kb-gallery-viewbar__filters")).toBeNull();
    cleanup();
    const c = mount("/?view=history&tags=a", { chromeless: true });
    expect(c.container.querySelector(".kb-viewbar__count")).toBeNull();
    expect(c.container.querySelector(".kb-gallery-viewbar__filters")).toBeNull();
  });
});

describe("GalleryViewBar on desktop (DK-LIB-A)", () => {
  const verbs = (over: Partial<PhoneFolderVerbs> = {}): PhoneFolderVerbs => ({
    exact: false,
    onExact: vi.fn(),
    onRename: vi.fn(),
    onDownload: vi.fn(),
    onEbook: vi.fn(),
    ...over,
  });

  it("the count carries no timing: no 'ms', phone or desktop", () => {
    setPhone(false);
    expect(mount("/").container.querySelector(".kb-viewbar__count")?.textContent).not.toContain("ms");
  });

  it("sort has an always-visible direction arrow that flips ?dir=, on every sort key", () => {
    setPhone(false);
    const c = mount("/?sort=title");
    const dir = c.container.querySelector<HTMLButtonElement>(".sort-control__dir")!;
    expect(dir.querySelector("svg")).not.toBeNull();
    expect(dir.getAttribute("aria-label")).toBe("ascending");
    fireEvent.click(dir);
    expect(search(c)).toContain("dir=desc");
  });

  it("Group keeps its word beside its options", () => {
    setPhone(false);
    const c = mount("/");
    const g = c.container.querySelector(".group-control")!;
    expect(g.querySelector(".group-control__label")?.textContent).toBe("Group");
    expect(g.querySelectorAll(".group-control__opt").length).toBe(2);
  });

  it("Density is one icon button whose title names the state, and it cycles", () => {
    setPhone(false);
    const c = mount("/");
    const d = c.container.querySelector<HTMLButtonElement>('[data-kb-viewbar-control="density"]')!;
    expect(d.querySelector("svg")).not.toBeNull();
    expect(d.getAttribute("aria-label")).toMatch(/^Density: /);
    expect(d.getAttribute("title")).toMatch(/^Density: /);
    const before = d.getAttribute("title");
    fireEvent.click(d);
    expect(c.container.querySelector('[data-kb-viewbar-control="density"]')!.getAttribute("title")).not.toBe(before);
  });

  it("Density follows another tab of the browser", () => {
    setPhone(false);
    const c = mount("/");
    const title = () => c.container.querySelector('[data-kb-viewbar-control="density"]')!.getAttribute("title");
    const before = title();
    const kept = localStorage.getItem("kb:prefs");
    try {
      const density = loadPrefs().density === "compact" ? "spacious" : "compact";
      localStorage.setItem("kb:prefs", JSON.stringify({ ...loadPrefs(), density }));
      act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "kb:prefs" })));
      expect(title()).not.toBe(before);
      expect(title()!.toLowerCase()).toContain(density);
    } finally {
      if (kept === null) localStorage.removeItem("kb:prefs");
      else localStorage.setItem("kb:prefs", kept);
    }
  });

  it("Notes is an icon toggle (no word) that keeps its class and aria-pressed", () => {
    setPhone(false);
    const c = withProps({});
    const btn = c.container.querySelector<HTMLButtonElement>(".gallery-notes-toggle")!;
    expect(btn.querySelector("svg")).not.toBeNull();
    expect(btn.textContent).toBe("");
    expect(btn.getAttribute("aria-label")).toBe("Notes");
    expect(btn.getAttribute("aria-pressed")).toBe("true");
    expect(btn.classList.contains("is-on")).toBe(true);
  });

  it("puts the folder breadcrumb in the bar's lead, with icon separators and a way back to 'recent'", () => {
    setPhone(false);
    const c = mount("/?folder=ideas/pm", { folderPath: "ideas/pm" });
    const lead = c.container.querySelector(".kb-viewbar__lead")!;
    const crumbs = lead.querySelector("nav.gallery-crumbs")!;
    expect(crumbs).not.toBeNull();
    expect(crumbs.querySelectorAll(".gallery-crumb-sep svg").length).toBe(2);
    expect(crumbs.textContent).not.toContain("›");
    expect(crumbs.querySelector(".gallery-h1-accent")?.textContent).toBe("pm");
    fireEvent.click(crumbs.querySelectorAll<HTMLButtonElement>(".gallery-crumb")[1]);
    expect(search(c)).toContain("folder=ideas");
    expect(search(c)).not.toContain("folder=ideas%2Fpm");
  });

  it("with no folder there is no breadcrumb and no Folder cluster", () => {
    setPhone(false);
    const c = mount("/");
    expect(c.container.querySelector(".gallery-crumbs")).toBeNull();
    expect(c.container.querySelector('[data-kb-act="folder-exact"]')).toBeNull();
    expect(c.container.querySelector("[data-kb-viewbar-more]")).toBeNull();
  });

  it("folder-exact is an icon toggle in the bar; rename, download-zip and ebook are in More", () => {
    setPhone(false);
    const f = verbs({ exact: true });
    const c = mount("/?folder=pm", { folder: f, folderPath: "pm" });
    const exact = c.container.querySelector<HTMLButtonElement>('[data-kb-act="folder-exact"]')!;
    expect(exact.getAttribute("aria-pressed")).toBe("true");
    expect(exact.querySelector("svg")).not.toBeNull();
    fireEvent.click(exact);
    expect(f.onExact).toHaveBeenCalledTimes(1);
    // the other verbs are NOT drawn in the bar...
    for (const act of ["rename-folder", "folder-zip", "folder-ebook"])
      expect(c.container.querySelector(`.kb-viewbar__clusters [data-kb-act="${act}"]`)).toBeNull();
    // ...they are the More menu's rows
    const more = c.container.querySelector<HTMLButtonElement>("[data-kb-viewbar-more]")!;
    expect(more.getAttribute("aria-label")).toBe("More");
    expect(more.querySelector("svg")).not.toBeNull();
    fireEvent.click(more);
    const menu = c.getByRole("menu", { name: "More" });
    fireEvent.click(menu.querySelector('[data-kb-act="rename-folder"]')!);
    expect(f.onRename).toHaveBeenCalledTimes(1);
    fireEvent.click(more);
    fireEvent.click(c.getByRole("menu", { name: "More" }).querySelector('[data-kb-act="folder-zip"]')!);
    expect(f.onDownload).toHaveBeenCalledTimes(1);
    fireEvent.click(more);
    const ebook = c.getByRole("menu", { name: "More" }).querySelector('[data-kb-act="folder-ebook"]')!;
    expect(ebook.textContent).toContain("make an ebook of this folder");
    fireEvent.click(ebook);
    expect(f.onEbook).toHaveBeenCalledTimes(1);
  });

  it("a chromeless view (atlas, timeline) shows the breadcrumb but no folder verbs and no More", () => {
    setPhone(false);
    const c = mount("/?view=atlas&folder=pm", { chromeless: true, folder: verbs(), folderPath: "pm" });
    expect(c.container.querySelector(".gallery-crumbs")).not.toBeNull();
    expect(c.container.querySelector('[data-kb-act="folder-exact"]')).toBeNull();
    expect(c.container.querySelector("[data-kb-viewbar-more]")).toBeNull();
  });

  it("desktopBarVisible leaves exactly the folder's rename, zip and ebook for More", () => {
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
    const total = (cs: { controls: unknown[] }[]) => cs.reduce((n, cl) => n + cl.controls.length, 0);
    const plain = desktopGalleryClusters(base, {});
    expect(desktopBarVisible(plain)).toBe(total(plain));
    const withFolder = desktopGalleryClusters(base, { folder: verbs() });
    expect(withFolder.map((cl) => cl.label)).toEqual(["View", "Arrange", "Density", "Folder"]);
    expect(withFolder.at(-1)!.controls.map((x) => x.id)).toEqual(["folder-exact", "folder-rename", "folder-zip", "folder-ebook"]);
    expect(desktopBarVisible(withFolder)).toBe(total(withFolder) - 3);
    // the phone's regrouping of the same base is untouched
    expect(phoneGalleryClusters(base, { sort: "recent", dir: "desc", onSort: () => {}, folder: verbs() }).map((cl) => cl.label)).toEqual([
      "View",
      "Sort",
      "Group",
      "Density",
      "Folder",
    ]);
  });
});

describe("GalleryViewBar on a phone (PHUI2 LIB)", () => {
  const folder = (over: Partial<PhoneFolderVerbs> = {}): PhoneFolderVerbs => ({
    exact: false,
    onExact: vi.fn(),
    onRename: vi.fn(),
    onDownload: vi.fn(),
    onEbook: vi.fn(),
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
    expect(dlg.querySelectorAll('[data-kb-viewbar-control="sort-dir"]').length).toBe(1);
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
    fireEvent.click(trigger(c, "view"));
    fireEvent.click(c.getByRole("dialog").querySelector('[data-kb-act="folder-ebook"]')!);
    expect(f.onEbook).toHaveBeenCalledTimes(1);
  });

  it("turns query warnings into a tappable icon that lists them", () => {
    setPhone(true);
    const c = mount("/?tags=a", { warn: true });
    expect(c.container.querySelector("span.kb-gallery-viewbar__warn")).toBeNull();
    fireEvent.click(c.getByRole("button", { name: /^query warnings, \d+$/ }));
    expect(c.getByRole("dialog").textContent).toContain("bad token");
  });

  it("desktop renders no triggers and keeps its legends", () => {
    setPhone(false);
    const c = mount("/");
    expect(c.container.querySelector("[data-kb-viewbar-trigger]")).toBeNull();
    expect(c.container.querySelector(".kb-gallery-viewbar")?.getAttribute("style")).toBeNull();
    expect(c.container.querySelector(".kb-viewbar__count")?.textContent).toBe("1,234 matches");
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
