import type { Page } from "@playwright/test";

// POLISH-CODE - shared measurements of the desktop review-diff toolbar (specs used to hand-roll them).

export type Rect = { x: number; y: number; w: number; h: number };

export type ToolbarClusters = {
  toolbar: Rect;
  /** Every `[data-kb-viewbar-cluster]` in the toolbar, in DOM order. */
  clusters: Rect[];
  title: { box: Rect; scrollWidth: number; clientWidth: number };
  /** `n` ch of the title's own computed font, in px (so a spec can compare a width to "24ch"). */
  ch: (n: number) => number;
};

/** The toolbar, its clusters and the title (box + overflow), measured in the page. */
export async function toolbarClusters(page: Page): Promise<ToolbarClusters> {
  const m = await page.evaluate(() => {
    const r = (e: Element): Rect => {
      const b = e.getBoundingClientRect();
      return { x: b.x, y: b.y, w: b.width, h: b.height };
    };
    const bar = document.querySelector("[data-kbc-rdiff-toolbar]")!;
    const title = document.querySelector<HTMLElement>("[data-kbc-rdiff-title]")!;
    const probe = document.createElement("span");
    probe.style.cssText = "position:absolute;visibility:hidden;width:100ch;height:1px";
    title.appendChild(probe);
    const chPx = probe.getBoundingClientRect().width / 100;
    probe.remove();
    return {
      toolbar: r(bar),
      clusters: Array.from(bar.querySelectorAll("[data-kb-viewbar-cluster]")).map(r),
      title: { box: r(title), scrollWidth: title.scrollWidth, clientWidth: title.clientWidth },
      chPx,
    };
  });
  return { toolbar: m.toolbar, clusters: m.clusters, title: m.title, ch: (n: number) => n * m.chPx };
}
