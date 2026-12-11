import { expect, test, type Page } from "@playwright/test";
import { CALLER_FILE, KNOWN_FILE, KNOWN_SYMBOL, LOCAL_TARGET_FN, RESOLVER_FILE } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { SIZES, noHorizontalOverflow, sweepTargets, type Size } from "./phone2-probe";

// PH2CREADB (PHUI2 CREAD-B) - the phone tree drawer, the Tree options sheet, peek, the structure and mnemonic
// popups, bookmarks, working-set chips, the annotation gutter tap and the sticky-context offset. Touch viewport
// at the three phone sizes. Selector-only against the existing specs: no hook is renamed.

test.use({ hasTouch: true, isMobile: true, viewport: SIZES[0] });

const FILE = `/r/${REPO_NAME}/${KNOWN_FILE}`;
const SHEET = "[data-kbc-tree-options-sheet] [data-kb-sheet]";
const log = (tag: string, sz: string, text: string): void => console.log(`PHUI2-PROBE ${tag} ${sz} ${text}`);

async function openDrawer(page: Page, size: Size): Promise<void> {
  await page.setViewportSize(size);
  await page.goto(`${BASE}/r/${REPO_NAME}`);
  await page.locator("[data-kbc-burger]").click();
  await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
  await expect(page.locator("[data-kbc-drawer] .kbc-tree__row").first()).toBeVisible({ timeout: 15_000 });
  await page.waitForTimeout(400);
}

async function openFile(page: Page, size: Size, path = FILE, ready = KNOWN_SYMBOL): Promise<void> {
  await page.setViewportSize(size);
  await page.goto(`${BASE}${path}`);
  await expect(page.locator(".kbc-codeview").first()).toContainText(ready, { timeout: 15_000 });
}

for (const size of SIZES) {
  const sz = `${size.width}x${size.height}`;

  test.describe(`files drawer at ${sz}`, () => {
    test("the head is one slim row and the tree head is the filter plus the options icon", async ({ page }) => {
      await openDrawer(page, size);
      const head = await page.locator(".kbc-drawer__head").boundingBox();
      expect(head?.height ?? 999, "drawer head").toBeLessThanOrEqual(44.5);
      const close = await page.locator("[data-kbc-drawer-close]").boundingBox();
      expect(close?.width ?? 0, "close cell w").toBeGreaterThanOrEqual(43.5);
      expect(close?.height ?? 0, "close cell h").toBeGreaterThanOrEqual(43.5);
      const th = await page.locator("[data-kbc-drawer] .kbc-tree__head").boundingBox();
      expect(th?.height ?? 999, "tree head").toBeLessThanOrEqual(44.5);
      await expect(page.locator("[data-kbc-drawer] .kbc-tree__head .kbc-tree__filter")).toHaveCount(1);
      await expect(page.locator('[data-kbc-drawer] input[aria-label="Filter files"]')).toHaveCount(1);
      const opt = await page.locator("[data-kbc-tree-options]").boundingBox();
      expect(opt?.width ?? 0, "options w").toBeGreaterThanOrEqual(43.5);
      expect(opt?.height ?? 0, "options h").toBeGreaterThanOrEqual(43.5);
      // The old inline view/overlay/presence controls moved into the sheet.
      await expect(page.locator("[data-kbc-drawer] .kbc-tree__head [data-kbc-tree-view-btn]")).toHaveCount(0);
      await expect(page.locator("[data-kbc-drawer] .kbc-tree__head [data-kbc-presence-toggle]")).toHaveCount(0);
      expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(0);
    });

    test("rows are 44 px with an equal stride and never overlap", async ({ page }) => {
      await openDrawer(page, size);
      const m = await page.evaluate(() => {
        const rects = [...document.querySelectorAll<HTMLElement>("[data-kbc-drawer] .kbc-tree__row")].slice(0, 30).map((e) => e.getBoundingClientRect());
        const strides = rects.slice(1).map((r, i) => Math.round((r.top - rects[i].top) * 10) / 10);
        const hs = rects.map((r) => Math.round(r.height * 10) / 10);
        let overlaps = 0;
        for (let i = 1; i < rects.length; i++) if (rects[i - 1].bottom - rects[i].top > 0.5) overlaps++;
        return { n: rects.length, overlaps, minH: Math.min(...hs), maxH: Math.max(...hs), minS: Math.min(...strides), maxS: Math.max(...strides) };
      });
      log("tree-rows", sz, JSON.stringify(m));
      expect(m.n).toBeGreaterThan(1);
      expect(m.overlaps).toBe(0);
      expect(m.minH).toBeGreaterThanOrEqual(43.5);
      expect(m.maxH).toBeLessThanOrEqual(44.5);
      expect(m.minS).toBeGreaterThanOrEqual(43.5);
      expect(m.maxS).toBeLessThanOrEqual(44.5);
    });

    test("a presence label is painted as text beside the shape", async ({ page }) => {
      await openDrawer(page, size);
      const r = await page.evaluate(() => {
        const host = document.querySelector("[data-kbc-drawer] .kbc-tree__row");
        if (!host) return null;
        const wrap = document.createElement("span");
        wrap.innerHTML = '<span class="kbc-tree__presence" aria-hidden="true"></span><span class="kbc-sr-only" data-kbc-presence-label>Edited by an agent</span>';
        host.appendChild(wrap);
        const label = wrap.querySelector<HTMLElement>("[data-kbc-presence-label]")!;
        const b = label.getBoundingClientRect();
        return { w: b.width, h: b.height, pos: getComputedStyle(label).position };
      });
      expect(r, "a tree row exists").not.toBeNull();
      expect(r!.pos).toBe("static");
      expect(r!.w).toBeGreaterThan(8);
      expect(r!.h).toBeGreaterThan(8);
    });

    test("the options sheet holds views, overlays, presence, mode and lanes; each control works", async ({ page }) => {
      await openDrawer(page, size);
      const tree = page.locator("[data-kbc-drawer] [data-kbc-tree]");
      await page.locator("[data-kbc-tree-options]").click();
      await expect(page.locator(SHEET)).toBeVisible();

      // views
      const views = page.locator(`${SHEET} [data-kbc-tree-view-btn]`);
      expect(await views.count()).toBeGreaterThanOrEqual(1);
      await expect(views.first()).toHaveAttribute("aria-pressed", "true");
      if ((await views.count()) > 1) {
        const second = views.nth(1);
        const name = (await second.getAttribute("data-kbc-tree-view-btn")) as string;
        await second.click();
        await expect(tree).toHaveAttribute("data-kbc-tree-view", name);
      }

      // attention overlay
      const attBefore = await tree.getAttribute("data-kbc-attention-overlay");
      await page.locator(`${SHEET} [data-kbc-attention-toggle]`).click();
      await expect(tree).not.toHaveAttribute("data-kbc-attention-overlay", attBefore as string);

      // presence
      const presBefore = await tree.getAttribute("data-kbc-presence-overlay");
      await page.locator(`${SHEET} [data-kbc-presence-toggle]`).click();
      await expect(tree).not.toHaveAttribute("data-kbc-presence-overlay", presBefore as string);

      // mode and lanes
      const modeBefore = await tree.getAttribute("data-kbc-tree-mode");
      await page.locator(`${SHEET} [data-kbc-tree-mode-btn]`).click();
      await expect(tree).not.toHaveAttribute("data-kbc-tree-mode", modeBefore as string);
      const lanesBefore = await page.locator(`${SHEET} [data-kbc-tree-lanes]`).getAttribute("data-kbc-tree-lanes");
      await page.locator(`${SHEET} [data-kbc-tree-lanes]`).click();
      await expect(page.locator(`${SHEET} [data-kbc-tree-lanes]`)).not.toHaveAttribute("data-kbc-tree-lanes", lanesBefore as string);

      const small = await sweepTargets(page, "[data-kbc-tree-options-sheet]");
      log("sweep options-sheet", sz, `${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);

      // Esc closes the sheet and leaves the drawer open.
      await page.keyboard.press("Escape");
      await expect(page.locator(SHEET)).toHaveCount(0);
      await expect(page.locator("[data-kbc-drawer]")).toBeVisible();
      const smallDrawer = await sweepTargets(page, "[data-kbc-drawer]");
      log("sweep drawer", sz, `${smallDrawer.length} boxes under 44: ${smallDrawer.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    });
  });

  test.describe(`reader surfaces at ${sz}`, () => {
    test("peek opens docked inside the viewport and closes from a 44 px cell", async ({ page }) => {
      await openFile(page, size, `/r/${REPO_NAME}/${RESOLVER_FILE}`, LOCAL_TARGET_FN);
      await page.locator(".kbc-codeview").getByText(LOCAL_TARGET_FN, { exact: true }).last().click();
      await page.keyboard.press("K");
      const panel = page.locator("[data-kbc-peek]");
      await expect(panel).toBeVisible({ timeout: 10_000 });
      await expect(panel).toHaveClass(/kbc-peek--dock/);
      const box = await panel.boundingBox();
      expect(box).not.toBeNull();
      expect(box!.x).toBeGreaterThanOrEqual(-0.5);
      expect(box!.y).toBeGreaterThanOrEqual(-0.5);
      expect(box!.x + box!.width).toBeLessThanOrEqual(size.width + 0.5);
      expect(box!.y + box!.height).toBeLessThanOrEqual(size.height + 0.5);
      const close = await panel.locator(".kbc-peek__close").boundingBox();
      expect(close?.width ?? 0).toBeGreaterThanOrEqual(43.5);
      expect(close?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      const small = await sweepTargets(page, "[data-kbc-peek]");
      log("sweep peek", sz, `${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
      await panel.locator(".kbc-peek__close").click();
      await expect(panel).toHaveCount(0);
    });

    test("the structure popup is at most 70dvh with 44 px rows", async ({ page }) => {
      await openFile(page, size);
      await page.locator(".kbc-codeview .cm-line").first().click();
      await page.keyboard.press("g");
      await page.keyboard.press("O");
      const popup = page.locator("[data-kbc-structure-popup] .kbc-structure-popup");
      await expect(popup).toBeVisible();
      await expect(page.locator("[data-kbc-structure-row]").first()).toBeVisible();
      const box = await popup.boundingBox();
      expect(box!.height).toBeLessThanOrEqual(size.height * 0.7 + 1);
      const rowBox = await page.locator(".kbc-structure-popup__row-btn").first().boundingBox();
      expect(rowBox?.height ?? 0).toBeGreaterThanOrEqual(43.5);
      const small = await sweepTargets(page, "[data-kbc-structure-popup]");
      log("sweep structure-popup", sz, `${small.length} boxes under 44: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    });

    test("bookmark actions are named 44 px icons and delete asks to confirm", async ({ page }) => {
      await openFile(page, size);
      await page.locator(".kbc-codeview .cm-line").first().click();
      // `gm` toggles, and the daemon keeps the bookmark between sizes: press again if the first press removed it.
      await page.keyboard.press("g");
      await page.keyboard.press("m");
      await expect(page.locator(".kbc-toast--ok").filter({ hasText: /bookmark (added|removed)/i }).first()).toBeVisible({ timeout: 5_000 });
      if ((await page.locator(".kbc-toast--ok").filter({ hasText: /bookmark removed/i }).count()) > 0) {
        await page.waitForTimeout(500);
        await page.keyboard.press("g");
        await page.keyboard.press("m");
      }
      await page.locator("[data-kbc-inspector-toggle]").click();
      await page.locator('#kbc-reader-sheet [data-kbc-itab="notes"]').click();
      const row = page.locator("[data-kbc-bookmark-row]").first();
      await expect(row).toBeVisible({ timeout: 10_000 });
      for (const [sel, name] of [
        ["[data-kbc-bookmark-edit-note]", "Edit note"],
        ["[data-kbc-bookmark-edit-mnemonic]", "Set mnemonic"],
        ["[data-kbc-bookmark-delete]", "Delete bookmark"],
      ] as const) {
        const b = row.locator(sel);
        await expect(b).toHaveAttribute("aria-label", name);
        const bb = await b.boundingBox();
        expect(bb?.width ?? 0, `${name} w`).toBeGreaterThanOrEqual(43.5);
        expect(bb?.height ?? 0, `${name} h`).toBeGreaterThanOrEqual(43.5);
      }
      await row.locator("[data-kbc-bookmark-delete]").click();
      await expect(page.locator(".confirm")).toBeVisible();
      await page.locator(".confirm__cancel").click();
      await expect(row).toBeVisible();
    });

    test("working-set pin and remove show without hover and are 44 px", async ({ page }) => {
      await openFile(page, size);
      await page.goto(`${BASE}/r/${REPO_NAME}/${CALLER_FILE}`);
      await expect(page.locator(".kbc-codeview").first()).toBeVisible({ timeout: 15_000 });
      await expect(page.locator("[data-kbc-ws-chip]")).toHaveCount(2);
      for (const sel of ["[data-kbc-ws-pin]", "[data-kbc-ws-remove]"]) {
        const b = page.locator(sel).first();
        await expect(b).toBeVisible();
        const bb = await b.boundingBox();
        expect(bb?.width ?? 0, `${sel} w`).toBeGreaterThanOrEqual(43.5);
        expect(bb?.height ?? 0, `${sel} h`).toBeGreaterThanOrEqual(43.5);
      }
    });

    test("the annotation gutter cell is a 44 px wide tap target that opens the composer", async ({ page }) => {
      await openFile(page, size);
      const cell = page.locator(".cm-gutter.kbc-annot-gutter .cm-gutterElement").nth(1);
      await expect(cell).toBeVisible();
      const bb = await cell.boundingBox();
      expect(bb?.width ?? 0).toBeGreaterThanOrEqual(43.5);
      // Aim at the second CODE line by its own box, not a gutter child index: the gutter may carry a leading
      // spacer element, which would make "the second cell" the first line.
      const lineTwo = await page.locator(".kbc-codeview .cm-line").nth(1).boundingBox();
      expect(lineTwo, "the second code line is laid out").not.toBeNull();
      const tapX = bb!.x + bb!.width / 2;
      const tapY = lineTwo!.y + lineTwo!.height / 2;
      // Record what the page sees so a miss names its cause (the hit element, and which events arrived).
      await page.evaluate(([x, y]) => {
        const w = window as unknown as { __tapLog: string[] };
        w.__tapLog = [];
        const hit = document.elementFromPoint(x, y);
        w.__tapLog.push(`hit ${hit?.tagName}.${hit?.className} text=${(hit?.textContent ?? "").slice(0, 12)}`);
        for (const t of ["touchstart", "touchend", "mousedown", "click"]) {
          document.addEventListener(t, (e) => {
            const el = e.target as HTMLElement;
            w.__tapLog.push(`${t} ${el.tagName}.${el.className}`);
          }, true);
        }
      }, [tapX, tapY]);
      await page.touchscreen.tap(tapX, tapY);
      await page.waitForTimeout(300);
      const tapLog = await page.evaluate(() => (window as unknown as { __tapLog: string[] }).__tapLog.join(" | "));
      const lineInput = page.locator("[data-kbc-annot-line-input]");
      const lineNow = (await lineInput.count()) > 0 ? await lineInput.inputValue({ timeout: 2000 }) : "(composer not mounted)";
      expect(lineNow, `tap log: ${tapLog}`).toBe("2");
      // The tap reaches the reader's handler, which selects line 2 and the annotations tab in the rail; the
      // phone rail is a sheet that the tools toggle opens (the reader owns that), so open it and read the composer.
      await page.locator("[data-kbc-inspector-toggle]").click();
      await expect(page.locator("[data-kbc-annot-body-input]")).toBeVisible({ timeout: 10_000 });
      await expect(page.locator("[data-kbc-annot-line-input]")).toHaveValue("2");
    });

    test("the sticky stack starts at the real gutter edge", async ({ page }) => {
      await openFile(page, size, `${FILE}?line=2`);
      const sticky = page.locator("[data-kbc-sticky-context]");
      const shown = await sticky.waitFor({ state: "visible", timeout: 4_000 }).then(() => true, () => false);
      if (!shown) {
        log("sticky", sz, "no sticky stack for this fixture position");
        return;
      }
      const m = await page.evaluate(() => {
        const s = document.querySelector<HTMLElement>("[data-kbc-sticky-context]")!;
        const g = document.querySelector<HTMLElement>(".kbc-codeview .cm-gutters")!;
        const rows = [...s.querySelectorAll<HTMLElement>("[data-kbc-sticky-row]")].map((r) => r.getBoundingClientRect().height);
        return { gutterW: g.getBoundingClientRect().width, left: s.getBoundingClientRect().left - s.parentElement!.getBoundingClientRect().left, minRow: Math.min(...rows) };
      });
      log("sticky", sz, JSON.stringify(m));
      expect(Math.abs(m.left - m.gutterW)).toBeLessThanOrEqual(1.5);
      expect(m.minRow).toBeGreaterThanOrEqual(43.5);
    });
  });
}
