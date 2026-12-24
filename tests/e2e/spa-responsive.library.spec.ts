import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";
import { ARTIFACT, expectNoHorizontalScroll } from "./fixtures/phone2-fixtures";

// PHUI2 unit 0b - split out of spa-responsive.spec.ts (a pure move: same titles, same assertions) so
// the phone units that own the Library landing edit a file of their own. See spa-responsive.spec.ts for the
// selector guide of the whole group.

const base = () => BASE;

test.describe("mobile library landing (OL L6)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("Front Page is one column; lead at the title step; coverage below", async ({ page }) => {
    // The coverage column is there only when there is something in it: an open comment, whichever test runs before.
    await page.route("**/api/inbox*", (r) =>
      r.fulfill({
        json: {
          total_open: 1,
          items: [
            {
              kb: "canon",
              artifact_id: "seeded-artifact",
              source_relative: "kitchen-sink.html",
              title: "Kitchen sink",
              comment_id: "seeded-comment",
              excerpt: "a seeded open comment",
              author: "you",
              reply_count: 0,
              anchor: "file",
              stale: false,
              created_at: 1760000000,
              updated_at: 1760000000,
            },
          ],
        },
      }),
    );
    await page.goto(`${base()}/?kb=canon`);
    const band = page.locator('[data-testid="frontpage"]');
    await expect(band).toBeVisible();
    await expect(page.locator(".kb-card").first()).toBeVisible();
    await expectNoHorizontalScroll(page);

    const cols = await page.locator(".kb-fp__page").evaluate(
      (el) => getComputedStyle(el).gridTemplateColumns.trim().split(/\s+/).length,
    );
    expect(cols).toBe(1);

    const lead = page.locator(".kb-fp__lead-title");
    await expect(lead).toHaveCount(1);
    const [leadPx, titlePx] = await lead.evaluate((el) => [
      parseFloat(getComputedStyle(el).fontSize),
      parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--fs-title")),
    ]);
    expect(leadPx).toBe(titlePx);

    // Both edges in one read: the main column still grows while its cards load. A column that is not drawn has no place.
    const gap = () =>
      page.evaluate(() => {
        const [main, cov] = [".kb-fp__main", ".kb-fp__coverage"].map((s) => document.querySelector(s)!);
        const drawn = main.getClientRects().length > 0 && cov.getClientRects().length > 0;
        return drawn ? cov.getBoundingClientRect().top - main.getBoundingClientRect().bottom : 0;
      });
    await expect(page.locator(".kb-fp__main")).toHaveCount(1);
    await expect(page.locator(".kb-fp__coverage")).toBeVisible();
    await expect.poll(gap, { message: "the coverage column sits under the main one" }).toBeGreaterThanOrEqual(-1);
  });

  test("ViewBar controls and Front Page tools are >=44px; the bar is one row", async ({ page }) => {
    await page.goto(`${base()}/?kb=canon`);
    await expect(page.locator("[data-kb-viewbar]").first()).toBeVisible();
    const targets = [
      page.locator("[data-kb-viewbar] .kb-viewbar__btn"),
      page.locator("[data-kb-viewbar] .kb-viewbar__select"),
      page.locator(".kb-fp__tool"),
      page.locator("[data-kb-spine-menu]"),
      page.locator(".kb-head .kb-ws"),
      page.locator('.kb-head [data-testid="spine-search"]'),
    ];
    let seen = 0;
    for (const loc of targets) {
      for (const el of await loc.all()) {
        if (!(await el.isVisible())) continue;
        const box = await el.boundingBox();
        expect(box?.height ?? 0).toBeGreaterThanOrEqual(43.5);
        seen++;
      }
    }
    expect(seen).toBeGreaterThan(2);

    const rows = await page.locator("[data-kb-viewbar]").first().evaluate((bar) => {
      const tops = new Set<number>();
      for (const c of Array.from(bar.querySelectorAll<HTMLElement>(".kb-viewbar__lead, .kb-viewbar__clusters"))) {
        tops.add(Math.round(c.getBoundingClientRect().top));
      }
      return tops.size;
    });
    expect(rows).toBeLessThanOrEqual(1);
  });

  test("touch cards carry no action buttons; Download lives in the reader More menu", async ({ page }) => {
    await page.goto(`${base()}/?kb=canon&folder=pm&sort=title&dir=asc`);
    await expect(page.locator(".kb-card").first()).toBeVisible();
    const actions = await page.locator(".kb-card__action").all();
    expect(actions.length).toBeGreaterThan(0);
    for (const a of actions) {
      await expect(a).toBeHidden();
    }
    await page.goto(`${base()}/?kb=canon&view=list`);
    await expect(page.locator(".list-row:not(.list-row--head)").first()).toBeVisible();
    const dls = await page.locator(".list-row__download").all();
    expect(dls.length).toBeGreaterThan(0);
    for (const d of dls) {
      await expect(d).toBeHidden();
    }
    await page.goto(`${base()}${ARTIFACT}`);
    await page.locator('[data-kb-act="more"]').click();
    // PH2-BAR: on a phone More is a sheet, not a role=menu popover.
    await expect(page.locator('[data-kb-sheet] [data-kb-act="download"]')).toBeVisible();
  });

});
