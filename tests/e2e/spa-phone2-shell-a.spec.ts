import { test, expect } from "./test";
import { BASE } from "./helpers";

// PH2SHELLA (PHUI2 SHELL-A) - the phone frame. At 390x760 with touch: the Spine is menu, kb pill (no K
// tile), a Search icon and the ONE Capture node; the tab bar is five tabs; the NavSheet is slim and
// homes everything the Spine hides; the floating status pill is gone and the sheet's status row opens
// DaemonDetail. At 1280x800 the desktop shell is untouched (the desktop-DOM hashes are the byte proof;
// the assertions here are the readable twin).

test.describe("phone frame (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, hasTouch: true });

  test("one capture node: Add on the Library, the Spine button elsewhere; a tap opens the capture dialog", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await expect(page.locator(".kb-head")).toBeVisible();
    await expect(page.locator('[data-kb-act="capture"]')).toHaveCount(1);
    await expect(page.locator('.kb-head [data-kb-act="capture"]')).toHaveCount(0);
    await expect(page.locator('.kb-tabbar [data-kb-act="capture"]')).toHaveCount(0);
    const cap = page.locator('[data-kb-act="capture"]');
    await expect(cap).toBeVisible();
    const box = (await cap.boundingBox())!;
    expect(box.width).toBeGreaterThanOrEqual(43.5);
    expect(box.height).toBeGreaterThanOrEqual(43.5);
    await cap.click();
    await expect(page.getByRole("dialog", { name: "capture files" })).toBeVisible();
    await page.goto(`${BASE}/sessions`);
    await expect(page.locator('[data-kb-act="capture"]')).toHaveCount(1);
    await expect(page.locator('.kb-head [data-kb-act="capture"]')).toBeVisible();
  });

  test("Spine shows menu, pill without the K tile, and Search; no key-help button", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await expect(page.locator("[data-kb-spine-menu]")).toBeVisible();
    await expect(page.locator(".kb-head .kb-ws")).toBeVisible();
    await expect(page.locator(".kb-head .kb-ws-k")).toBeHidden();
    await expect(page.locator('.kb-head [data-testid="spine-search"]')).toBeVisible();
    await expect(page.locator('[data-kb-act="keyhelp"]')).toHaveCount(0);
    await expect(page.locator(".kb-head .kb-search-mini")).toHaveCount(0);
    const h = (await page.locator("[data-kb-spine]").boundingBox())!.height;
    expect(Math.round(h)).toBe(44);
  });

  test("the Search icon opens Cmdk", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator('.kb-head [data-testid="spine-search"]').click();
    await expect(page.getByRole("dialog", { name: "search" })).toBeVisible();
  });

  test("the kb pill opens a slim sheet; picking a kb puts it in the URL", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator(".kb-selector-wrap .kb-ws").click();
    const sheet = page.locator("#kb-picker");
    await expect(sheet).toBeVisible();
    await expect(sheet).toHaveClass(/kb-sheet--slim/);
    await expect(page.locator(".kb-popover")).toHaveCount(0);
    const rows = sheet.getByRole("option");
    expect(await rows.count()).toBeGreaterThan(1);
    // modal over the tab bar: the last row is hit-testable and the tab bar is under the scrim
    const hit = await rows.last().evaluate((el) => {
      const r = el.getBoundingClientRect();
      const top = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return !!top && el.contains(top);
    });
    expect(hit).toBe(true);
    const tabHit = await page.locator(".kb-tabbar").evaluate((el) => {
      const r = el.getBoundingClientRect();
      const top = document.elementFromPoint(r.x + 8, r.y + r.height / 2);
      return !!top && el.contains(top);
    });
    expect(tabHit).toBe(false);
    for (const r of await rows.all()) {
      expect((await r.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    }
    await expect(sheet.getByRole("option", { selected: true })).toContainText("canon");
    await sheet.getByRole("option", { name: /^nocode/ }).click();
    await expect(page).toHaveURL(/[?&]kb=nocode/);
    await expect(sheet).toHaveCount(0);
    await expect(page.locator(".kb-ws-name")).toHaveText("nocode");
  });

  test("an unscoped pill is not dimmed and the sheet says why", async ({ page }) => {
    await page.goto(`${BASE}/sessions`);
    const ws = page.locator(".kb-head .kb-ws--unscoped");
    await expect(ws).toBeVisible();
    expect(await ws.evaluate((el) => getComputedStyle(el).opacity)).toBe("1");
    await ws.click();
    await expect(page.getByTestId("kb-picker-caption")).toHaveText("Pick a corpus to open its documents.");
    // The list opens without the on-screen keyboard.
    await expect(page.getByRole("combobox", { name: "Find a corpus" })).not.toBeFocused();
  });

  test("the tab bar is Worklog, Library, Inbox, More, each at least 44 wide and tall, and Search/Capture are not among them", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    const tabs = page.locator(".kb-tabbar .kb-tabbar__tab");
    await expect(tabs.first()).toBeVisible();
    const names = await tabs.evaluateAll((els) => els.map((e) => e.getAttribute("aria-label") ?? ""));
    // An admitted caller has Terminals in front; no other difference.
    const rest = names[0] === "Terminals" ? names.slice(1) : names;
    expect(rest.map((n) => n.split(/[ ,]/)[0])).toEqual(["Worklog", "Library", "Inbox", "More"]);
    for (const t of await tabs.all()) {
      const b = (await t.boundingBox())!;
      expect(b.width).toBeGreaterThanOrEqual(43.5);
      expect(b.height).toBeGreaterThanOrEqual(43.5);
    }
    const tb = (await page.locator(".kb-tabbar").boundingBox())!;
    expect(tb.height).toBeLessThanOrEqual(48.5);
  });

  test("More opens the slim NavSheet: Settings and theme are header icons, theme keeps it open", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator('[data-kb-tab="more"]').click();
    const sheet = page.locator("#kb-navsheet");
    await expect(sheet).toBeVisible();
    await expect(sheet).toHaveClass(/kb-sheet--slim/);
    await expect(sheet.getByText("Navigate", { exact: true })).toHaveCount(0);
    await expect(sheet.locator(".kb-navlist__head").getByRole("link", { name: "Settings" })).toBeVisible();
    await sheet.getByTestId("navlist-theme").click();
    await expect(sheet).toBeVisible();
    await expect(sheet.getByTestId("navlist-saved")).toBeVisible();
    await expect(sheet.getByTestId("navlist-guide")).toBeVisible();
  });

  test("the Icon guide row replaces the NavSheet with the guide", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator('[data-kb-tab="more"]').click();
    await page.getByTestId("navlist-guide").click();
    await expect(page.locator("#kb-navsheet")).toHaveCount(0);
    const guide = page.locator("#kb-icon-guide");
    await expect(guide).toBeVisible();
    await expect(guide).toContainText("Saved queries");
    await expect(guide).toContainText("Hide panel");
  });

  test("the Saved queries row opens the saved-queries sheet", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await page.locator('[data-kb-tab="more"]').click();
    await page.getByTestId("navlist-saved").click();
    await expect(page.locator("#kb-navsheet")).toHaveCount(0);
    await expect(page.locator("#kb-saved-queries")).toBeVisible();
    await page.getByTestId("saved-save-current").click();
    await expect(page.getByRole("textbox", { name: "Name this query" })).toBeVisible();
  });

  test("the status row opens DaemonDetail and replaces the NavSheet; there is no floating pill", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    await expect(page.locator(".pill-container")).toHaveCount(0);
    await page.locator('[data-kb-tab="more"]').click();
    await expect(page.locator("#kb-navsheet")).toBeVisible();
    await page.getByTestId("navlist-status").click();
    await expect(page.locator("#kb-navsheet")).toHaveCount(0);
    const status = page.locator("#kb-status-sheet");
    await expect(status).toBeVisible();
    await expect(status.locator(".pill-panel__row, .pill-panel__metrics").first()).toBeVisible();
    await expect(page.locator(".pill-container")).toHaveCount(0);
  });

  test("the reader has no tab bar", async ({ page }) => {
    await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
    await expect(page.locator(".kb-tabbar")).toHaveCount(0);
  });

  test("the MobileDrawer close control is at least 44 (css)", async ({ page }) => {
    await page.goto(`${BASE}/?kb=canon`);
    const css = await page.evaluate(() => {
      const el = document.createElement("button");
      el.className = "kb-drawer__close";
      document.body.appendChild(el);
      const cs = getComputedStyle(el);
      const out = { w: parseFloat(cs.minWidth), h: parseFloat(cs.minHeight) };
      el.remove();
      return out;
    });
    expect(css.w).toBeGreaterThanOrEqual(44);
    expect(css.h).toBeGreaterThanOrEqual(44);
  });
});

test.describe("desktop shell stays (1280x800)", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("the old popover, search launcher and key-help button exist; no tab bar or pill", async ({ page }) => {
    await page.goto(`${BASE}/sessions`);
    await expect(page.locator(".kb-head .kb-search-mini")).toBeVisible();
    await expect(page.locator('.kb-head [data-kb-act="keyhelp"]')).toBeVisible();
    await expect(page.locator('.kb-head [data-kb-act="capture"]')).toHaveCount(1);
    await expect(page.locator('[data-testid="spine-search"]')).toHaveCount(0);
    await expect(page.locator(".kb-tabbar")).toHaveCount(0);
    await expect(page.locator(".pill-container")).toHaveCount(0);
    await page.locator(".kb-selector-wrap .kb-ws").click();
    await expect(page.locator(".kb-popover")).toBeVisible();
    await expect(page.locator("#kb-picker")).toHaveCount(0);
  });
});
