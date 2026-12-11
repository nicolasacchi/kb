import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { noHorizontalOverflow, sweepTargets } from "./fixtures/phone2-probe";

// PH2LONG (PHUI2 LONG-lite) - Settings on a phone: remove asks first, the Config save bar clears the tab bar,
// wide tables scroll inside themselves, and the buttons and inputs are 44 px targets with a 16 px form font.
// The shared theme picker (ui/, not owned here) is allowed in the sweep. The desktop DOM is unchanged (the settings-*.sha256 hashes in phone2-desktop-dom are the byte proof).

const TOUCH = { hasTouch: true, isMobile: true } as const;
const TABS = ["overview", "live", "slo", "errors", "quarantine", "excluded", "shares", "config", "users", "admin", "pipeline", "traffic", "preferences", "census"];
const DAEMON = "http://127.0.0.1:59999";

async function open(page: Page, tab: string, ready: string): Promise<void> {
  await page.goto(`${BASE}/settings#${tab}`);
  await page.locator(ready).first().waitFor({ state: "visible", timeout: 20_000 });
}

for (const size of [
  { width: 390, height: 760 },
  { width: 360, height: 640 },
]) {
  test.describe(`settings on a phone (${size.width}x${size.height})`, () => {
    test.use({ viewport: size, ...TOUCH });

    test("remove asks first and the row stays until Remove is tapped", async ({ page }) => {
      await page.addInitScript((u) => localStorage.setItem("kb:daemons", JSON.stringify([u])), DAEMON);
      await open(page, "preferences", ".dmgr__list");
      const remove = page.locator(".dmgr__remove").first();
      await expect(remove).toHaveCount(1);
      await remove.tap();
      const go = page.locator(".confirm__go");
      await expect(go).toBeVisible();
      await expect(page.locator(".dmgr__row")).toHaveCount(1);
      await page.locator(".confirm__cancel").tap();
      await expect(page.locator(".dmgr__row")).toHaveCount(1);
      await remove.tap();
      await page.locator(".confirm__go").tap();
      await expect(page.locator(".dmgr__row")).toHaveCount(0);
    });

    test("the Config save button is a 44 px target the tab bar does not cover", async ({ page }) => {
      await open(page, "config", ".cfg__save");
      const save = page.locator(".cfg__save").first();
      await save.scrollIntoViewIfNeeded();
      const box = (await save.boundingBox())!;
      expect(box.height).toBeGreaterThanOrEqual(43.5);
      const hit = await save.evaluate((el) => {
        const r = el.getBoundingClientRect();
        const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        return { tabbar: !!top?.closest(".kb-tabbar"), self: el.contains(top) };
      });
      expect(hit.tabbar).toBe(false);
      expect(hit.self).toBe(true);
    });

    test("no tab scrolls the page sideways and no panel overflows outside a table", async ({ page }) => {
      for (const id of TABS) {
        await page.goto(`${BASE}/settings#${id}`);
        await page.locator('[role="tabpanel"]').first().waitFor({ state: "visible", timeout: 20_000 });
        await page.waitForTimeout(400);
        expect(await noHorizontalOverflow(page), `page overflow on ${id}`).toBeLessThanOrEqual(0);
        const panel = await page.evaluate(() => {
          const p = document.querySelector<HTMLElement>('[role="tabpanel"]')!;
          const right = p.getBoundingClientRect().right;
          const out = [...p.querySelectorAll<HTMLElement>("*")]
            .filter((e) => e.getBoundingClientRect().right > right + 0.5 && !e.closest(".dash__table"))
            .slice(0, 6)
            .map((e) => `${e.tagName.toLowerCase()}.${[...e.classList].join(".")}@${Math.round(e.getBoundingClientRect().right - right)}`);
          return { over: p.scrollWidth - p.clientWidth, out };
        });
        expect(panel.over, `panel overflow on ${id}: ${panel.out.join(" ")}`).toBeLessThanOrEqual(0);
      }
    });

    test("Config and Preferences controls are 44 px with a 16 px form font", async ({ page }) => {
      for (const tab of ["config", "preferences"]) {
        await open(page, tab, '[role="tabpanel"] button, [role="tabpanel"] input');
        await page.waitForTimeout(300);
        const small = await sweepTargets(page, ".settings__panel", ['input[type="checkbox"]', 'input[type="radio"]', "a[href]", ".kbc-themepicker__row", ".kbc-themepicker__segbtn"]);
        expect(small, `targets under 44 on ${tab}`).toEqual([]);
        const fonts = await page.evaluate(() =>
          [...document.querySelectorAll<HTMLElement>('.settings__panel input:not([type="checkbox"]):not([type="radio"]):not([type="hidden"]), .settings__panel select, .settings__panel textarea')]
            .filter((e) => e.getBoundingClientRect().width > 0)
            .map((e) => parseFloat(getComputedStyle(e).fontSize)),
        );
        for (const f of fonts) expect(f).toBeGreaterThanOrEqual(16);
      }
    });
  });
}
