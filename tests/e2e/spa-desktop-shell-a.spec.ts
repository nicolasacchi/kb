import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { expectAllChips, seedAllChips } from "./fixtures/desk-fixtures";

// DKSHELLA (DK-SHELL-A) - the desktop Spine on the shared primitives, at 1280x720 with a fine pointer:
// the corpus menu is a search field over a keyboard-driven list, saved queries take their name inline (no browser
// prompt), the theme cycles in one click, the key-help button opens the sheet, the blocked chip's word is
// painted from 1500px up and clipped below, and the bar stays inside the window at 861, 1024 and 1280.
// The phone Spine is pinned by Header.phone.dom.test and spa-phone2-shell-a.

test.use({ viewport: { width: 1280, height: 720 }, hasTouch: false });
test.beforeEach(({ browserName }) => {
  test.skip(browserName !== "chromium", "desktop shell is Chromium only");
});

async function noBrowserPrompt(page: Page): Promise<string[]> {
  const seen: string[] = [];
  page.on("dialog", (d) => {
    seen.push(d.message());
    void d.dismiss();
  });
  return seen;
}

test("the workspace selector: ArrowDown + Enter picks a kb, Esc closes and returns focus", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon&view=list`);
  const pill = page.locator(".kb-selector-wrap .kb-ws");
  await pill.click();
  const listbox = page.getByRole("listbox");
  await expect(listbox).toBeVisible();
  const options = listbox.getByRole("option");
  expect(await options.count()).toBeGreaterThan(1);
  // The name alone: a row also carries its document count.
  const names = (await options.locator(".kb-picker__name").allInnerTexts()).map((t) => t.trim());
  expect(names).toContain("nocode");
  expect(names).not.toContain("mem");
  const field = page.getByRole("combobox", { name: "Find a corpus" });
  await expect(field).toBeFocused();
  await expect(field).toHaveAttribute("aria-activedescendant", (await options.first().getAttribute("id"))!);
  // Esc first: the listbox closes and focus returns to the pill.
  await page.keyboard.press("Escape");
  await expect(listbox).toHaveCount(0);
  await expect(pill).toBeFocused();
  // Then the keyboard pick.
  await page.keyboard.press("Enter");
  await expect(listbox).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(new RegExp(`kb=${names[1]}`));
  await expect(page).toHaveURL(/view=list/);
  await expect(page.locator(".kb-ws-name")).toHaveText(names[1]);
});

test("the corpus menu finds a memory corpus by its name and opens Memory", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon`);
  await page.locator(".kb-selector-wrap .kb-ws").click();
  await page.keyboard.type("mem");
  const row = page.getByRole("option", { name: "mem, in Memory" });
  await expect(row).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/memory\?scope=global$/);
  await expect(page.locator(".kb-ws-name")).toHaveText("Corpora");
});

test("Ctrl+K goes to a corpus by the start of its name", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon`);
  await expect(page.locator(".kb-ws-name")).toHaveText("canon");
  await page.keyboard.press("Control+k");
  await page.getByRole("textbox", { name: "search query" }).fill("noc");
  await page.getByRole("option", { name: "Go to corpus nocode" }).click();
  await expect(page).toHaveURL(/\?kb=nocode$/);
  await expect(page.locator(".kb-ws-name")).toHaveText("nocode");
});

test("saved queries: the name is typed inline (no browser prompt), saved, restored, removed", async ({ page }) => {
  const dialogs = await noBrowserPrompt(page);
  const name = `shell-a-${Date.now()}`;
  await page.goto(`${BASE}/?kb=canon&view=list`);
  await page.getByRole("button", { name: "saved queries" }).click();
  await page.getByRole("menuitem", { name: /Save current query/ }).click();
  const field = page.getByRole("textbox", { name: "Name this query" });
  await expect(field).toBeFocused();
  await field.fill(name);
  // The daemon-side copy is written in the background; let it land before leaving the page.
  const stored = page.waitForResponse((r) => r.url().includes("/api/saved-queries") && r.request().method() === "POST");
  await field.press("Enter");
  await stored;
  await expect(field).toHaveCount(0);
  // Restore from somewhere else.
  await page.goto(`${BASE}/sessions`);
  await page.getByRole("button", { name: "saved queries" }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
  await expect(page).toHaveURL(/kb=canon/);
  await expect(page).toHaveURL(/view=list/);
  // Remove it again (the store is shared across specs).
  await page.getByRole("button", { name: /saved quer/ }).click();
  const removed = page.waitForResponse((r) => r.url().includes("/api/saved-queries/") && r.request().method() === "DELETE");
  await page.getByRole("menuitem", { name: `Remove ${name}` }).click();
  await removed;
  await page.getByRole("button", { name: /saved quer/ }).click();
  await expect(page.getByRole("menuitem", { name, exact: true })).toHaveCount(0);
  expect(dialogs).toEqual([]);
});

test("saved queries: Esc cancels the inline field", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon`);
  await page.getByRole("button", { name: "saved queries" }).click();
  await page.getByRole("menuitem", { name: /Save current query/ }).click();
  const field = page.getByRole("textbox", { name: "Name this query" });
  await field.fill("never saved");
  await field.press("Escape");
  await expect(field).toHaveCount(0);
});

test("theme changes in one click, and the name stays 'cycle theme'", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon`);
  const btn = page.getByRole("button", { name: "cycle theme" });
  const title0 = await btn.getAttribute("title");
  const icon0 = await btn.innerHTML();
  await btn.click();
  const after = page.getByRole("button", { name: "cycle theme" });
  expect(await after.getAttribute("title")).not.toBe(title0);
  expect(await after.innerHTML()).not.toBe(icon0);
  // dark -> light -> system -> dark: put the preference back.
  await after.click();
  await page.getByRole("button", { name: "cycle theme" }).click();
  expect(await page.getByRole("button", { name: "cycle theme" }).getAttribute("title")).toBe(title0);
});

test("the keyboard-help button opens the shortcuts dialog", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon`);
  const btn = page.locator('.kb-head [data-kb-act="keyhelp"]');
  await expect(btn).toHaveAttribute("title", "keyboard shortcuts (?)");
  await btn.click();
  await expect(page.getByRole("dialog", { name: "keyboard shortcuts" })).toBeVisible();
});

test("the blocked word is painted from 1500px up and clipped below", async ({ page }) => {
  await seedAllChips(page);
  await page.goto(`${BASE}/?kb=canon`);
  await expectAllChips(page);
  const word = page.locator('[data-testid="header-waiting"] .kb-ibtn__word');
  await expect(word).toHaveText("1 blocked · 2 waiting");
  const width = () => word.evaluate((el) => el.getBoundingClientRect().width);
  await page.setViewportSize({ width: 1500, height: 800 });
  await expect.poll(width).toBeGreaterThan(40);
  await page.setViewportSize({ width: 1280, height: 720 });
  await expect.poll(width).toBeLessThanOrEqual(1);
  // Still named, still in the DOM.
  await expect(page.getByTestId("header-waiting")).toContainText("1 blocked");
});

for (const w of [861, 1024, 1280]) {
  test(`the 44px bar stays inside the window at ${w}px with every chip seeded`, async ({ page }) => {
    await seedAllChips(page);
    await page.setViewportSize({ width: w, height: 720 });
    await page.goto(`${BASE}/?kb=canon`);
    await expectAllChips(page);
    const m = await page.evaluate(() => {
      const spine = document.querySelector<HTMLElement>("[data-kb-spine]")!;
      const outside: string[] = [];
      for (const el of Array.from(spine.querySelectorAll<HTMLElement>("a, button"))) {
        const cs = getComputedStyle(el);
        if (cs.display === "none" || cs.visibility === "hidden") continue;
        const r = el.getBoundingClientRect();
        if (r.width < 1 || r.height < 1) continue;
        if (r.left < -0.5 || r.right > window.innerWidth + 0.5) outside.push(el.getAttribute("aria-label") ?? el.tagName);
      }
      return {
        h: spine.getBoundingClientRect().height,
        docW: document.documentElement.scrollWidth,
        innerW: window.innerWidth,
        spineScroll: spine.scrollWidth,
        spineClient: spine.clientWidth,
        outside,
      };
    });
    expect(Math.round(m.h)).toBe(44);
    expect(m.docW, "page scrolls sideways").toBeLessThanOrEqual(m.innerW);
    expect(m.spineScroll, "bar content wider than the bar").toBeLessThanOrEqual(m.spineClient);
    expect(m.outside).toEqual([]);
    await expect(page.getByRole("link", { name: "Settings" })).toBeVisible();
  });
}

test("prefers-reduced-motion turns the active status dot's pulse off", async ({ page }) => {
  await page.goto(`${BASE}/?kb=canon`);
  await page.locator(".kb-head").waitFor();
  // The dot only pulses while the daemon reports live traffic; paint one directly (the rule is global).
  const anim = () =>
    page.evaluate(() => {
      document.getElementById("pulse-probe")?.remove();
      const el = document.createElement("span");
      el.id = "pulse-probe";
      el.className = "kb-status-pulse is-active";
      document.body.appendChild(el);
      return getComputedStyle(el).animationName;
    });
  await page.emulateMedia({ reducedMotion: "no-preference" });
  expect(await anim(), "the pulse animates without the preference").not.toBe("none");
  await page.emulateMedia({ reducedMotion: "reduce" });
  expect(await anim(), "reduced motion switches it off").toBe("none");
});
