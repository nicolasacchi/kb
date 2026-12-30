import { test, expect, type Page, type Route } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// BROWSEROOT — the Files tab's Location switcher over stubbed routes
// (synthetic names and bytes only). With extra roots configured the answer
// carries basename labels: the switcher has a button for each, a click browses into
// `root=browse:0`, a file downloads from it, and the denied and runner-too-old
// states render. Without them there are only the project folder and the attached files. CHROMIUM desktop only.

const LABELS = [{ index: 0, label: "reports" }];

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

/** Nothing is attached and nothing was changed: answers those two lists, and says whether it did. */
async function above(route: Route): Promise<boolean> {
  const q = new URL(route.request().url()).searchParams;
  if (q.get("root") !== "up" && q.get("recent") !== "1") return false;
  const body = q.get("root") === "up" ? { root: "up", dir: "/run/synthetic/up", entries: [], truncated: false, skipped: 0 } : { since_unix: 0, entries: [], truncated: false, skipped: 0 };
  await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  return true;
}

const entry = (name: string) => ({ name, kind: "file", bytes: 5, mtime_unix: 1_700_000_000, hidden: false });

test.describe("BROWSEROOT Files tab", () => {
  test("switch to an extra root, browse it and download a file", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const lsRoots: string[] = [];
    const downloads: { url: string; intent: string | undefined }[] = [];
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      if (await above(route)) return;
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
    await page.getByText("Browse folders", { exact: true }).click();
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

  test("no extra roots: the project folder and what is attached", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      if (await above(route)) return;
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({ root: "cwd", dir: "", entries: [entry("out.txt")], truncated: false, skipped: 0 }),
      });
    });
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    await page.getByText("Browse folders", { exact: true }).click();
    await expect(page.getByText("out.txt")).toBeVisible();
    await expect(page.getByRole("group", { name: "Location" }).getByRole("button")).toHaveText(["Project folder", "Attached here", "Refresh"]);
  });

  test("the denied and runner-too-old states", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    let mode: "denied" | "old" = "denied";
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      if (await above(route)) return;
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
    await page.getByText("Browse folders", { exact: true }).click();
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
