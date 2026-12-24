import { test, expect, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX, mockView } from "./fixtures/convview-phone";
import { READER, turnsSettled } from "./fixtures/reader";

// "Save to kb" on an answer of the Conversation view. The `/view` read, the terminal and the notes route are fakes
// with SYNTHETIC content (no note is written); the page, the view, the sheet and the corpora are real.

const SAVE = '[data-testid="convview-save-answer"]';
const COPY = '[data-testid="convview-copy-answer"]';
const FORM = '[data-testid="save-answer-form"]';
const LAST = '[data-turn="t-000000000023"]';
const NOTE_PATH = "note-synthetic-answer-23-1.md";

interface Made {
  kb: string;
  body: { title: string; body_md: string; tags: string[]; scrub: boolean };
}

async function open(page: Page, phone: boolean): Promise<Made[]> {
  if (phone) await installCloseWatcherStub(page);
  await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness: "omp",
    tailText: BOX,
    drive: true,
    bracketPaste: true,
    viewer: "ws-e2eviewer01",
    project: "nocode",
  });
  await mockView(page, 24);
  const made: Made[] = [];
  await page.route("**/api/kb/*/notes", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const kb = new URL(route.request().url()).pathname.split("/")[3];
    made.push({ kb, body: route.request().postDataJSON() });
    return route.fulfill({
      status: 201,
      contentType: "application/json",
      body: JSON.stringify({ id: "000000000001", path: NOTE_PATH, is_notepad: false, redactions: 0 }),
    });
  });
  await page.addInitScript(() => window.localStorage.setItem("kb.term.openAs", "conversation"));
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(READER)).toContainText("synthetic answer 23", { timeout: 30_000 });
  await turnsSettled(page);
  return made;
}

for (const vp of [
  { tag: "desktop", phone: false, use: { viewport: { width: 1280, height: 800 } } },
  { tag: "phone 390x844", phone: true, use: { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } },
]) {
  test.describe(`save an answer to kb, ${vp.tag}`, () => {
    test.use(vp.use);

    test("one press opens the sheet filled in, Enter saves, and the second time says so", async ({ page }) => {
      const made = await open(page, vp.phone);
      const turn = page.locator(`${READER} ${LAST}`);
      await expect(page.locator(`${READER} .kb-convview__turn--human ${SAVE}`)).toHaveCount(0);

      if (!vp.phone) await turn.hover();
      // Beside Copy, inside the turn's own strip, and the list gets no wider for it.
      const [save, copy] = await Promise.all([turn.locator(SAVE).boundingBox(), turn.locator(COPY).boundingBox()]);
      expect(Math.abs(save!.y - copy!.y)).toBeLessThanOrEqual(1);
      expect(save!.x + save!.width).toBeLessThanOrEqual(copy!.x + 1);
      if (vp.phone) for (const b of [save!, copy!]) expect(Math.min(b.width, b.height)).toBeGreaterThanOrEqual(43.5);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);

      // Nothing lies over Copy either: a trial press goes through every check and presses nothing.
      await turn.locator(COPY).click({ trial: true });
      await turn.locator(SAVE).click();
      const dialog = page.getByRole("dialog", { name: "Save to kb" });
      await expect(dialog).toBeVisible();
      const title = dialog.locator('[data-testid="save-answer-title"]');
      await expect(title).toHaveValue("synthetic answer 23");
      // The project's own corpus; the memory corpus is not offered.
      const corpus = dialog.locator('[data-testid="save-answer-corpus"]');
      await expect(corpus).toHaveValue("nocode");
      expect(await corpus.locator("option").allTextContents()).not.toContain("mem");
      const small = await dialog.locator("button:visible, input, select").evaluateAll((els, least) =>
        els.filter((e) => !e.classList.contains("kb-sheet__handle") && e.getBoundingClientRect().height < least).map((e) => e.outerHTML),
      vp.phone ? 43.5 : 35.5);
      expect(small).toEqual([]);
      expect(made).toEqual([]);

      await title.fill("Synthetic decision");
      await title.press("Enter");
      await expect(dialog).toHaveCount(0);
      expect(made).toHaveLength(1);
      expect(made[0].kb).toBe("nocode");
      expect(made[0].body).toMatchObject({ title: "Synthetic decision", tags: [], scrub: true });
      expect(made[0].body.body_md).toMatch(
        new RegExp(`^From the session \\[Synthetic T14 session\\]\\(/sessions/${SID}#t-000000000023\\), \\d{1,2} \\w+ \\d{4}\\.\\n\\nsynthetic answer 23\\. filler text`),
      );
      const toast = page.locator('[data-kb-toast="ok"]');
      await expect(toast).toContainText("Saved to nocode");
      await expect(toast.getByRole("button", { name: "Open" })).toBeVisible();
      // The reader is where it was.
      await expect(page.locator(READER)).toBeVisible();

      if (!vp.phone) await turn.hover();
      await turn.locator(SAVE).click();
      await expect(dialog.locator('[data-testid="save-answer-again"]')).toContainText("already");
      await page.keyboard.press("Escape");
      await expect(page.locator(FORM)).toHaveCount(0);
      await expect(page.locator(READER)).toBeVisible();
      expect(made).toHaveLength(1);
    });
  });
}
