import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, answer, layer, listing, nameOf, NOW } from "./fixtures/files-tab";

// FILERECENT — "Also written here" in the Changes tab: what was written in the terminal's folder, by the time of a
// file alone. `ls?recent=1` and `file` are mocked with synthetic names and bytes. The fold lists the files newest
// first and a file opens here; Download is a real download carrying the intent header; a runner that is too old for
// it has no fold and no error; in a shell it is the list itself; at phone width nothing overflows. CHROMIUM only.

const RECENT = {
  since_unix: NOW - 900,
  entries: [
    { path: "a/b/out.txt", name: "out.txt", bytes: 5, mtime_unix: NOW - 100 },
    { path: "notes.md", name: "notes.md", bytes: 3, mtime_unix: NOW - 200 },
  ],
  truncated: false,
  skipped: 0,
};

async function stub(page: Page, recent: { status?: number; body: unknown }): Promise<{ recentCalls: string[]; downloads: { url: string; intent: string | undefined }[] }> {
  const wire = { recentCalls: [] as string[], downloads: [] as { url: string; intent: string | undefined }[] };
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
    if (new URL(route.request().url()).searchParams.get("recent") !== "1") return route.fulfill(answer(listing("cwd", "/work/synthetic", [])));
    wire.recentCalls.push(route.request().headers()["x-kb-intent"] ?? "");
    return route.fulfill(answer(recent.body, recent.status ?? 200));
  });
  await page.route(`**/api/terms/${TERM_ID}/file?*`, async (route) => {
    wire.downloads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
    await route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Length": "5" }, body: "hello" });
  });
  return wire;
}

const fold = (page: Page) => page.locator('[data-testid="changes-written"]');
const row = (page: Page) => page.locator('[data-testid="changes-written-row"]');

test.describe("FILERECENT Changes tab: Also written here", () => {
  test("lists the files newest first, and Download is a real download with the intent header", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admitFiles(page);
    const wire = await stub(page, { body: RECENT });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-changes"]').click({ timeout: 20_000 });

    await expect(fold(page)).toContainText("Also written here (2)", { timeout: 20_000 });
    await expect(row(page)).toHaveCount(0);
    await fold(page).locator("summary").click();
    await expect(row(page).locator(".kb-rlist__name")).toHaveText(["out.txt", "notes.md"]);
    await expect(fold(page)).toContainText("By time only: other programs too.");
    expect(new Set(wire.recentCalls)).toEqual(new Set(["terminal"]));

    await nameOf(row(page).first()).click();
    await expect(page.locator('[data-testid="see-body"]')).toHaveText("hello", { timeout: 15_000 });
    const dl = page.waitForEvent("download");
    await layer(page).locator('[data-testid="see-save"]').click();
    expect((await dl).suggestedFilename()).toBe("out.txt");
    for (const d of wire.downloads) {
      expect(d.url).toContain("root=cwd");
      expect(d.url).toContain("path=a%2Fb%2Fout.txt");
      expect(d.intent).toBe("terminal");
    }
  });

  test("an old runner has no fold, and nothing fails in front of the reader", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admitFiles(page);
    const wire = await stub(page, { status: 501, body: { type: "urn:kb:errors:terminal-runner-too-old", title: "Not Implemented", status: 501, detail: "update kb-termd" } });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-changes"]').click({ timeout: 20_000 });
    await expect.poll(() => wire.recentCalls.length).toBeGreaterThan(0);
    const panel = page.getByRole("tabpanel");
    await expect(panel).not.toBeEmpty();
    await expect(fold(page)).toHaveCount(0);
    await expect(panel.getByText("Try again")).toHaveCount(0);
  });

  test("in a shell it is the list itself, open", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, harness: "shell" });
    stats.listRow({ harness: "shell", session_id: null, state: null });
    await admitFiles(page);
    await stub(page, { body: RECENT });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-changes"]').click({ timeout: 20_000 });
    await expect(fold(page).getByRole("heading", { name: "Written in this folder" })).toBeVisible({ timeout: 20_000 });
    await expect(row(page)).toHaveCount(2);
  });

  test.describe("phone width", () => {
    test.use({ viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true });

    test("the list fits 390 px with no horizontal overflow", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admitFiles(page);
      await stub(page, { body: RECENT });
      await page.goto(`${BASE}/term/${TERM_ID}`);
      await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
      await page.locator('[data-testid="term-tab-changes"]').click();
      await fold(page).locator("summary").click({ timeout: 20_000 });
      await expect(row(page)).toHaveCount(2);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
      const box = (await fold(page).boundingBox())!;
      expect(box.x + box.width).toBeLessThanOrEqual(391);
      expect((await nameOf(row(page).first()).boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    });
  });
});
