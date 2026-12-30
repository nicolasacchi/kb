import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/convview-phone";
import { READER, turnsSettled } from "./fixtures/reader";

// QUOTE: text of the Conversation view goes into the message, quoted, and nothing is sent. The `/view` read and the
// terminal are fakes with SYNTHETIC content; the page, the view and the message field are real.

const QUOTE = '[data-testid="kb-quote"]';
const LAST = '[data-turn="t-000000000023"]';

async function open(page: Page, phone: boolean, harness: string): Promise<void> {
  if (phone) await installCloseWatcherStub(page);
  await installFakeTerminal(page, { total: 300, seedLines: 300, harness, tailText: BOX, drive: true, bracketPaste: true, viewer: "ws-e2eviewer01", project: "nocode" });
  await mockView(page, 24);
  await page.addInitScript(() => window.localStorage.setItem("kb.term.openAs", "conversation"));
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(READER)).toContainText("synthetic answer 23", { timeout: 30_000 });
  await turnsSettled(page);
}

/** Select the first words of the last answer, as a reader does. */
const pick = (page: Page): Promise<void> =>
  page.locator(`${READER} ${LAST} .kb-cvmd`).first().evaluate((el) => {
    const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    let node = walk.nextNode() as Text;
    while (!node.data.includes("synthetic answer 23")) node = walk.nextNode() as Text;
    const from = node.data.indexOf("synthetic answer 23");
    document.getSelection()!.setBaseAndExtent(node, from, node, from + "synthetic answer 23".length);
  });

for (const vp of [
  { tag: "desktop, claude", phone: false, harness: "claude", use: { viewport: { width: 1280, height: 800 } } },
  { tag: "desktop, omp", phone: false, harness: "omp", use: { viewport: { width: 1280, height: 800 } } },
  { tag: "phone 390x844, omp", phone: true, harness: "omp", use: { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } },
]) {
  test.describe(`quote, ${vp.tag}`, () => {
    test.use(vp.use);

    test("the selected text goes into the message; a second quote is on a new line", async ({ page }) => {
      await open(page, vp.phone, vp.harness);
      const field = page.locator('[data-testid="kb-drive-input"]');
      await expect(page.locator(QUOTE)).toHaveCount(0);
      await pick(page);
      const button = page.locator(QUOTE);
      await expect(button).toBeVisible();
      if (vp.phone) {
        const box = (await button.boundingBox())!;
        expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(43.5);
      }
      await button.click();
      await expect(field).toHaveValue('"synthetic answer 23" ');
      await expect(field).toBeFocused();
      await expect(button).toHaveCount(0);
      expect(await page.evaluate(() => document.getSelection()!.isCollapsed)).toBe(true);

      await pick(page);
      await expect(button).toBeVisible();
      if (vp.phone) await button.click();
      else await page.keyboard.press("Alt+q");
      await expect(field).toHaveValue('"synthetic answer 23" \n"synthetic answer 23" ');
    });
  });
}
