import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { MORE_ROW, MORE_SHEET, closeMore, openMore } from "./fixtures/phone-more";

// PHUI-TERM - the phone panel's chrome as the operator meets it: hit targets, the pinned keys, the
// icon names, and the More sheet over a live soft keyboard. CHROMIUM only (this name does not match
// PHONE_SPEC, so it runs on the default chromium project with its own touch emulation, like the layout
// probe). The soft keyboard is modelled with CDP, never a real IME (the CVTYPE model): UNVERIFIED on
// real Android keyboards.

const SIZES = [
  { width: 390, height: 760 },
  { width: 360, height: 640 },
  { width: 412, height: 915 },
];
const WATCH = ".kb-term-phone__watch";
const PROXY = "[data-kb-term-input]";
const id = (t: string) => `[data-testid="${t}"]`;

type Stats = { drive: Array<{ op: string }>; setBlocked(on: boolean, tool?: string): void };

async function openTerm(page: Page, size: { width: number; height: number }, o: { direct: boolean }): Promise<Stats> {
  await page.setViewportSize(size);
  await installCloseWatcherStub(page);
  await page.addInitScript((v) => window.localStorage.setItem("kb.term.phoneDirect", v), o.direct ? "1" : "0");
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 300, harness: "claude", drive: true, viewer: "ws-e2eviewer01" })) as Stats;
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  // The StatusPill is a fixed bottom-right overlay that comes and goes with daemon state (its own spec pins how it
  // yields): keep it out of the hit-test sweep, which is about this panel's own boxes.
  await page.addStyleTag({ content: ".pill-container { display: none !important; }" });
  await page.waitForTimeout(400);
  return stats;
}

/** The soft keyboard, modelled: layout and visual viewport shrink to `height`, the screen keeps its size. */
async function keyboard(page: Page, size: { width: number; height: number }, height: number): Promise<void> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: size.width,
    height,
    deviceScaleFactor: 1,
    mobile: true,
    screenWidth: size.width,
    screenHeight: size.height,
  });
  await expect.poll(() => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0))).toBe(height);
  await page.waitForTimeout(300);
}

const vvh = (page: Page): Promise<number> => page.evaluate(() => Math.round(window.visualViewport?.height ?? 0));

test.describe.configure({ mode: "serial" });

for (const size of SIZES) {
  const sz = `${size.width}x${size.height}`;

  test.describe(`PHUI-TERM phone chrome ${sz}`, () => {
    test.use({ hasTouch: true, isMobile: true, viewport: size, reducedMotion: "reduce" });

    test("every control hits itself at its four corners (inset past the radius) and its centre; the handle strip covers no title button", async ({ page }) => {
      await openTerm(page, size, { direct: false });
      await expect(page.locator(".kb-drive__replies")).toBeVisible();
      const bad = await page.evaluate(() => {
        const out: string[] = [];
        const roots = [document.querySelector(".kb-term-phone__bar"), document.querySelector(".kb-drive")];
        for (const root of roots) {
          if (!root) continue;
          const scroller = root.querySelector<HTMLElement>('[data-testid="kb-drive-keys"]');
          const sr = scroller?.getBoundingClientRect();
          for (const el of root.querySelectorAll<HTMLElement>('button, [role="button"], a[href], textarea')) {
            const cs = getComputedStyle(el);
            if (cs.visibility === "hidden" || cs.display === "none") continue;
            const r = el.getBoundingClientRect();
            if (r.width < 8 || r.height < 8) continue;
            // A key scrolled out of the visible part of the key row is not under the finger; neither is a quick
            // reply that scrolled past the screen's edge.
            if (sr && scroller!.contains(el) && (r.left < sr.left - 0.5 || r.right > sr.right + 0.5)) continue;
            if (r.right > window.innerWidth + 0.5 || r.left < -0.5) continue;
            // Hit testing follows the border radius: sample inside the corner arcs (a pill's is half its height).
            const inset = Math.max(2, Math.min(r.width, r.height) * 0.3);
            const pts: Array<[number, number]> = [
              [r.left + inset, r.top + inset],
              [r.right - inset, r.top + inset],
              [r.left + inset, r.bottom - inset],
              [r.right - inset, r.bottom - inset],
              [r.left + r.width / 2, r.top + r.height / 2],
            ];
            for (const [x, y] of pts) {
              const hit = document.elementFromPoint(x, y);
              if (!hit || !(hit === el || el.contains(hit))) {
                out.push(`${el.getAttribute("data-testid") ?? el.className} at ${Math.round(x)},${Math.round(y)} hit ${hit ? (hit as HTMLElement).getAttribute("data-testid") ?? (hit as HTMLElement).className : "nothing"}`);
              }
            }
          }
        }
        return out;
      });
      expect(bad, "controls whose box is covered by something else").toEqual([]);

      const zone = await page.evaluate(() => {
        const h = document.querySelector(".kb-sheet__handle")!.getBoundingClientRect();
        return [...document.querySelectorAll(".kb-term-phone__bar button, .kb-term-phone__bar [role='button']")]
          .filter((b) => {
            const r = b.getBoundingClientRect();
            return r.left < h.right && h.left < r.right && r.top < h.bottom && h.top < r.bottom;
          })
          .map((b) => (b as HTMLElement).dataset.testid ?? b.className);
      });
      expect(zone, "the 12 px handle strip must not overlap a title-bar control").toEqual([]);
    });

    for (const direct of [false, true]) {
      test(`${direct ? "direct typing" : "composer"}: Type directly, Esc, Ctrl-C and Enter are whole${direct ? ", and Attach and Paste" : " and at least three arrows show"}`, async ({ page }) => {
        await openTerm(page, size, { direct });
        const m = await page.evaluate((extra) => {
          const rect = (s: string) => document.querySelector(s)!.getBoundingClientRect().toJSON() as { left: number; right: number; top: number; bottom: number; width: number };
          const bar = rect('[data-testid="kb-drive-keybar"]');
          const scroller = rect('[data-testid="kb-drive-keys"]');
          const inside = (r: { left: number; right: number }, c: { left: number; right: number }) => r.left >= c.left - 0.5 && r.right <= c.right + 0.5;
          const pinned = ["kb-drive-direct-toggle", ...extra, "kb-drive-key-Enter"].map((t) => ({ t, ok: inside(rect(`[data-testid="${t}"]`), bar), w: rect(`[data-testid="${t}"]`).width }));
          const mid = ["kb-drive-key-Esc", "kb-drive-key-C-c"].map((t) => ({ t, ok: inside(rect(`[data-testid="${t}"]`), scroller), w: rect(`[data-testid="${t}"]`).width }));
          const arrows = ["Left", "Down", "Up", "Right"].filter((n) => inside(rect(`[data-testid="kb-drive-key-${n}"]`), scroller));
          return { pinned, mid, arrows, toggleLeft: rect('[data-testid="kb-drive-direct-toggle"]').left - bar.left, enterRight: bar.right - rect('[data-testid="kb-drive-key-Enter"]').right };
        }, direct ? ["kb-drive-key-attach", "kb-drive-key-paste"] : []);
        for (const k of [...m.pinned, ...m.mid]) {
          expect(k.ok, `${k.t} is fully visible: ${JSON.stringify(m)}`).toBe(true);
          expect(k.w, `${k.t} is 44 wide`).toBeGreaterThanOrEqual(43.5);
        }
        // With direct typing the composer's paperclip and paste stand in this row: the arrows are a swipe away.
        if (!direct) expect(m.arrows.length, `arrows visible: ${m.arrows.join(",")}`).toBeGreaterThanOrEqual(3);
        // Pinned at the two ends of the bar.
        expect(m.toggleLeft).toBeLessThanOrEqual(2);
        expect(m.enterRight).toBeLessThanOrEqual(2);
      });
    }

    if (size.width === 360) {
      test("direct typing at 320 px: Esc and Ctrl-C still show without a swipe", async ({ page }) => {
        await openTerm(page, { width: 320, height: 640 }, { direct: true });
        const out = await page.evaluate(() => {
          const c = document.querySelector('[data-testid="kb-drive-keys"]')!.getBoundingClientRect();
          return ["kb-drive-key-Esc", "kb-drive-key-C-c"].filter((t) => {
            const r = document.querySelector(`[data-testid="${t}"]`)!.getBoundingClientRect();
            return r.left < c.left - 0.5 || r.right > c.right + 0.5;
          });
        });
        expect(out, "keys that are cut").toEqual([]);
      });
    }

    test("every icon-only control has an aria-label and the same title; the title bar has no text button of its own", async ({ page }) => {
      await openTerm(page, size, { direct: true });
      const iconOnly = await page.evaluate(() =>
        [...document.querySelectorAll<HTMLElement>(".kb-term-phone__bar button, .kb-drive button")]
          .filter((b) => (b.textContent ?? "").trim() === "" && !b.hasAttribute("hidden") && getComputedStyle(b).display !== "none")
          .map((b) => ({ id: b.dataset.testid ?? b.className, label: b.getAttribute("aria-label"), title: b.getAttribute("title") })),
      );
      expect(iconOnly.length).toBeGreaterThanOrEqual(8);
      for (const c of iconOnly) {
        expect(c.label, `${c.id} has an aria-label`).toBeTruthy();
        expect(c.title, `${c.id} has a title equal to its label`).toBe(c.label);
      }
      const texts = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>(".kb-term-phone__ib")].map((b) => (b.textContent ?? "").trim()));
      expect(texts).toEqual(texts.map(() => ""));
      // A bound Claude session: the reading slot is Conversation, and Read mode is a More row instead.
      await expect(page.locator(id("kb-term-phone-conv-btn"))).toHaveAttribute("aria-label", "Conversation");
      await expect(page.locator(id("kb-term-phone-conv-btn"))).toHaveAttribute("aria-pressed", "false");
      await expect(page.locator(id("kb-term-phone-mode"))).toHaveCount(0);
      // Never a fifth button in the bar (the switcher, where the page has one, is the fourth).
      expect(await page.locator(".kb-term-phone__bar button").count()).toBeLessThanOrEqual(4);
      await expect(page.locator(id("kb-term-close"))).toHaveAttribute("aria-label", "Hide panel");
    });

    test("a long press on an icon-only control shows its name", async ({ page }) => {
      await openTerm(page, size, { direct: false });
      const b = (await page.locator(id("kb-term-phone-conv-btn")).boundingBox())!;
      const cdp = await page.context().newCDPSession(page);
      const pt = [{ x: Math.round(b.x + b.width / 2), y: Math.round(b.y + b.height / 2) }];
      await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: pt });
      await page.waitForTimeout(700);
      await expect(page.locator(".kb-longlabel")).toHaveText("Conversation");
      await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    });

    test("More over a live keyboard: the proxy keeps focus, the viewport and the pane do not move, every verb is a row", async ({ page }) => {
      const kills: string[] = [];
      await page.route("**/api/terms/*/kill", (route) => {
        kills.push(route.request().url());
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ exit_code: null }) });
      });
      const stats = await openTerm(page, size, { direct: true });
      const w = (await page.locator(WATCH).boundingBox())!;
      await page.touchscreen.tap(Math.round(w.x + 40), Math.round(w.y + 40));
      await expect(page.locator(PROXY)).toBeFocused();
      await keyboard(page, size, 480);
      const before = { vvh: await vvh(page), watch: await page.locator(WATCH).boundingBox() };
      await page.locator(id("kb-term-phone-more")).tap();
      await expect(page.locator(MORE_SHEET)).toBeVisible();
      await expect(page.locator(PROXY), "the soft keyboard stays up").toBeFocused();
      expect(await vvh(page)).toBe(before.vvh);
      expect(await page.locator(WATCH).boundingBox()).toEqual(before.watch);
      // The sheet is at most 75% of the visual viewport and its rows are 48 px.
      const sheet = (await page.locator(MORE_SHEET).boundingBox())!;
      expect(sheet.height).toBeLessThanOrEqual(before.vvh * 0.75 + 1);
      const rowH = (await page.locator(MORE_ROW.fit).boundingBox())!.height;
      expect(rowH).toBeGreaterThanOrEqual(47.5);
      // Fit / Release are rows; the sheet's live region is quiet unless the grid is cropped.
      await expect(page.locator(MORE_ROW.fit)).toBeVisible();
      // The font stepper keeps the sheet open across taps.
      const font0 = Number(await page.locator("[data-kb-term-viewport]").getAttribute("data-kb-term-font"));
      await page.locator(MORE_ROW.fontUp).tap();
      await page.locator(MORE_ROW.fontUp).tap();
      await expect.poll(async () => Number(await page.locator("[data-kb-term-viewport]").getAttribute("data-kb-term-font"))).toBeGreaterThan(font0);
      await expect(page.locator(MORE_SHEET)).toBeVisible();
      await expect(page.locator(PROXY)).toBeFocused();
      // Icon guide: a sheet of names; Back returns to the menu.
      await page.locator(MORE_ROW.guide).tap();
      await expect(page.locator(id("kb-term-icon-guide"))).toContainText("Hide panel");
      await page.locator(id("kb-term-icon-guide-back")).tap();
      // End asks first; Cancel sends nothing.
      await page.locator(MORE_ROW.end).tap();
      await expect(page.locator(".confirm__go")).toBeVisible();
      await page.locator(".confirm__cancel").click();
      await page.waitForTimeout(300);
      expect(kills).toEqual([]);
      await expect(page.locator(MORE_SHEET)).toHaveCount(0);
      // Commands: the same sheet a held / opens; the proxy still has the keyboard.
      await openMore(page);
      await page.locator(MORE_ROW.commands).tap();
      await expect(page.locator(id("kb-drive-cmdsheet"))).toBeVisible();
      expect(stats.drive.map((c) => c.op)).toEqual([]);
      await closeMore(page);
    });

    test("closing More hands the keyboard back to the proxy; the scrim and the More button both close it (Esc stays the terminal's)", async ({ page }) => {
      await openTerm(page, size, { direct: true });
      const w = (await page.locator(WATCH).boundingBox())!;
      await page.touchscreen.tap(Math.round(w.x + 40), Math.round(w.y + 40));
      await expect(page.locator(PROXY)).toBeFocused();
      await openMore(page);
      await closeMore(page);
      await expect(page.locator(PROXY)).toBeFocused();
      await openMore(page);
      // With the proxy focused an Escape belongs to the terminal: it does not close the sheet.
      await page.keyboard.press("Escape");
      await expect(page.locator(MORE_SHEET)).toBeVisible();
      await closeMore(page);
    });
  });
}

test.describe("PHUI-TERM phone chrome 844x390, keyboard up", () => {
  const size = { width: 844, height: 390 };
  test.use({ hasTouch: true, isMobile: true, viewport: size, screen: size, reducedMotion: "reduce" });

  // The needs-you strip, the terminal and the answer row are all out of sight here: the state mark in the title
  // bar is the one thing left that says that the agent asks.
  test("blocked, Commands open: the title bar's state mark and the sheet's Close are both under the finger", async ({ page }) => {
    const stats = await openTerm(page, size, { direct: true });
    stats.setBlocked(true, "Bash");
    const mark = page.locator(id("kb-term-state"));
    await expect(mark.locator(".kb-statemark--needs")).toBeVisible({ timeout: 25_000 });
    // The middle: the needs-you strip lies over the terminal's top edge.
    const w = (await page.locator(WATCH).boundingBox())!;
    await page.touchscreen.tap(Math.round(w.x + w.width / 2), Math.round(w.y + w.height / 2));
    await expect(page.locator(PROXY)).toBeFocused();
    await openMore(page);
    await page.locator(MORE_ROW.commands).tap();
    await expect(page.locator(id("kb-drive-cmdsheet"))).toBeVisible();
    await expect(page.locator(PROXY)).toBeFocused();
    await keyboard(page, size, 180);
    await expect(page.locator(id("term-sheet"))).toHaveAttribute("data-kb-keyboard", "");
    for (const t of ["kb-term-state", "kb-drive-cmdsheet-close"]) {
      const at = await page.locator(id(t)).evaluate((el) => {
        const r = el.getBoundingClientRect();
        const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
        return hit !== null && el.contains(hit) ? "itself" : `${hit?.tagName}.${hit?.getAttribute("class")}`;
      });
      expect(at, `what is at the middle of ${t}`).toBe("itself");
    }
  });
});
