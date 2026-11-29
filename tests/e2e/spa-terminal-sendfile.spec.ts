import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// SHAREFILES — "Upload a file" from the phone capture sheet, the /send-file
// confirm page, the upload through the existing terminal files route, and the
// "Send path to a terminal" paste. All routes are stubbed with synthetic bytes.
// The OS share sheet itself cannot carry a non-text file here (no service
// worker), so the entry is the in-app picker. Emulation only; the real
// Android browser run is a manual check. CHROMIUM only.

test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

async function identity(page: Page, admitted: boolean): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: admitted } });
  });
}

const answer = (name: string) => ({
  path: `/run/synthetic/up/${name}`,
  name,
  bytes: 5,
  kind: "other",
  sha256: "0".repeat(64),
  mime: null,
  kb: { status: "stored", reason: null, id: "kid1", stub_rel: "files/x.html", created: true, inlined: false },
});

async function openCapture(page: Page): Promise<void> {
  await page.goto(`${BASE}/`);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("kb:capture.open")));
  await expect(page.locator("dialog.capture-sheet")).toBeVisible();
}

test.describe("SHAREFILES phone upload", () => {
  test("capture sheet -> pick two files -> confirm -> upload -> send path", async ({ page }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 10 });
    await identity(page, true);
    const bodies: Record<string, Buffer | null> = {};
    const intents: Array<string | undefined> = [];
    const pastes: unknown[] = [];
    await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
      const u = new URL(route.request().url());
      const name = u.searchParams.get("name") ?? "x";
      bodies[name] = route.request().postDataBuffer();
      intents.push(route.request().headers()["x-kb-intent"]);
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(answer(name)) });
    });
    await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
      pastes.push(route.request().postDataJSON());
      await route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
    });

    await openCapture(page);
    const entry = page.locator('[data-testid="upload-entry-btn"]');
    await expect(entry).toBeVisible();
    expect((await entry.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);

    const pdf = Buffer.from("%PDF-synthetic-bytes");
    await page.locator('[data-testid="upload-entry-input"]').setInputFiles([
      { name: "a b.pdf", mimeType: "application/pdf", buffer: pdf },
      { name: "big.bin", mimeType: "application/octet-stream", buffer: Buffer.alloc(32 * 1024 * 1024 + 1) },
    ]);
    await expect(page).toHaveURL(/\/send-file$/);
    const rows = page.locator('[data-testid="send-row"]');
    await expect(rows).toHaveCount(2);
    await expect(rows.nth(0)).toContainText("a b.pdf");
    await expect(rows.nth(0)).toContainText("20 B");
    await expect(rows.nth(1)).toHaveAttribute("data-status", "too-large");
    await expect(page.locator('[data-testid="share-state-too-large"]')).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);

    await page.locator('[data-testid="send-upload"]').click();
    await expect(rows.nth(0)).toHaveAttribute("data-status", "done");
    expect(Object.keys(bodies)).toEqual(["a b.pdf"]);
    expect(bodies["a b.pdf"]?.equals(pdf)).toBe(true);
    expect(intents).toEqual(["terminal"]);
    await expect(page.locator('[data-testid="send-row-kept"]')).toContainText("Stored in kb");

    await page.locator('[data-testid="send-path-menu"] summary').click();
    await page.locator('[data-testid="send-path-target"]').first().click();
    await expect.poll(() => pastes.length).toBe(1);
    expect(pastes[0]).toEqual({ text: "'/run/synthetic/up/a b.pdf'" });
    expect(JSON.stringify(pastes[0])).not.toMatch(/enter/i);
  });

  test("terminal tier disabled: no entry and no dead button", async ({ page }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 10 });
    await identity(page, false);
    await openCapture(page);
    await expect(page.locator('[data-testid="upload-entry"]')).toHaveCount(0);
    await page.goto(`${BASE}/send-file`);
    await expect(page.locator('[data-testid="share-state-disabled"]')).toBeVisible();
    await expect(page.locator('[data-testid="send-upload"]')).toHaveCount(0);
  });

  test("offline: Upload is disabled with a caption", async ({ page, context }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 10 });
    await identity(page, true);
    await openCapture(page);
    await page.locator('[data-testid="upload-entry-input"]').setInputFiles([{ name: "a.txt", mimeType: "text/plain", buffer: Buffer.from("hello") }]);
    await expect(page.locator('[data-testid="send-upload"]')).toBeEnabled();
    await context.setOffline(true);
    await expect(page.locator('[data-testid="share-state-offline"]')).toBeVisible();
    await expect(page.locator('[data-testid="send-upload"]')).toBeDisabled();
  });
});
