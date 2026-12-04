import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// FILERECENT — "Recent from the agent" in the Files tab. `ls` (both the
// Browse listing and `?recent=1`) and `file` are mocked with synthetic names
// and bytes. The section lists the agent-written files newest first, Download
// is a real download carrying the intent header, an old runner's 501 is a
// plain caption (no error card), and at phone width nothing overflows.
// CHROMIUM only.

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const RECENT = {
  since_unix: 1_700_000_000,
  entries: [
    { path: "a/b/out.txt", name: "out.txt", bytes: 5, mtime_unix: 1_700_000_200 },
    { path: "notes.md", name: "notes.md", bytes: 3, mtime_unix: 1_700_000_100 },
  ],
  truncated: false,
  skipped: 0,
};

async function stub(page: Page, recent: () => { status: number; body: unknown }): Promise<{ recentCalls: string[]; downloads: { url: string; intent: string | undefined }[] }> {
  const wire = { recentCalls: [] as string[], downloads: [] as { url: string; intent: string | undefined }[] };
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
    const u = new URL(route.request().url());
    if (u.searchParams.get("recent") === "1") {
      wire.recentCalls.push(route.request().headers()["x-kb-intent"] ?? "");
      const r = recent();
      await route.fulfill({ status: r.status, contentType: "application/json", body: JSON.stringify(r.body) });
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ root: "cwd", dir: "/work/synthetic", entries: [], truncated: false, skipped: 0 }),
    });
  });
  await page.route(`**/api/terms/${TERM_ID}/file?*`, async (route) => {
    wire.downloads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
    await route.fulfill({
      status: 200,
      headers: { "Content-Type": "application/octet-stream", "Content-Length": "5" },
      body: "hello",
    });
  });
  return wire;
}

test.describe("FILERECENT Files tab: Recent from the agent", () => {
  test("lists the agent's files newest first and Download is a real download with the intent header", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const wire = await stub(page, () => ({ status: 200, body: RECENT }));
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });

    const section = page.locator('[data-testid="files-agent-recent"]');
    await expect(section.locator('[data-testid="agent-recent-row"]')).toHaveCount(2);
    await expect(section.locator('[data-testid="agent-recent-row"]').nth(0)).toContainText("out.txt");
    await expect(section.locator('[data-testid="agent-recent-row"]').nth(1)).toContainText("notes.md");
    await expect(section.locator('[data-testid="agent-recent-fresh"]')).toHaveText("Listed now");
    expect(wire.recentCalls).toEqual(["terminal"]);

    const dl = page.waitForEvent("download");
    await section.locator('[data-testid="agent-recent-row"]').nth(0).getByText("Download").click();
    const download = await dl;
    expect(download.suggestedFilename()).toBe("out.txt");
    expect(wire.downloads).toHaveLength(1);
    expect(wire.downloads[0].url).toContain("root=cwd");
    expect(wire.downloads[0].url).toContain("path=a%2Fb%2Fout.txt");
    expect(wire.downloads[0].intent).toBe("terminal");

    await section.locator('[data-testid="agent-recent-refresh"]').click();
    await expect.poll(() => wire.recentCalls.length).toBe(2);
  });

  test("an old runner's 501 shows a caption, not an error card", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await stub(page, () => ({ status: 501, body: { type: "urn:kb:errors:terminal-runner-too-old", title: "Not Implemented", status: 501, detail: "update kb-termd" } }));
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    const section = page.locator('[data-testid="files-agent-recent"]');
    await expect(section.locator('[data-testid="agent-recent-too-old"]')).toHaveText("Update the host runner to see recent files");
    await expect(section.getByRole("alert")).toHaveCount(0);
    await expect(section.getByText("Retry")).toHaveCount(0);
  });

  test.describe("phone width", () => {
    test.use({ viewport: { width: 390, height: 780 }, hasTouch: true, isMobile: true });

    test("the section fits 390 px with no horizontal overflow", async ({ page }) => {
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      await stub(page, () => ({ status: 200, body: RECENT }));
      await page.goto(`${BASE}/term/${TERM_ID}`);
      await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
      await page.locator('[data-testid="term-tab-files"]').click();
      const section = page.locator('[data-testid="files-agent-recent"]');
      await expect(section.locator('[data-testid="agent-recent-row"]')).toHaveCount(2);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
      const box = (await section.boundingBox())!;
      expect(box.x + box.width).toBeLessThanOrEqual(391);
    });
  });
});
