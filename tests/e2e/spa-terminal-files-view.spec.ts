import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// FILEVIEW - a file of the terminal's folder opens over the page: any text, with colours, and a web page drawn so that it can
// do nothing. What the frame forbids is tried here in a real browser; names and bytes are synthetic. CHROMIUM only.

const NOW = Math.floor(Date.now() / 1000);
const pageFor = (away: string): string => `<!doctype html><html><head><title>P</title>
<link rel="stylesheet" href="${away}/a.css"><meta http-equiv="refresh" content="1;url=${away}/moved">
<style>@import url("${away}/b.css"); h1 { color: rgb(1, 2, 3); background: url("${away}/c.png"); }</style></head>
<body><h1 id="t">Still</h1>
<script>document.getElementById("t").textContent = "ran"; fetch("${away}/d"); parent.location = "${away}/top";</script>
<img src="${away}/e.png" onerror="document.getElementById('t').textContent = 'ran'">
<p><a href="${away}/link" target="_top">a link</a></p><p><a href="/terminals">a link into kb</a></p>
<form action="${away}/form"><button>send</button></form></body></html>`;
const CONF = "# a comment\nset $mod Mod4\nbindsym $mod+Return exec foot\n";
const filesFor = (away: string): ReadonlyArray<readonly [name: string, body: string]> => [
  ["page.html", pageFor(away)],
  ["app.conf", CONF],
  ["long.py", Array.from({ length: 3000 }, (_, i) => `value_${i} = "text ${i}"`).join("\n")],
];

/**
 * Another place, with a real door. The browser's own list of requests does not answer the question: it names one that
 * the policy then stops. What counts is what arrives here.
 */
async function elsewhere(): Promise<{ url: string; came: string[]; close: () => void }> {
  const came: string[] = [];
  const server = createServer((req, res) => {
    came.push(req.url ?? "");
    res.setHeader("Content-Type", req.url === "/page" ? "text/html" : "text/plain");
    // Opened plainly it would leave at once, before the rest is asked for.
    res.end(req.url === "/page" ? pageFor("").replace('parent.location = "/top";', "") : "");
  });
  server.unref();
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready));
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, came, close: () => void server.close() };
}

async function open(page: Page, name: string, away = "https://away.example"): Promise<void> {
  const files = filesFor(away);
  await installFakeTerminal(page, { total: 300, seedLines: 100, harness: "claude" });
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const recent = new URL(route.request().url()).searchParams.get("recent") === "1";
    const entries = files.map(([n, body], i) => ({ path: n, name: n, bytes: body.length, mtime_unix: NOW - i }));
    const body = recent ? { since_unix: 0, entries, truncated: false, skipped: 0 } : { root: "up", dir: "/up", entries: [], truncated: false, skipped: 0 };
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.route(`**/api/terms/${TERM_ID}/file?*`, (route) => {
    const path = new URL(route.request().url()).searchParams.get("path");
    return route.fulfill({
      status: 200,
      headers: { "Content-Type": "application/octet-stream", "Content-Disposition": "attachment", "X-Content-Type-Options": "nosniff" },
      body: files.find(([n]) => n === path)?.[1] ?? "",
    });
  });
  const phone = page.viewportSize()!.width < 600;
  await page.goto(`${BASE}/${phone ? "terminals" : "term"}/${TERM_ID}`);
  if (phone) await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
  // Any list opens a file the same way: here what was written in the folder.
  await page.locator('[data-testid="term-tab-changes"]').click({ timeout: 20_000 });
  await page.getByText("Also written here").click({ timeout: 20_000 });
  await page.getByRole("button", { name: `Open ${name}` }).click();
  await expect(page.locator('[data-testid="see-layer"]')).toBeVisible({ timeout: 15_000 });
}

test.describe("FILEVIEW on the computer", () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 720 });
  });

  test("a web page is drawn and can do nothing: no script, no request, no way out", async ({ page, context }) => {
    const away = await elsewhere();
    await open(page, "page.html", away.url);
    const at = page.url();
    const frame = page.frameLocator('[data-testid="see-page"]');
    await expect(frame.locator("h1")).toHaveText("Still", { timeout: 15_000 });
    // Its own style is there.
    await expect(frame.locator("h1")).toHaveCSS("color", "rgb(1, 2, 3)");
    await frame.getByText("a link", { exact: true }).click();
    await frame.getByText("a link into kb").click();
    await frame.getByRole("button", { name: "send" }).click();
    // Longer than its own move to another address would take.
    await page.waitForTimeout(1500);
    await expect(frame.locator("h1")).toHaveText("Still");
    expect(away.came).toEqual([]);
    expect(page.url()).toBe(at);
    await page.getByRole("button", { name: "Source" }).click();
    await expect(page.locator('[data-testid="see-source"] .kb-syn-keyword').first()).toBeVisible({ timeout: 15_000 });
    await expect(page.locator('[data-testid="see-page"]')).toHaveCount(0);
    // The same page opened plainly does reach that place, so the empty list above says something.
    const plain = await context.newPage();
    await plain.goto(`${away.url}/page`, { waitUntil: "commit" });
    for (const path of ["/b.css", "/d", "/e.png"]) await expect.poll(() => away.came).toContain(path);
    await plain.close();
    away.close();
  });

  test("a .conf file opens in colour; the next file changes neither the layer nor its arrows", async ({ page }) => {
    await open(page, "app.conf");
    const source = page.locator('[data-testid="see-source"]');
    await expect(source.locator(".kb-syn-comment")).toHaveText("# a comment", { timeout: 15_000 });
    expect(await source.evaluate((e) => e.textContent)).toBe(CONF);
    const layer = page.locator('[data-testid="see-layer"]');
    const next = page.getByRole("button", { name: "Next file" });
    const before = [await layer.boundingBox(), await next.boundingBox()];
    await next.click();
    await expect(page.locator('[data-testid="see-count"]')).toHaveText("3 of 3");
    await expect(source).toContainText("value_2999");
    expect([await layer.boundingBox(), await next.boundingBox()]).toEqual(before);
    // The end of a long file has its colours once it is on the screen.
    await page.locator('[data-testid="see-body"]').evaluate((e) => e.scrollTo(0, e.scrollHeight));
    await expect(source.locator(".kb-syn-string").last()).toHaveText('"text 2999"', { timeout: 15_000 });
  });
});

test.describe("FILEVIEW on a phone", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("every control is 44 px and inside the screen", async ({ page }) => {
    await open(page, "app.conf");
    await expect(page.locator('[data-testid="see-wrap"]')).toBeVisible({ timeout: 15_000 });
    const buttons = page.locator('[data-testid="see-layer"] button');
    const n = await buttons.count();
    expect(n).toBeGreaterThanOrEqual(6);
    for (let i = 0; i < n; i += 1) {
      const box = (await buttons.nth(i).boundingBox())!;
      expect(Math.min(box.width, box.height), `button ${i}`).toBeGreaterThanOrEqual(43.5);
      expect(box.x + box.width, `button ${i}`).toBeLessThanOrEqual(361);
    }
  });
});
