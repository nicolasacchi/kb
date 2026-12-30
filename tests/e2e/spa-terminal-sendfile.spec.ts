import { test, expect, type Page } from "./test";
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
  await expect(page.getByRole("dialog", { name: "capture files" })).toBeVisible();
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

    // Written on that terminal's prompt by itself; the menu is for another terminal.
    await expect.poll(() => pastes).toEqual([{ text: "/run/synthetic/up/a b.pdf " }]);
    await expect(page.locator('[data-testid="send-written"]')).toContainText("a b.pdf is on the prompt");
    await expect(page.locator('[data-testid="send-open-files"]')).toHaveText("Open the terminal");
    await page.locator('[data-testid="send-path-menu"] summary').click();
    await page.locator('[data-testid="send-path-target"]').first().click();
    await expect.poll(() => pastes.length).toBe(2);
    expect(pastes[1]).toEqual({ text: "'/run/synthetic/up/a b.pdf' " });
    expect(JSON.stringify(pastes)).not.toMatch(/enter/i);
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

// SHAREFILE — the OS share sheet POSTs a multipart form to /capture, the daemon
// answers a 303 to /send-file?shared=..., and the page offers "Send to
// terminal" over the existing kept path. The daemon side is stubbed with
// synthetic ids and bytes (the Rust route tests pin the real redirect); the
// form below is the same navigation POST the browser makes. Emulation only.
test.describe("SHAREFILE share-target file", () => {
  test("a shared pdf follows the 303 to the kept page and Send pastes the path", async ({ page }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 10 });
    await identity(page, true);
    const pdf = Buffer.from("%PDF-synthetic-share-bytes");
    const captureBodies: string[] = [];
    await page.route("**/capture", async (route) => {
      const req = route.request();
      expect(req.method()).toBe("POST");
      expect(req.headers()["content-type"]).toContain("multipart/form-data");
      captureBodies.push(req.postData() ?? "");
      await route.fulfill({ status: 303, headers: { location: "/send-file?shared=ok&n=1&k=aa11" } });
    });
    await page.route("**/api/terms/files/kept*", async (route) => {
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          items: [
            {
              id: "aa11",
              name: "paper.pdf",
              size: pdf.length,
              kept_at: 1_700_000_000,
              term_id: "share",
              mime: "application/pdf",
              sha256: "0".repeat(64),
              stub_rel: "2026/12/share/paper.html",
              indexed: true,
            },
          ],
          next_cursor: null,
          kb: "files",
        }),
      });
    });
    await page.route(`**/api/terms/${TERM_ID}/kept/aa11`, async (route) => {
      await route.fulfill({ status: 200, contentType: "application/octet-stream", body: pdf });
    });
    const uploads: Array<{ url: string; intent: string | undefined; body: Buffer | null }> = [];
    await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
      uploads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"], body: route.request().postDataBuffer() });
      await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(answer("paper.pdf")) });
    });
    const pastes: unknown[] = [];
    await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
      pastes.push(route.request().postDataJSON());
      await route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
    });

    await page.goto(`${BASE}/`);
    // The same navigation POST the share sheet makes: a multipart form to /capture.
    await page.evaluate((bytes) => {
      const form = document.createElement("form");
      form.method = "POST";
      form.action = "/capture";
      form.enctype = "multipart/form-data";
      const input = document.createElement("input");
      input.type = "file";
      input.name = "files";
      const dt = new DataTransfer();
      dt.items.add(new File([new Uint8Array(bytes)], "paper.pdf", { type: "application/pdf" }));
      input.files = dt.files;
      form.appendChild(input);
      document.body.appendChild(form);
      form.submit();
    }, Array.from(pdf));

    await expect(page.locator('[data-testid="share-state-shared"]')).toBeVisible();
    expect(captureBodies).toHaveLength(1);
    expect(captureBodies[0]).toContain('filename="paper.pdf"');
    const row = page.locator('[data-testid="shared-row"]');
    await expect(row).toHaveCount(1);
    await expect(row).toContainText("paper.pdf");
    await expect(row).toContainText("Kept in kb");
    // The share params are gone from the URL once read.
    await expect.poll(() => new URL(page.url()).search).toBe("");

    await page.locator('[data-testid="shared-send"]').click();
    await expect.poll(() => pastes.length).toBe(1);
    expect(uploads).toHaveLength(1);
    expect(uploads[0].intent).toBe("terminal");
    expect(uploads[0].url).toContain("name=paper.pdf");
    expect(uploads[0].url).not.toContain("index=1");
    expect(uploads[0].body?.equals(pdf)).toBe(true);
    expect(Object.keys(pastes[0] as Record<string, unknown>)).toEqual(["text"]);
    expect(pastes[0]).toEqual({ text: "/run/synthetic/up/paper.pdf " });
  });

  test("not configured: the page says why the file was not kept", async ({ page }) => {
    await installFakeTerminal(page, { total: 50, seedLines: 10 });
    await identity(page, true);
    await page.goto(`${BASE}/send-file?shared=refused&reason=not-configured`);
    const card = page.locator('[data-testid="share-state-not-kept"]');
    await expect(card).toBeVisible();
    await expect(card).toContainText("no files corpus");
    await expect(page.locator('[data-testid="shared-send"]')).toHaveCount(0);
    await expect.poll(() => new URL(page.url()).search).toBe("");
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  });
});
