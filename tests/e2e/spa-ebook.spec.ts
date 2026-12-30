import { test, expect, type APIRequestContext, type Page } from "./test";
import { BASE } from "./helpers";

// "Make an ebook": the reader's More menu makes the book of the open document,
// the Library's folder verbs make the book of the filtered folder, a reading
// list's page makes the book of the list. The daemon of this suite has no Folio,
// so the dialog offers the download alone and Settings has no Ebooks tab.

type Preview = {
  plan: { title: string; file_name: string; chapters: { title: string; path: string }[] };
  folio: boolean;
};

const DOC = "pm/00-summary.html";

async function read(request: APIRequestContext, path: string): Promise<Preview> {
  const r = await request.get(`${BASE}${path}`);
  expect(r.status()).toBe(200);
  return (await r.json()) as Preview;
}

const preview = (request: APIRequestContext, target: string) =>
  read(request, `/api/kb/canon/ebook/plan?target=${encodeURIComponent(target)}`);

/** The dialog shows the book of `target`; its button saves the EPUB and closes it. */
async function downloadsTheBook(page: Page, { plan }: Preview) {
  const dialog = page.getByRole("dialog", { name: "Make an ebook" });
  await expect(dialog.locator(".kb-ebook__title")).toHaveText(plan.title);
  await expect(dialog.locator(".kb-ebook__chapters li")).toHaveCount(plan.chapters.length);
  await expect(dialog.getByRole("button", { name: "Send to Folio" })).toHaveCount(0);
  await expect(dialog.getByRole("checkbox")).toHaveCount(0);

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
    await page.locator(".kb-lib__head").getByRole("button", { name: "More", exact: true }).click();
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

  test.describe("a reading list", () => {
    let title = "";
    let listId = "";

    test.beforeEach(async ({ request }) => {
      title = `RT ebook ${Date.now()}`;
      const created = await request.post(`${BASE}/api/kb/canon/lists`, { data: { title } });
      expect(created.status()).toBe(201);
      listId = ((await created.json()) as { id: string }).id;
      // Not the order of the folder: the book must keep the list's.
      for (const path of ["pm/01-timeline.html", DOC]) {
        const added = await request.post(`${BASE}/api/kb/canon/lists/${listId}/entries`, {
          data: { path },
        });
        expect(added.status()).toBe(201);
      }
    });
    test.afterEach(async ({ request }) => {
      await request.delete(`${BASE}/api/kb/canon/lists/${listId}`);
    });

    const planOf = (request: APIRequestContext) =>
      read(request, `/api/ebook/plan?list=${encodeURIComponent(`canon/${listId}`)}`);

    test("its page makes its book, in its order", async ({ page, request }) => {
      const book = await planOf(request);
      expect(book.plan.title).toBe(title);
      expect(book.plan.chapters.map((c) => c.path)).toEqual(["pm/01-timeline.html", DOC]);
      await page.goto(`${BASE}/lists/canon/${listId}`);
      await page.getByTestId("listd-more").click();
      await page.locator('[data-kb-act="list-ebook"]').click();
      await downloadsTheBook(page, book);
    });

    test("on a phone the verb is in the More sheet", async ({ page, request }) => {
      const book = await planOf(request);
      await page.setViewportSize({ width: 390, height: 844 });
      await page.goto(`${BASE}/lists/canon/${listId}`);
      await page.getByTestId("listd-more").click();
      await page.getByTestId("listd-ebook").click();
      await downloadsTheBook(page, book);
    });
  });

  test("without a Folio the Settings have no Ebooks tab", async ({ page }) => {
    const asked = page.waitForResponse((r) => r.url().endsWith("/api/ebooks"));
    await page.goto(`${BASE}/settings`);
    expect(((await (await asked).json()) as { folio: boolean }).folio).toBe(false);
    await expect(page.getByRole("tab", { name: "Shares" })).toBeVisible();
    await expect(page.getByRole("tab", { name: "Ebooks" })).toHaveCount(0);
  });
});
