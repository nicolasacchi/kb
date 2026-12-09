import { expect, test } from "@playwright/test";
import { KNOWN_FILE } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { expectTapHeight, noHorizontalOverflow, sweepTargets } from "./phone2-probe";

/// v0.44 X2 (A9.f7) - V80-R7's touch-target floor, asserted in a browser. PHUI2 unit 0b split this
/// file per surface (a pure move: same describe title, same test titles, same assertions). R7 swept six
/// pages (Home, Search, Reader, Reviews, Room, review-diff) with `min-height: 44px` / padding +
/// negative-margin hit-slop under `@media (pointer: coarse)`; `hasTouch` + `isMobile` make the pointer
/// coarse, so the real media query applies.

test.describe("V80-R7 touch targets are >= 44px on the six named pages (A9.f7)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("coarse pointer is in effect", async ({ page }) => {
    await page.goto(`${BASE}/`);
    expect(await page.evaluate(() => window.matchMedia("(pointer: coarse)").matches)).toBe(true);
  });

  test("Home", async ({ page }) => {
    await page.goto(`${BASE}/`);
    await expectTapHeight(page, ".kbc-home-card__name");
  });

  // PH2-CSHELL - every interactive box on the five shell pages is a 44 px target. The allow-list names what
  // another unit owns or what is deliberately inline text:
  //  - `.kbc-inbox__row`: the review inbox row (CREV-ROOM owns `reviews/InboxList.tsx`);
  //  - `.kbc-metaline a`: a "·"-separated caption link, text-sized by design (the paper's rule 7 exempts
  //    inline text links inside a sentence);
  //  - `.kbc-codeview *`: the code surface.
  const ALLOW = [".kbc-inbox__row", ".kbc-inbox__row *", ".kbc-metaline a", ".kbc-codeview *"];
  const PAGES: [string, string, string][] = [
    ["Inbox", "/~inbox", "[data-kbc-inbox-refresh]"],
    ["Collections", `/r/${REPO_NAME}/~collections`, "[data-kbc-collections]"],
    ["Settings", "/~settings", "[data-kbc-settings]"],
    ["Workspaces", `/r/${REPO_NAME}/~workspaces`, ".kbc-sets"],
  ];
  for (const [name, path, ready] of PAGES) {
    test(name, async ({ page }) => {
      await page.goto(`${BASE}${path}`);
      await expect(page.locator(ready).first()).toBeVisible({ timeout: 15_000 });
      expect(await sweepTargets(page, ".kbc-approute", ALLOW), `${name}: boxes under 44`).toEqual([]);
      expect(await noHorizontalOverflow(page), `${name}: horizontal overflow`).toBe(0);
    });
  }

  test("Home sweep and the collapsed RepoCard", async ({ page }) => {
    await page.goto(`${BASE}/`);
    await expect(page.locator(".kbc-home-card__name").first()).toBeVisible({ timeout: 15_000 });
    expect(await sweepTargets(page, ".kbc-approute", ALLOW), "Home: boxes under 44").toEqual([]);
    expect(await noHorizontalOverflow(page)).toBe(0);
  });

  test("the Spine menu button is a 44 x 44 target and the bar is 44 tall", async ({ page }) => {
    await page.goto(`${BASE}/`);
    const menu = page.locator("[data-kb-spine-menu]");
    await expect(menu).toBeVisible({ timeout: 15_000 });
    const box = await menu.boundingBox();
    expect(box!.width).toBeGreaterThanOrEqual(43.5);
    expect(box!.height).toBeGreaterThanOrEqual(43.5);
    const bar = await page.locator("[data-kb-spine]").boundingBox();
    expect(bar!.height).toBe(44);
    // The content box (what the menu button sits in) is 44 too: no 1 px border eats it.
    const content = await page.locator("[data-kb-spine]").evaluate((e) => e.clientHeight);
    expect(content).toBe(44);
  });
});

/// PH2-CSHELL - Q1, now an assertion: the Spine at 360 with a 40-char repo name and a 30-char ref neither
/// scrolls the page nor lets the bar grow past the viewport, and the menu and search stay full targets.
test.describe("Spine at 360 with the long Q1 names", () => {
  test.use({ viewport: { width: 360, height: 640 }, hasTouch: true, isMobile: true });

  test("no overflow, 44 tall, menu and search intact", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}?ref=main`);
    await expect(page.locator("[data-kbc-ref-chip]")).toBeVisible({ timeout: 15_000 });
    await page.evaluate(() => {
      const repo = document.querySelector<HTMLElement>(".kbc-repopill-name");
      if (repo) repo.textContent = "r".repeat(40);
      const ref = document.querySelector<HTMLElement>("[data-kbc-ref-chip]");
      if (ref) ref.textContent = "@" + "b".repeat(30);
    });
    const bar = await page.evaluate(() => {
      const el = document.querySelector<HTMLElement>("[data-kb-spine]")!;
      return { client: el.clientWidth, scroll: el.scrollWidth, h: el.getBoundingClientRect().height };
    });
    expect(bar.scroll).toBeLessThanOrEqual(bar.client);
    expect(bar.h).toBe(44);
    expect(await noHorizontalOverflow(page)).toBe(0);
    const menu = await page.locator("[data-kb-spine-menu]").boundingBox();
    expect(menu!.width).toBeGreaterThanOrEqual(43.5);
    expect(menu!.height).toBeGreaterThanOrEqual(43.5);
    expect(menu!.x + menu!.width).toBeLessThanOrEqual(360 + 0.5);
    const search = await page.locator(".kbc-topbar__search").boundingBox();
    expect(search!.width).toBeGreaterThanOrEqual(43.5);
    // The long labels ellipsize; they do not wrap or grow the chip taller than the bar.
    const ref = await page.locator("[data-kbc-ref-chip]").boundingBox();
    expect(ref!.height).toBeLessThanOrEqual(44.5);
  });
});
