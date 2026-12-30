import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, announceCapture, beatSession, mockLiveView, type LiveView } from "./fixtures/conv-view-mock";
import { MORE_ROW, MORE_SHEET, closeMore, openMore } from "./fixtures/phone-more";
import { PHONE_CONV, PHONE_CONVERSATION, READER, READER_CLOSE, READER_FONT_KEY, READER_SCROLL, closeReader, openPhoneReader, turnsSettled } from "./fixtures/reader";
import { tabStops } from "./fixtures/tab-walk";

// READER on the phone (390x844, touch). What the other phone specs of the view do not pin:
//   slot     a terminal with a conversation to read has the Conversation icon in its title bar and Read
//            mode as a More row; any other terminal keeps Read mode in the bar and has no such row;
//   close    a permission question and the answer to it do not close the view, and the question shows
//            whole above the dock;
//   options  "Text size and copy" opens a row over the bar (Smaller, the size, Larger, Copy conversation,
//            X) with the desktop reader's key and limits, and no press takes the keyboard from the proxy;
//   notice   the needs-you strip is out of sight under the view and the More sheet, and back after them;
//   more     Tab goes round inside the More sheet;
//   panels   the More sheet's Panels row opens the panels over the view, and closing them leaves it;
//   answers  the answer buttons' labels read on their buttons in the default dark and light theme.
// Opening, the four ways out, sends, the keyboard and the lack of room are in spa-terminal-convview-cvphone,
// -phone2 and -type. The `/view` read is mocked with SYNTHETIC turns; the xterm, the sheet and the dock
// are real. CHROMIUM only (a real phone is the operator's by-hand pass).

interface Stats {
  inputs: string[];
  drive: Array<{ op: string; json: Record<string, unknown> | null }>;
  setBlocked(on: boolean, tool?: string): void;
}

const VP = "[data-kb-term-viewport]";
const PROXY = "[data-kb-term-input]";
const TURN = '[data-testid="convview-turn"]';
const READ_MODE = '[data-testid="kb-term-phone-mode"]';
const OPTIONS = '[data-testid="convview-options"]';
const OPTIONS_ROW = '[data-testid="convview-options-row"]';
const NEEDS = '[data-testid="needs-you"]';
const id = (t: string): string => `[data-testid="${t}"]`;

/** `blockedOn`: the session already waits for an answer about this tool when the page opens. */
async function openPhone(page: Page, harness: string, turns = 24, blockedOn?: string): Promise<{ stats: Stats; view: LiveView }> {
  await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness,
    tailText: BOX,
    drive: true,
    viewer: "ws-e2eviewer01",
  })) as unknown as Stats;
  if (blockedOn !== undefined) stats.setBlocked(true, blockedOn);
  const view = await mockLiveView(page, turns);
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(".kb-drive")).toBeVisible();
  return { stats, view };
}

/** The label's contrast on its own button, for every answer button: the page's computed colours, translucent ones painted over what is under them. */
const answerContrast = (page: Page): Promise<Array<{ id: string; ratio: number }>> =>
  page.locator(".kb-perm__answer").evaluateAll((buttons) => {
    const ctx = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const paint = (colour: string): number[] => {
      ctx.fillStyle = colour;
      ctx.fillRect(0, 0, 1, 1);
      return Array.from(ctx.getImageData(0, 0, 1, 1).data.slice(0, 3));
    };
    const luminance = (rgb: number[]): number => {
      const [r, g, b] = rgb.map((v) => v / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    return buttons.map((button) => {
      const grounds: string[] = [];
      for (let el: Element | null = button; el; el = el.parentElement) grounds.unshift(getComputedStyle(el).backgroundColor);
      let ground: number[] = [];
      for (const g of grounds) ground = paint(g);
      const ink = paint(getComputedStyle(button).color);
      const [hi, lo] = [luminance(ink), luminance(ground)].sort((a, b) => b - a);
      return { id: button.getAttribute("data-testid") ?? "", ratio: (hi + 0.05) / (lo + 0.05) };
    });
  });

test.describe("READER phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("slot: a Claude terminal has Conversation in the bar and Read mode as a More row; the Icon guide names it", async ({ page }) => {
    await openPhone(page, "claude");
    await expect(page.locator(PHONE_CONVERSATION)).toBeVisible();
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "false");
    await expect(page.locator(READ_MODE)).toHaveCount(0);
    // Never a fifth button in the bar (the switcher, where the page has one, is the fourth).
    expect(await page.locator(".kb-term-phone__bar button").count()).toBeLessThanOrEqual(4);
    const box = (await page.locator(PHONE_CONVERSATION).boundingBox())!;
    expect(box.width).toBeGreaterThanOrEqual(43.5);
    expect(box.height).toBeGreaterThanOrEqual(43.5);
    await openMore(page);
    await expect(page.locator(MORE_ROW.read)).toBeVisible();
    await page.locator(MORE_ROW.guide).tap();
    await expect(page.locator(id("kb-term-icon-guide"))).toContainText("Conversation");
  });

  test("slot: a terminal with no conversation to read keeps Read mode in the bar and has no Read mode row", async ({ page }) => {
    await openPhone(page, "codex");
    await expect(page.locator(READ_MODE)).toBeVisible();
    await expect(page.locator(PHONE_CONVERSATION)).toHaveCount(0);
    expect(await page.locator(".kb-term-phone__bar button").count()).toBeLessThanOrEqual(4);
    await openMore(page);
    await expect(page.locator(MORE_ROW.fit)).toBeVisible();
    await expect(page.locator(MORE_ROW.read)).toHaveCount(0);
    await closeMore(page);
  });

  test("close: a permission question does not close the view and shows whole above the dock; the answer to it does not close it either", async ({ page }) => {
    // The live-status poll is 10 s: the fake's row is picked up on the next one.
    test.setTimeout(90_000);
    const { stats } = await openPhone(page, "claude");
    await openPhoneReader(page);
    stats.setBlocked(true, "Bash");
    const bar = page.locator(id("kb-drive-choicebar"));
    await expect(bar).toBeVisible({ timeout: 30_000 });
    await expect(page.locator(id("kb-drive-choice-caption"))).toContainText("Claude wants to run a command");
    // Long enough for the answers to take a press, too: those that have just appeared take none.
    await page.waitForTimeout(1_000);
    // Still the open view to its icon; whatever of it is drawn ends above the question.
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(READER)).toHaveCount(1);
    const g = await page.evaluate((sel) => {
      const conv = document.querySelector(sel.conv)?.getBoundingClientRect() ?? null;
      const choice = document.querySelector(sel.choice)!.getBoundingClientRect();
      return { convBottom: conv && conv.height > 0 ? conv.bottom : null, choiceTop: choice.top, choiceBottom: choice.bottom, inner: window.innerHeight };
    }, { conv: PHONE_CONV, choice: id("kb-drive-choicebar") });
    if (g.convBottom !== null) expect(g.convBottom, JSON.stringify(g)).toBeLessThanOrEqual(g.choiceTop + 1);
    expect(g.choiceBottom, JSON.stringify(g)).toBeLessThanOrEqual(g.inner + 1);

    await expect(page.locator(id("kb-drive-choice-1"))).toHaveText("Allow once");
    await page.locator(id("kb-drive-choice-1")).click();
    await expect.poll(() => stats.drive.map((c) => c.op)).toContain("keys");
    await page.waitForTimeout(400);
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
    stats.setBlocked(false);
    await expect(bar).toBeHidden({ timeout: 30_000 });
    await expect(page.locator(PHONE_CONV)).toBeVisible({ timeout: 8_000 });
  });

  test("options: Text size and copy opens a row over the bar; the size moves between 10 and 28 under the desktop reader's key; Copy conversation copies; no press takes the keyboard", async ({ page, context }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await openPhone(page, "claude");
    await openPhoneReader(page);
    await page.locator(PROXY).focus();
    const px = (): Promise<number> => page.locator(TURN).first().evaluate((e) => Number.parseFloat(getComputedStyle(e).fontSize));
    const stored = (): Promise<string | null> => page.evaluate((k) => window.localStorage.getItem(k), READER_FONT_KEY);
    const base = await px();
    expect(await stored()).toBeNull();

    await expect(page.locator(OPTIONS_ROW)).toHaveCount(0);
    await page.locator(OPTIONS).tap();
    const row = page.locator(OPTIONS_ROW);
    await expect(row).toBeVisible();
    for (const t of ["convview-font-down", "convview-font-size", "convview-font-up", "convview-copy-all", "convview-options-close"]) {
      const b = (await row.locator(id(t)).boundingBox())!;
      expect(b.height, t).toBeGreaterThanOrEqual(43.5);
      expect(b.x + b.width, `${t} inside the phone`).toBeLessThanOrEqual(390.5);
    }
    // No full-screen button on the phone: its title bar stays.
    await expect(page.locator(id("convview-full"))).toHaveCount(0);

    const readout = Number(((await row.locator(id("convview-font-size")).innerText()).match(/\d+/) ?? ["0"])[0]);
    await row.locator(id("convview-font-up")).tap();
    await row.locator(id("convview-font-up")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText(String(readout + 2));
    expect(await stored()).toBe(String(readout + 2));
    await expect.poll(px).toBeGreaterThan(base);
    for (let i = 0; i < 30 && (await row.locator(id("convview-font-up")).isEnabled()); i += 1) await row.locator(id("convview-font-up")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText("28");
    for (let i = 0; i < 30 && (await row.locator(id("convview-font-down")).isEnabled()); i += 1) await row.locator(id("convview-font-down")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText("10");
    // The size itself goes back to the terminal's.
    await row.locator(id("convview-font-size")).tap();
    await expect(row.locator(id("convview-font-size"))).toContainText(String(readout));
    expect(await stored()).toBeNull();
    await expect.poll(px).toBe(base);

    // Every loaded turn (it opens on the newest ones), and a toast that says how many.
    await row.locator(id("convview-copy-all")).tap();
    await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toContain("synthetic answer 23.");
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    const heads = (copied.match(/^\*\*(You|Claude)\*\*/gm) ?? []).length;
    expect(heads).toBe(await page.locator(TURN).count());
    await expect(page.getByText(new RegExp(`^Copied ${heads} turns`))).toBeVisible();

    await row.locator(id("convview-options-close")).tap();
    await expect(row).toHaveCount(0);
    await expect(page.locator(READER_CLOSE)).toBeVisible();
    await expect(page.locator(PROXY), "the typing proxy kept the keyboard through every press").toBeFocused();
    await expect(page.locator(PHONE_CONV)).toBeVisible();
  });

  test("notice: with the session blocked the view's Close is not covered, and the notice is back once the view is closed", async ({ page }) => {
    await openPhone(page, "claude", 24, "Bash");
    await expect(page.locator(NEEDS)).toBeVisible({ timeout: 15_000 });
    await openPhoneReader(page);
    // Still blocked: the notice is there, out of sight.
    await expect(page.locator(id("kb-drive-choicebar"))).toBeVisible();
    await expect(page.locator(NEEDS)).toHaveCount(1);
    await expect(page.locator(READER_CLOSE)).toBeVisible();
    const underFinger = (): Promise<string> =>
      page.locator(READER_CLOSE).evaluate((close) => {
        const r = close.getBoundingClientRect();
        const hit = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
        if (hit !== null && close.contains(hit)) return "Close";
        return hit?.closest("[data-testid]")?.getAttribute("data-testid") ?? "nothing";
      });
    await expect.poll(underFinger, { message: "what a tap on the middle of Close reaches" }).toBe("Close");
    await expect(page.locator(NEEDS)).toBeHidden();
    await closeReader(page);
    await expect(page.locator(NEEDS)).toBeVisible();
  });

  test("more: Tab goes round inside the More sheet, both ways; the notice of a blocked session is out of its way and back after it", async ({ page }) => {
    // With direct typing off nothing holds the keyboard, so the sheet takes the focus when it opens.
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
    await openPhone(page, "claude", 24, "Bash");
    await expect(page.locator(NEEDS)).toBeVisible({ timeout: 15_000 });
    await openMore(page);
    await expect(page.locator(MORE_SHEET)).toBeFocused();
    await expect(page.locator(NEEDS)).toBeHidden();
    const controls = await page.locator(`${MORE_SHEET} button:enabled`).evaluateAll((els) => els.map((e) => e.getAttribute("data-testid") ?? ""));
    expect(controls.length).toBeGreaterThan(3);
    expect(await tabStops(page, MORE_SHEET, "Tab", controls.length + 1), "every control once, then the first again").toEqual([...controls, controls[0]]);
    expect(await tabStops(page, MORE_SHEET, "Shift+Tab", 2), "back from the first is the last").toEqual([...controls].reverse().slice(0, 2));
    await closeMore(page);
    await expect(page.locator(NEEDS)).toBeVisible();
  });

  test("panels: from the open view the More sheet's Panels row opens the panels over it, and closing them leaves the view", async ({ page }) => {
    await openPhone(page, "claude");
    await openPhoneReader(page);
    const sheet = page.locator(id("term-sheet"));
    const handle = page.locator(id("term-sheet-handle"));
    // The handle at the screen's edge is out of sight here: the row is the way in.
    await expect(handle).toBeHidden();
    await openMore(page);
    await page.locator(MORE_ROW.panels).tap();
    await expect(page.locator(MORE_SHEET)).toHaveCount(0);
    await expect(sheet).toHaveAttribute("data-open", "1");
    await expect(sheet.locator('[role="tab"]')).toHaveCount(8);
    await expect(page.locator(PHONE_CONV)).toBeVisible();
    // With no keyboard up the sheet stands on the screen's bottom edge.
    const box = (await sheet.boundingBox())!;
    expect(Math.abs(box.y + box.height - 844)).toBeLessThanOrEqual(0.5);
    await handle.tap();
    await expect(sheet).toHaveAttribute("data-open", "0");
    await expect(page.locator(PHONE_CONV)).toBeVisible();
    await expect(page.locator(PHONE_CONVERSATION)).toHaveAttribute("aria-pressed", "true");
  });

  for (const theme of ["dark", "light"] as const) {
    test(`answers: every answer button's label has a contrast of 4.5 or more on its button, default ${theme} theme`, async ({ page }) => {
      await page.addInitScript((t) => window.localStorage.setItem("kb:prefs", JSON.stringify({ theme: t })), theme);
      await openPhone(page, "claude", 24, "Bash");
      await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
      await expect(page.locator(id("kb-drive-choice-1"))).toBeVisible({ timeout: 15_000 });
      const measured = await answerContrast(page);
      expect(measured.map((m) => m.id)).toEqual(["kb-drive-choice-1", "kb-drive-choice-Esc"]);
      expect(measured.filter((m) => m.ratio < 4.5), JSON.stringify(measured)).toEqual([]);
    });
  }

  test("scroll: a turn that arrives while the reader is scrolled up does not move the text under the finger", async ({ page, request }) => {
    const { view } = await openPhone(page, "claude", 40);
    await beatSession(request, "start");
    await openPhoneReader(page);
    const sc = page.locator(READER_SCROLL);
    // A view that just opened goes to its end over a few frames: a position set meanwhile is lost to that.
    await turnsSettled(page);
    await sc.evaluate((e) => {
      e.scrollTop = Math.round(e.scrollHeight / 3);
    });
    await turnsSettled(page);
    const place = () =>
      page.evaluate((sel) => {
        const list = document.querySelector(sel.scroll)!.getBoundingClientRect();
        for (const t of document.querySelectorAll<HTMLElement>(sel.turn)) {
          const r = t.getBoundingClientRect();
          if (r.bottom > list.top + 4) return { turn: t.dataset.turn ?? "", offset: Math.round(r.top - list.top) };
        }
        return null;
      }, { scroll: READER_SCROLL, turn: TURN });
    const before = await place();
    expect(before).not.toBeNull();
    // The conversation grows and its capture lands: the open view reads it again, with no gesture from the reader.
    const reads = view.reads.length;
    view.grow(2);
    await announceCapture(request);
    await expect
      .poll(() => view.reads.slice(reads).some((q) => (new URLSearchParams(q).get("fields") ?? "").split(",").includes("turns")), { timeout: 45_000 })
      .toBe(true);
    await page.waitForTimeout(600);
    expect(await place()).toEqual(before);
    await expect(page.locator(PHONE_CONV)).toBeVisible();
    await beatSession(request, "end");
  });
});
