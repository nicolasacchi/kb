import { test, expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";
import { ARTIFACT, cleanupPhone2, expectNoHorizontalScroll, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PH2-BAR - the phone reader title bar and the strips under it (web). One 44 px bar
// [back][title][full screen][comments][reader tools][More]; every other data-kb-act lives in the More
// sheet; the as-of / queue strips are one row each. Caps come from fixtures/phone2-caps.json (rows
// owned by BAR); the desktop tree is pinned by phone2-desktop-dom.spec.ts, and at 1280x800 this file
// checks the old popover still exists.

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 760 } });

const SIZES = [
  { width: 390, height: 760 },
  { width: 360, height: 640 },
  { width: 412, height: 915 },
];

let seed: Phone2Seed | null = null;
test.beforeAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  seed = await seedPhone2(request).catch(() => null);
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  await cleanupPhone2(request, seed);
  await request.dispose();
});

async function open(page: Page, size = SIZES[0], url = ARTIFACT) {
  await page.setViewportSize(size);
  await page.goto(`${BASE}${url}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 });
}

type CapRow = { surface: string; size: string; region: string; owner: string; enforced: { h?: number; w?: number } | null };
const caps = (JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")) as { rows: CapRow[] }).rows.filter(
  (r) => r.surface === "reader-bar" && r.owner === "BAR",
);

// Region name (as in the probe spec) -> selector, for the rows BAR owns.
const REGION_SEL: Record<string, string> = {
  "context bar": ".kb-ctxbar",
  "context bar children": ".kb-ctxbar > *",
  "context bar buttons": ".kb-ctxbar [data-kb-act]",
  crumb: ".kb-ctxbar__crumb",
  "position label": ".kb-ctxbar__pos",
  "more button": '[data-kb-act="more"]',
  "reader tools button": '[data-kb-act="inspect"]',
};

test.describe("phone bar geometry", () => {
  for (const size of SIZES.slice(0, 2)) {
    test(`${size.width}x${size.height}: exactly 44 high, no clip, every control >= 44, title keeps its room`, async ({ page }) => {
      await open(page, size);
      const m = await page.evaluate(() => {
        const bar = document.querySelector<HTMLElement>(".kb-ctxbar")!;
        const cs = getComputedStyle(bar);
        const boxes = [...bar.querySelectorAll("button")].map((b) => {
          const r = b.getBoundingClientRect();
          return { act: b.getAttribute("data-kb-act") ?? b.className, w: r.width, h: r.height };
        });
        const title = bar.querySelector<HTMLElement>(".kb-ctxbar__title")!.getBoundingClientRect();
        return {
          h: bar.getBoundingClientRect().height,
          scrollH: bar.scrollHeight,
          clientH: bar.clientHeight,
          scrollW: bar.scrollWidth,
          clientW: bar.clientWidth,
          overflowX: cs.overflowX,
          mask: cs.maskImage,
          snap: cs.scrollSnapType,
          boxes,
          titleW: title.width,
        };
      });
      expect(m.h).toBeCloseTo(44, 0);
      expect(m.scrollH).toBe(m.clientH);
      expect(m.scrollW).toBeLessThanOrEqual(m.clientW);
      expect(["visible", "clip"]).toContain(m.overflowX);
      expect(m.mask).toBe("none");
      expect(m.snap).toBe("none");
      for (const b of m.boxes) {
        expect(b.w, `${b.act} width`).toBeGreaterThanOrEqual(43.5);
        expect(b.h, `${b.act} height`).toBeGreaterThanOrEqual(43.5);
      }
      expect(m.titleW).toBeGreaterThanOrEqual(96);
      await expectNoHorizontalScroll(page);
    });
  }

  test("the bar carries exactly back, title, full screen, comments, tools and More", async ({ page }) => {
    await open(page);
    const kids = await page.evaluate(() =>
      [...document.querySelectorAll(".kb-ctxbar > *")].map((e) => e.getAttribute("data-kb-act") ?? e.className.split(" ")[0]),
    );
    expect(kids).toEqual(["kb-ctxbar__back", "kb-ctxbar__title", "fullscreen", "comments", "inspect", "more"]);
    await expect(page.locator(".kb-ctxbar__crumb")).toHaveCount(0);
    await expect(page.locator(".kb-ctxbar__pos")).toHaveCount(0);
  });

  for (const size of SIZES) {
    test(`${size.width}x${size.height}: BAR-owned caps rows hold`, async ({ page }) => {
      await open(page, size);
      const label = `${size.width}x${size.height}`;
      for (const row of caps.filter((r) => r.size === label)) {
        const sel = REGION_SEL[row.region];
        if (!sel || !row.enforced) continue;
        const box = await page.evaluate((s) => {
          const e = document.querySelector(s);
          if (!e) return { h: 0, w: 0 };
          const r = e.getBoundingClientRect();
          return { h: Math.round(r.height * 10) / 10, w: Math.round(r.width * 10) / 10 };
        }, sel);
        if (row.enforced.h !== undefined) expect(box.h, `${row.region} h at ${label}`).toBeLessThanOrEqual(row.enforced.h + 0.5);
        if (row.enforced.w !== undefined) expect(box.w, `${row.region} w at ${label}`).toBeLessThanOrEqual(row.enforced.w + 0.5);
      }
    });
  }

  test("corner samples hit the control they belong to (Q15)", async ({ page }) => {
    await open(page);
    const bad = await page.evaluate(() => {
      const out: string[] = [];
      for (const b of document.querySelectorAll<HTMLElement>(".kb-ctxbar > button")) {
        const r = b.getBoundingClientRect();
        for (const [x, y] of [
          [r.left + 2, r.top + 2],
          [r.right - 2, r.top + 2],
          [r.left + 2, r.bottom - 2],
          [r.right - 2, r.bottom - 2],
        ]) {
          const hit = document.elementFromPoint(x, y);
          if (hit?.closest("button") !== b) out.push(`${b.getAttribute("data-kb-act") ?? b.className}@${Math.round(x)},${Math.round(y)} -> ${hit?.tagName}.${hit?.className}`);
        }
      }
      return out;
    });
    expect(bad).toEqual([]);
  });
});

test.describe("phone bar actions", () => {
  test("the comments icon raises the reader-tools sheet on its comments tab", async ({ page }) => {
    await open(page);
    const btn = page.locator('[data-kb-act="comments"]');
    await expect(btn).toBeVisible();
    await btn.click();
    await expect(page.locator("#kb-reader-sheet")).toBeVisible();
    await expect(page.locator('[data-kb-act="dock-comments"][aria-selected="true"]')).toHaveCount(1);
  });

  test("the tools icon still raises the sheet and Escape closes it", async ({ page }) => {
    await open(page);
    await page.locator('[data-kb-act="inspect"]').click();
    await expect(page.locator("#kb-reader-sheet")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator("#kb-reader-sheet")).toBeHidden();
  });

  test("the full screen icon enters immersive and Escape leaves it", async ({ page }) => {
    await open(page);
    await page.locator('.kb-ctxbar [data-kb-act="fullscreen"]').click();
    await expect(page.locator("body.kb-immersive")).toHaveCount(1);
    await page.keyboard.press("Escape");
    await expect(page.locator("body.kb-immersive")).toHaveCount(0);
  });

  test("More is a slim sheet that lists every act once, in 48 px rows", async ({ page }) => {
    await open(page);
    await page.locator('[data-kb-act="more"]').click();
    const sheet = page.locator("[data-kb-sheet]");
    await expect(sheet).toHaveCount(1);
    await expect(page.locator('[role="menu"]')).toHaveCount(0);
    for (const act of ["annotate", "reading", "add-to-list", "share", "anchor", "copy-link", "folio", "fullscreen", "bare", "download", "exclude"]) {
      await expect(sheet.locator(`[data-kb-act="${act}"]`), `row ${act}`).toHaveCount(1);
    }
    await expect(sheet.locator('[data-kb-act="split"]')).toHaveCount(0);
    const heights = await sheet.locator(".kb-more__row").evaluateAll((els) => els.map((e) => e.getBoundingClientRect().height));
    expect(heights.length).toBeGreaterThan(8);
    for (const h of heights) expect(h).toBeGreaterThanOrEqual(47.5);
    // Back / Escape closes it and nothing is left behind.
    await page.keyboard.press("Escape");
    await expect(sheet).toHaveCount(0);
  });

  test("the Full screen row enters immersive", async ({ page }) => {
    await open(page);
    await page.locator('[data-kb-act="more"]').click();
    await page.locator('[data-kb-sheet] [data-kb-act="fullscreen"]').click();
    await expect(page.locator("body.kb-immersive")).toHaveCount(1);
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
  });

  test("the Share row closes More and opens the share dialog", async ({ page }) => {
    await open(page);
    await page.locator('[data-kb-act="more"]').click();
    await page.locator('[data-kb-sheet] [data-kb-act="share"]').click();
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
    await expect(page.locator("dialog.share-modal")).toBeVisible();
  });

  test("the Add to list row opens the lists sheet and More is gone (never both)", async ({ page }) => {
    await open(page);
    await page.locator('[data-kb-act="more"]').click();
    await page.locator('[data-kb-sheet] [data-kb-act="add-to-list"]').click();
    const dlg = page.getByRole("dialog", { name: "reading lists" });
    await expect(dlg).toBeVisible();
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(1);
    await expect(page.locator('[data-kb-sheet] [data-kb-act="share"]')).toHaveCount(0);
    for (const row of await dlg.locator(".kb-atl__row").all()) {
      expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    }
  });

  test("the Cmdk event opens the same lists sheet (the component stays mounted headless)", async ({ page }) => {
    await open(page);
    await page.evaluate(() => window.dispatchEvent(new Event("kb:add-to-list.open")));
    await expect(page.getByRole("dialog", { name: "reading lists" })).toBeVisible();
  });

  test("Exclude asks through the confirm modal, never window.confirm", async ({ page }) => {
    let nativeDialog = false;
    page.on("dialog", (d) => {
      nativeDialog = true;
      void d.dismiss();
    });
    await open(page);
    await page.locator('[data-kb-act="more"]').click();
    await page.locator('[data-kb-sheet] [data-kb-act="exclude"]').click();
    await expect(page.locator(".confirm__go")).toBeVisible();
    expect(nativeDialog).toBe(false);
  });
});

test.describe("phone strips", () => {
  test("as-of is one 44 px row that opens a sheet with the exits", async ({ page }) => {
    await open(page, SIZES[0], `${ARTIFACT}?at=${Math.floor(Date.now() / 1000)}`);
    const bar = page.getByTestId("asof-bar");
    await expect(bar).toBeVisible();
    expect((await bar.boundingBox())!.height).toBeLessThanOrEqual(44.5);
    await expect(page.getByTestId("asof-caption")).toBeVisible();
    await expect(page.getByTestId("asof-today")).toHaveCount(0);
    await bar.locator(".asof-bar__row").click();
    await expect(page.getByTestId("asof-today")).toBeVisible();
    await page.getByTestId("asof-today").click();
    await expect(page).not.toHaveURL(/[?&]at=/);
  });

  test("queue is one 44 px row of named controls; with as-of the stack stays within 3 x 44", async ({ page, request }) => {
    test.skip(!seed?.list, "reading list seed unavailable");
    const detail = await request.get(`${BASE}/api/kb/${seed!.list!.kb}/lists/${seed!.list!.id}`);
    const entries = ((await detail.json()) as { entries: { id: string }[] }).entries;
    test.skip(entries.length === 0, "seeded list has no entries");
    const trail = `?list=${seed!.list!.id}&entry=${entries[0].id}`;
    await open(page, SIZES[0], `${ARTIFACT}${trail}&at=${Math.floor(Date.now() / 1000)}`);
    const queue = page.getByTestId("queue-bar");
    await expect(queue).toBeVisible();
    const q = (await queue.boundingBox())!;
    expect(q.height).toBeLessThanOrEqual(44.5);
    const a = (await page.getByTestId("asof-bar").boundingBox())!;
    expect(a.height).toBeLessThanOrEqual(44.5);
    expect(q.height + a.height).toBeLessThanOrEqual(3 * 44);
    const next = page.getByTestId("queue-next");
    await expect(next).toHaveAttribute("aria-label", "next entry");
    const nb = (await next.boundingBox())!;
    expect(nb.width).toBeGreaterThanOrEqual(43.5);
    expect(nb.height).toBeGreaterThanOrEqual(43.5);
    await expectNoHorizontalScroll(page);
  });
});

test.describe("desktop is unchanged", () => {
  test.use({ hasTouch: false, isMobile: false });

  test("at 1280x800 the crumb and the More popover still exist", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(`${BASE}${ARTIFACT}`);
    await expect(page.locator(".kb-ctxbar__crumb")).toBeVisible();
    await expect(page.locator(".kb-ctxbar--phone")).toHaveCount(0);
    await page.locator('[data-kb-act="more"]').click();
    await expect(page.locator('[role="menu"] [data-kb-act="download"]')).toBeVisible();
    await expect(page.locator("[data-kb-sheet]")).toHaveCount(0);
  });
});
