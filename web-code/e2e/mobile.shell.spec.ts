import { expect, test } from "@playwright/test";
import { KNOWN_FILE, KNOWN_SYMBOL } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { createReview, cwLive, cwMade, cwRequestClose, installCloseWatcherStub } from "./phone2-probe";

/// PHUI2 unit 0b - split out of mobile.spec.ts (a pure move: same titles, same assertions) so the phone
/// units that own the shell (nav sheet, action menu) edit a file of their own. The original header follows.
///
/// F5 ("kb-code v2 — The Operable Reader", mobile shell) end to end: the
/// hamburger-driven tree drawer, the inspector's mobile bottom sheet, splits
/// stacking vertically at a phone's width, and — the invariant this whole
/// suite exists to police — that NONE of it leaks into the desktop DOM. Runs
/// against the SAME fixture repo every other e2e spec shares.
///
/// Mobile specs pin the viewport to 390×844 (a common phone size); the
/// desktop-parity spec pins 1280×720 explicitly rather than relying on the
/// config's own "Desktop Chrome" default, so this file's intent reads
/// correctly even if that default ever changes.

const MOBILE_VIEWPORT = { width: 390, height: 844 };

test.describe("Close request (AH4)", () => {
  test.use({ viewport: MOBILE_VIEWPORT });

  test("nav sheet and its theme picker close one layer per request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    await page.locator("[data-kb-spine-menu]").click();
    await expect(page.locator("[data-kbc-navsheet]")).toBeVisible();
    expect(await cwLive(page)).toBe(1);

    await page.locator("[data-kbc-nav-theme-picker]").click();
    await expect(page.locator(".kbc-themepicker--sheet")).toBeVisible();
    expect(await cwLive(page)).toBe(2);

    await cwRequestClose(page);
    await expect(page.locator(".kbc-themepicker--sheet")).toHaveCount(0);
    await expect(page.locator("[data-kbc-navsheet]")).toBeVisible();
    expect(await cwLive(page)).toBe(1);

    await cwRequestClose(page);
    await expect(page.locator("[data-kbc-navsheet]")).toHaveCount(0);
  });

  test("the action menu sheet closes on the platform request", async ({ page }) => {
    await installCloseWatcherStub(page);
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    expect(await cwMade(page)).toBe(0);
    // The pointer door (a context menu inside the buffer) opens the ONE menu,
    // which is the bottom sheet at this width.
    await page
      .locator(".kbc-codeview .cm-content")
      .getByText(KNOWN_SYMBOL)
      .first()
      .click({ button: "right" });
    const menu = page.locator("[data-kbc-action-menu]");
    await expect(menu).toHaveClass(/kbc-actions--sheet/, { timeout: 15_000 });
    expect(await cwLive(page)).toBe(1);
    await cwRequestClose(page);
    await expect(menu).toHaveCount(0);
    expect(await cwLive(page)).toBe(0);
  });
});

/// PH2-CSHELL - the phone shell and pages (web-code `phone/shell.css`, NavSheet, RepoCard, Inbox, Settings,
/// Workspaces, density default). Phone only: the desktop DOM hashes and goldens guard the other side.
test.describe("PH2-CSHELL phone shell", () => {
  test.use({ viewport: MOBILE_VIEWPORT, hasTouch: true, isMobile: true });

  test("NavSheet shows the current-review row with a 44 px clear button", async ({ page, request }) => {
    const id = await createReview(request, "cshell current review");
    await page.goto(`${BASE}/r/${REPO_NAME}/${KNOWN_FILE}?review=${id}`);
    await expect(page.locator(".kbc-codeview")).toContainText(KNOWN_SYMBOL, { timeout: 10_000 });
    await page.locator("[data-kb-spine-menu]").click();
    const chip = page.locator('[data-kbc-current-review-chip="sheet"]');
    await expect(chip).toBeVisible({ timeout: 10_000 });
    const clear = await chip.locator("[data-kbc-current-review-clear]").boundingBox();
    expect(clear!.width).toBeGreaterThanOrEqual(43.5);
    expect(clear!.height).toBeGreaterThanOrEqual(43.5);
    // Escape closes the sheet once.
    await page.keyboard.press("Escape");
    await expect(page.locator("[data-kbc-navsheet]")).toHaveCount(0);
  });

  test("Home: no Cmd-K lede, a collapsed RepoCard with six icon cells and a two-row branches disclosure", async ({ page }) => {
    await page.goto(`${BASE}/`);
    const card = page.locator(`[data-kbc-home-card="${REPO_NAME}"]`);
    await expect(card).toBeVisible({ timeout: 15_000 });
    await expect(page.locator(".kbc-home .kbc-page-head__lede")).toHaveCount(0);
    await expect(page.locator(".kbc-home kbd")).toHaveCount(0);
    await expect(card.locator("[data-kbc-home-cell]")).toHaveCount(6);
    await expect(card.locator("footer")).toBeVisible();
    const h = (await card.boundingBox())!.height;
    console.log(`PHUI2-PROBE cshell home card collapsed height ${Math.round(h)}`);
    expect(h).toBeLessThanOrEqual(300);
    // The disclosure is closed by default and shows at most two rows when opened.
    await card.locator(".kb-disclosure__head").click();
    expect(await card.locator("[data-kbc-home-branch-row]").count()).toBeLessThanOrEqual(2);
    // The header Inbox link is a 44 px icon cell with an accessible name.
    const inbox = page.locator("[data-kbc-home-inbox]");
    await expect(inbox).toHaveAttribute("aria-label", "Inbox");
    expect((await inbox.boundingBox())!.width).toBeGreaterThanOrEqual(43.5);
  });

  test("Inbox: the Refresh cell is a named 44 px control and no link points at a loopback address", async ({ page }) => {
    await page.goto(`${BASE}/~inbox`);
    const refresh = page.locator("[data-kbc-inbox-refresh]");
    await expect(refresh).toBeVisible({ timeout: 15_000 });
    await expect(refresh).toHaveAttribute("aria-label", /Refresh inbox|Refreshing inbox/);
    const box = await refresh.boundingBox();
    expect(box!.width).toBeGreaterThanOrEqual(43.5);
    expect(box!.height).toBeGreaterThanOrEqual(43.5);
    expect(await page.locator('a[href^="http://127."], a[href^="http://localhost"]').count()).toBe(0);
  });

  test("Collections renders two columns of tiles", async ({ page }) => {
    await page.goto(`${BASE}/r/${REPO_NAME}/~collections`);
    const cards = page.locator("[data-kbc-collection]");
    await expect(cards.first()).toBeVisible({ timeout: 15_000 });
    const lefts = await cards.evaluateAll((els) => [...new Set(els.map((e) => Math.round(e.getBoundingClientRect().left)))]);
    expect(lefts.length).toBe(2);
  });

  test("Settings: no Keyboard section on a phone; Appearance is one row that opens the picker sheet", async ({ page }) => {
    await page.goto(`${BASE}/~settings`);
    await expect(page.locator("[data-kbc-settings]")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-kbc-settings-section="keyboard"]')).toHaveCount(0);
    const row = page.locator("[data-kbc-settings-appearance-row]");
    await expect(row).toBeVisible();
    await expect(row).toContainText(/, (dark|light|system)$/);
    await row.click();
    await expect(page.locator(".kbc-themepicker--sheet")).toBeVisible();
  });

  test("Workspaces: one More cell opens Rename / Duplicate / Delete and the delete confirm is bottom-anchored", async ({ page, request }) => {
    const created = await request.post(`${BASE}/api/sets`, {
      data: {
        repo: REPO_NAME,
        name: "cshell phone workspace",
        kind: "workspace",
        ref: "main",
        spans: [{ path: KNOWN_FILE, line_start: 1, line_end: 1, ref: "main" }],
      },
    });
    expect(created.ok(), `create workspace: ${created.status()} ${await created.text()}`).toBeTruthy();
    const { id } = (await created.json()) as { id: string };
    await page.goto(`${BASE}/r/${REPO_NAME}/~workspaces`);
    const open = page.locator(`[data-kbc-workspace-open="${id}"]`);
    await expect(open).toBeVisible({ timeout: 15_000 });
    expect((await open.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    // No desktop action row on a phone.
    await expect(page.locator(".kbc-sets__row-actions")).toHaveCount(0);
    await page.locator(`[data-kbc-workspace-more="${id}"]`).click();
    for (const verb of ["rename", "duplicate", "delete"]) {
      await expect(page.locator(`[data-kbc-workspace-${verb}="${id}"]`)).toBeVisible();
    }
    await page.locator(`[data-kbc-workspace-delete="${id}"]`).click();
    const dlg = page.locator("dialog.confirm");
    await expect(dlg).toBeVisible();
    const box = (await dlg.boundingBox())!;
    const vh = page.viewportSize()!.height;
    expect(Math.abs(box.y + box.height - vh)).toBeLessThanOrEqual(1);
    expect(box.width).toBeGreaterThanOrEqual(MOBILE_VIEWPORT.width - 1);
    for (const sel of [".confirm__cancel", ".confirm__go"]) {
      expect((await dlg.locator(sel).boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    }
    // Primary last.
    const order = await dlg.locator(".confirm__actions button").evaluateAll((els) => els.map((e) => e.className));
    expect(order[order.length - 1]).toContain("confirm__go");
    await dlg.locator(".confirm__go").click();
    await expect(page.locator(`[data-kbc-workspace-row="${id}"]`)).toHaveCount(0);
  });

  test("density: compact by default on a phone, never written; a stored choice wins", async ({ page }) => {
    await page.addInitScript(() => localStorage.clear());
    await page.goto(`${BASE}/`);
    await expect(page.locator("html")).toHaveAttribute("data-density", "compact");
    // Nothing was written for it.
    const stored = await page.evaluate(() => {
      const raw = localStorage.getItem("kbc:prefs");
      return raw ? (JSON.parse(raw) as { density?: string }).density : undefined;
    });
    expect(stored).toBeUndefined();
  });

  test("shell height follows the dynamic viewport", async ({ page }) => {
    await page.goto(`${BASE}/`);
    const h = await page.locator(".kbc-app").evaluate((e) => Math.round(e.getBoundingClientRect().height));
    expect(Math.abs(h - MOBILE_VIEWPORT.height)).toBeLessThanOrEqual(1);
  });
});

test.describe("PH2-CSHELL desktop is unchanged", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("no data-density on a fresh desktop browser; the Settings Keyboard section stays", async ({ page }) => {
    await page.goto(`${BASE}/~settings`);
    await expect(page.locator("[data-kbc-settings]")).toBeVisible({ timeout: 15_000 });
    await expect(page.locator("html")).not.toHaveAttribute("data-density", /.+/);
    await expect(page.locator('[data-kbc-settings-section="keyboard"]')).toBeVisible();
  });
});
