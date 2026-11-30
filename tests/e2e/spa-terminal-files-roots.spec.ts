import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// BROWSEROOT — the Files tab's Location switcher over stubbed routes
// (synthetic names and bytes only). With extra roots configured the answer
// carries basename labels: the switcher appears, a click browses into
// `root=browse:0`, a file downloads from it, and the denied and runner-too-old
// states render. Without them there is no switcher. CHROMIUM desktop only.

const LABELS = [{ index: 0, label: "reports" }];

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

const entry = (name: string) => ({ name, kind: "file", bytes: 5, mtime_unix: 1_700_000_000, hidden: false });

test.describe("BROWSEROOT Files tab", () => {
  test("switch to an extra root, browse it and download a file", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const lsRoots: string[] = [];
    const downloads: { url: string; intent: string | undefined }[] = [];
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      const root = new URL(route.request().url()).searchParams.get("root") ?? "cwd";
      lsRoots.push(root);
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          root,
          dir: "",
          entries: [entry(root === "browse:0" ? "q3-summary.txt" : "out.txt")],
          truncated: false,
          skipped: 0,
          browse_roots: LABELS,
        }),
      });
    });
    await page.route(`**/api/terms/${TERM_ID}/file?*`, async (route) => {
      downloads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
      await route.fulfill({
        status: 200,
        headers: { "Content-Type": "application/octet-stream", "Content-Disposition": 'attachment; filename="q3-summary.txt"', "Content-Length": "5" },
        body: "hello",
      });
    });

    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    const group = page.getByRole("group", { name: "Location" });
    await expect(group).toBeVisible();
    await expect(group.getByRole("button", { name: "reports" })).toBeVisible();

    await group.getByRole("button", { name: "reports" }).click();
    await expect(page.locator('[data-testid="files-entry"]')).toHaveCount(1);
    await expect(page.getByText("q3-summary.txt")).toBeVisible();
    await expect(page.locator('[data-testid="files-crumbs"]')).toContainText("reports");
    expect(lsRoots).toContain("browse:0");

    const dl = page.waitForEvent("download");
    await page.locator('[data-testid="files-entry"]').getByText("Download").click();
    expect((await dl).suggestedFilename()).toBe("q3-summary.txt");
    expect(downloads).toHaveLength(1);
    expect(downloads[0].url).toContain("root=browse:0");
    expect(downloads[0].url).toContain("path=q3-summary.txt");
    expect(downloads[0].intent).toBe("terminal");
  });

  test("no extra roots, no switcher", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ root: "cwd", dir: "", entries: [entry("out.txt")], truncated: false, skipped: 0 }),
      });
    });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    await expect(page.getByText("out.txt")).toBeVisible();
    await expect(page.getByRole("group", { name: "Root" })).toBeVisible();
    await expect(page.getByRole("group", { name: "Location" })).toHaveCount(0);
  });

  test("the denied and runner-too-old states", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    let mode: "denied" | "old" = "denied";
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      const root = new URL(route.request().url()).searchParams.get("root") ?? "cwd";
      if (root !== "browse:0") {
        await route.fulfill({
          status: 200,
          contentType: "application/json",
          body: JSON.stringify({ root, dir: "", entries: [entry("out.txt")], truncated: false, skipped: 0, browse_roots: LABELS }),
        });
        return;
      }
      const denied = mode === "denied";
      await route.fulfill({
        status: denied ? 403 : 501,
        contentType: "application/problem+json",
        body: JSON.stringify({
          type: denied ? "urn:kb:errors:terminal-denied" : "urn:kb:errors:terminal-runner-too-old",
          title: denied ? "Forbidden" : "Not Implemented",
          status: denied ? 403 : 501,
          detail: denied ? "keys, .env files and git objects are never served" : "update kb-termd",
        }),
      });
    });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    const group = page.getByRole("group", { name: "Location" });
    await group.getByRole("button", { name: "reports" }).click();
    await expect(page.getByText("Not shown: keys, .env files and git objects are never served")).toBeVisible();

    mode = "old";
    await page.locator('[data-testid="files-refresh"]').click();
    await expect(page.getByText("The terminal runner is too old for extra locations")).toBeVisible();
    await page.locator('[data-kb-action="cwd"]').click();
    await expect(page.getByText("out.txt")).toBeVisible();
  });
});
