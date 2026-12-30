import { test, expect, devices, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";
import { enterReadMode } from "./fixtures/phone-more";

// PHONEMIN2 - phone terminal minors, Android Chrome emulation only (every read synthetic; the fake
// terminal and openTerm are copied from spa-terminal-phone-direct.spec.ts, not imported):
//   (a) the Long message sheet wins its corner from the StatusPill: Send is what a tap at its centre hits;
//   (b) an attach inside the sheet leaves it open;
//   (c) Read -> Find steps through hits with a visible selection;
//   (d) a short landscape viewport keeps the sheet's head, Close and Send inside it;
//   (e) a dropped-then-restored socket forgets the typed line (the `/bg` guard has nothing stale).
// The soft keyboard cannot be emulated by Playwright: (d) shrinks the layout viewport to ~200 px, the
// closest honest stand-in (visualViewport offsets are not exercised here; the unit tests cover the maths).

type Stats = {
  inputs: string[];
  drive: { op: string; json: Record<string, unknown> | null }[];
  dropNow: (code?: number) => void;
  sockets: number;
};

const VP = "[data-kb-term-viewport]";
const PROXY = "[data-kb-term-input]";
const id = (t: string) => `[data-testid="${t}"]`;

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

async function openPhone(page: Page, harness = "omp"): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 500, seedLines: 500, drive: true, viewer: "ws-e2eviewer01", harness })) as unknown as Stats;
  await page.goto(`${BASE}/sessions/${SID}`);
  // Collapsed below the 860 px breakpoint, open above it (a landscape phone): click only when closed.
  const sec = page.locator('[data-testid="session-sec-terminal"]');
  await expect(sec).toBeAttached({ timeout: 15_000 });
  if (!(await sec.evaluate((d) => (d as HTMLDetailsElement).open))) await sec.locator(":scope > summary").click();
  await expect(page.locator('[data-testid="kb-terminal-slot"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="kb-term-open"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return stats;
}

/**
 * The StatusPill only mounts on daemon news (an environment warning, in-flight requests...). Put the same
 * `.pill-container` element in the page so app.css places it exactly where the real one sits, bottom-right
 * above the sheet; the unit under test is the CSS that yields it to the Long sheet.
 */
async function showPill(page: Page): Promise<void> {
  await page.evaluate(() => {
    const el = document.createElement("div");
    el.className = "pill-container";
    el.setAttribute("data-e2e-pill", "");
    el.innerHTML = '<div class="pill"><span class="pill__text">3 in flight, synthetic status text</span></div>';
    document.body.appendChild(el);
  });
}

async function openLong(page: Page): Promise<void> {
  await page.locator(id("kb-drive-key-long")).tap();
  await expect(page.locator(id("kb-drive-long"))).toBeVisible();
}

/** elementFromPoint at the centre of `sel` lands on `sel` itself or a descendant. */
async function reachable(page: Page, sel: string): Promise<boolean> {
  return page.evaluate((s) => {
    const el = document.querySelector(s);
    if (!el) return false;
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    return hit !== null && (hit === el || el.contains(hit));
  }, sel);
}

// The `chromium` project runs this file (the pixel7 project only matches the PHONE_SPEC names), so the
// Pixel 7 emulation is applied here, the way spa-terminal-phonemin.spec.ts does it.
const { defaultBrowserType: _browser, ...PIXEL7 } = devices["Pixel 7"];
void _browser;

test.describe("PHONEMIN2 phone minors", () => {
  test.use({ ...PIXEL7, hasTouch: true, reducedMotion: "reduce" });

  test("(a) the StatusPill yields while the phone panel is open, so Enter, Send and the Read verbs are what a tap hits", async ({ page }) => {
    await openPhone(page);
    await showPill(page);
    const pill = page.locator("[data-e2e-pill]");
    // PHUI-TERM: it would sit on a pinned key or a top-right verb wherever it went, so it yields for the panel.
    await expect(pill).toBeHidden();
    expect(await reachable(page, id("kb-drive-key-Enter"))).toBe(true);
    await openLong(page);
    await expect(pill).toBeHidden();
    expect(await reachable(page, id("kb-drive-send"))).toBe(true);
    await page.locator(id("kb-drive-long-close")).tap();
    await expect(page.locator(id("kb-drive-long"))).toHaveCount(0);
    await expect(pill).toBeHidden();
  });

  test("(b) an attach inside the sheet leaves it open and pastes the path; Send then closes it", async ({ page }) => {
    const stats = await openPhone(page);
    await openLong(page);
    const png = Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
      "base64",
    );
    await page.locator(`${id("kb-drive-long")} ${id("kb-drive-file")}`).setInputFiles({ name: "p.png", mimeType: "image/png", buffer: png });
    await expect.poll(() => stats.drive.map((c) => c.op)).toEqual(["files", "paste"]);
    await expect(page.locator(id("kb-drive-long"))).toBeVisible();
    await page.locator(`${id("kb-drive-long")} ${id("kb-drive-input")}`).fill("and the text");
    await expect(page.locator(id("kb-drive-send"))).toBeEnabled();
    await page.locator(id("kb-drive-send")).tap();
    await expect.poll(() => stats.drive.filter((c) => c.op === "paste").length).toBe(2);
    await expect(page.locator(id("kb-drive-long"))).toHaveCount(0);
  });

  test("(c) Read -> Find steps through the hits with a visible selection", async ({ page }) => {
    await openPhone(page);
    await enterReadMode(page);
    await expect(page.locator(id("kb-term-read"))).toBeVisible();
    await page.locator(id("kb-term-read-find")).tap();
    await expect(page.locator(id("kb-term-read-findbar"))).toBeVisible();
    for (const t of ["kb-term-read-find", "kb-term-read-find-prev", "kb-term-read-find-next", "kb-term-read-find-close"]) {
      const box = (await page.locator(id(t)).boundingBox())!;
      expect(box.height, t).toBeGreaterThanOrEqual(43.5);
    }
    await page.locator(id("kb-term-read-find-input")).fill("L00001");
    const note = page.locator(id("kb-term-read-find-note"));
    await expect(note).toHaveText(/^\d+ matches$/);
    const n = Number.parseInt((await note.textContent())!, 10);
    expect(n).toBeGreaterThanOrEqual(3);
    await page.locator(id("kb-term-read-find-next")).tap();
    await expect(page.locator(id("kb-term-read-find-note"))).toHaveText(`1/${n}`);
    const first = await page.evaluate(() => window.getSelection()?.toString());
    expect(first).toBe("L00001");
    // the match is inside the scroller's visible box
    const inView = await page.evaluate(() => {
      const r = window.getSelection()!.getRangeAt(0).getBoundingClientRect();
      const s = document.querySelector("[data-kb-term-read-scroll]")!.getBoundingClientRect();
      return r.top >= s.top - 1 && r.bottom <= s.bottom + 1;
    });
    expect(inView).toBe(true);
    await page.locator(id("kb-term-read-find-next")).tap();
    await expect(page.locator(id("kb-term-read-find-note"))).toHaveText(`2/${n}`);
    await page.locator(id("kb-term-read-find-prev")).tap();
    await page.locator(id("kb-term-read-find-prev")).tap();
    await expect(page.locator(id("kb-term-read-find-note"))).toHaveText(`${n}/${n}`);
    await page.locator(id("kb-term-read-find-close")).tap();
    await expect(page.locator(id("kb-term-read-findbar"))).toHaveCount(0);
    expect(await page.evaluate(() => window.getSelection()?.toString())).toBe("");
  });

  test("(e) a dropped and restored socket forgets the typed line: Enter after '/bg' needs no confirm", async ({ page }) => {
    const stats = await openPhone(page, "claude");
    const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
    await expect(page.locator(PROXY)).toBeFocused();
    await page.keyboard.insertText("/bg");
    await expect.poll(() => typed(stats)).toBe("/bg");
    const sockets = stats.sockets;
    stats.dropNow(1001);
    await expect.poll(() => stats.sockets, { timeout: 30_000 }).toBeGreaterThan(sockets);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.touchscreen.tap(vis.x + 60, vis.y + 60);
    await expect(page.locator(PROXY)).toBeFocused();
    const before = stats.inputs.length;
    await page.keyboard.press("Enter");
    // The old line "/bg" would open the claude confirm and send nothing; a forgotten line sends the CR.
    await expect.poll(() => stats.inputs.slice(before).map((f) => JSON.parse(f) as { t: string; data?: string }).some((m) => m.t === "input" && m.data === "\r")).toBe(true);
    await expect(page.locator(".confirm__go")).toHaveCount(0);
  });
});

test.describe("PHONEMIN2 landscape sheet", () => {
  test.use({ ...PIXEL7, hasTouch: true, viewport: { width: 915, height: 412 }, screen: { width: 915, height: 412 }, reducedMotion: "reduce" });

  test("(d) a ~200 px landscape viewport keeps the sheet's head, Close and Send inside it", async ({ page }) => {
    await openPhone(page);
    await page.setViewportSize({ width: 915, height: 200 });
    await openLong(page);
    const boxes = await page.evaluate(() => {
      const r = (s: string) => document.querySelector(s)!.getBoundingClientRect().toJSON() as { top: number; bottom: number };
      return {
        sheet: r('[data-testid="kb-drive-long"]'),
        anchor: r('.kb-drive__long-host'),
        close: r('[data-testid="kb-drive-long-close"]'),
        send: r('[data-testid="kb-drive-send"]'),
        vvTop: window.visualViewport?.offsetTop ?? 0,
        vvH: window.visualViewport?.height ?? window.innerHeight,
      };
    });
    expect(boxes.sheet.top).toBeGreaterThanOrEqual(boxes.vvTop - 1);
    expect(boxes.sheet.bottom).toBeLessThanOrEqual(boxes.anchor.top + 1);
    for (const b of [boxes.close, boxes.send]) {
      expect(b.top).toBeGreaterThanOrEqual(boxes.vvTop - 1);
      expect(b.bottom).toBeLessThanOrEqual(boxes.vvTop + boxes.vvH + 1);
    }
    expect(await reachable(page, id("kb-drive-long-close"))).toBe(true);
    expect(await reachable(page, id("kb-drive-send"))).toBe(true);
    await page.locator(id("kb-drive-long-close")).tap();
    await expect(page.locator(id("kb-drive-long"))).toHaveCount(0);
  });
});
