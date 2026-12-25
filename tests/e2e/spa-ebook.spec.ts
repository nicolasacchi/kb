import { test, expect, type APIRequestContext, type Page } from "./test";
import { BASE } from "./helpers";

// "Make an ebook": the reader's More menu makes the book of the open document,
// the Library's folder verbs make the book of the filtered folder. The daemon
// of this suite has no Folio, so the dialog offers the download alone.

type Preview = {
  plan: { title: string; file_name: string; chapters: { title: string }[] };
  folio: boolean;
};

const DOC = "pm/00-summary.html";

async function preview(request: APIRequestContext, target: string): Promise<Preview> {
  const r = await request.get(
    `${BASE}/api/kb/canon/ebook/plan?target=${encodeURIComponent(target)}`,
  );
  expect(r.status()).toBe(200);
  return (await r.json()) as Preview;
}

/** The dialog shows the book of `target`; its button saves the EPUB and closes it. */
async function downloadsTheBook(page: Page, { plan }: Preview) {
  const dialog = page.getByRole("dialog", { name: "Make an ebook" });
  await expect(dialog.locator(".kb-ebook__title")).toHaveText(plan.title);
  await expect(dialog.locator(".kb-ebook__chapters li")).toHaveCount(plan.chapters.length);
  await expect(dialog.getByRole("button", { name: "Send to Folio" })).toHaveCount(0);

  const downloadPromise = page.waitForEvent("download");
  await dialog.getByRole("button", { name: "Download EPUB" }).click();
  const download = await downloadPromise;
  expect(await download.failure()).toBeNull();
  expect(download.suggestedFilename()).toBe(plan.file_name);
  await expect(dialog).toHaveCount(0);
}

test.describe("spa ebook", () => {
  test("a document's More menu makes its book", async ({ page, request }) => {
    const book = await preview(request, DOC);
    await page.goto(`${BASE}/a/canon/${DOC}`);
    await page.locator('[data-kb-act="more"]').click();
    await page.locator('[role="menu"] [data-kb-act="ebook"]').click();
    await downloadsTheBook(page, book);
  });

  test("the folder verbs make the folder's book", async ({ page, request }) => {
    const book = await preview(request, "pm/");
    expect(book.plan.chapters.length).toBeGreaterThan(1);
    await page.goto(`${BASE}/?kb=canon&folder=pm`);
    await page.locator("[data-kb-viewbar-more]").click();
    await page.locator('[role="menu"] [data-kb-act="folder-ebook"]').click();
    await downloadsTheBook(page, book);
  });

  test("fits a phone: nothing in the dialog scrolls sideways", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${BASE}/a/canon/${DOC}`);
    await page.locator('[data-kb-act="more"]').click();
    await page.locator('[data-kb-sheet] [data-kb-act="ebook"]').click();
    const dialog = page.getByRole("dialog", { name: "Make an ebook" });
    await expect(dialog.getByRole("button", { name: "Download EPUB" })).toBeEnabled();
    const box = (await dialog.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(390);
    expect(await dialog.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
  });
});
