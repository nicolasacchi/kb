import { test, expect, type Page } from "./test";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, answer, file, listing, openFiles, reopenSheet, sentRow, storedAs, uploaded } from "./fixtures/files-tab";

// FILELINK — "Text or link" of the menu Add in the Files tab. /files (upload), /paste and /ls are mocked with
// synthetic values. A pasted URL is sent as a small text file through the existing upload route: the request carries
// name=link-<host>.url.txt, index=1 and the URL as the body; it goes on the prompt like every file, never with Enter,
// and has a row in "You sent". The URL is never requested. Run at a desktop and a phone width. CHROMIUM only.

const URL_TEXT = "https://example.com/a?b=1";
const NAME = "link-example.com.url.txt";

interface Wire {
  uploads: { url: string; body: string }[];
  pastes: unknown[];
  outbound: string[];
}

async function stub(page: Page): Promise<Wire> {
  const wire: Wire = { uploads: [], pastes: [], outbound: [] };
  page.on("request", (r) => {
    if (new URL(r.url()).hostname.endsWith("example.com")) wire.outbound.push(r.url());
  });
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const up = new URL(route.request().url()).searchParams.get("root") === "up";
    return route.fulfill(answer(listing(up ? "up" : "cwd", up ? "/run/synthetic/up" : "/work/synthetic", up && wire.uploads.length > 0 ? [file(storedAs(1, NAME), 1, 26)] : [])));
  });
  await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
    const r = route.request();
    wire.uploads.push({ url: r.url(), body: (r.postDataBuffer() ?? Buffer.alloc(0)).toString("utf8") });
    await route.fulfill(answer(uploaded(1, NAME, { status: "stored", reason: null, id: "kid1", stub_rel: "u/kid1.html", created: true, inlined: true })));
  });
  await page.route(`**/api/terms/${TERM_ID}/paste`, (route) => {
    wire.pastes.push(route.request().postDataJSON());
    return route.fulfill(answer({}));
  });
  return wire;
}

for (const [label, width, height] of [["desktop", 1280, 720], ["phone", 390, 844]] as const) {
  const phone = width < 600;
  test.describe(`FILELINK Text or link (${label})`, () => {
    test.use({ hasTouch: phone, isMobile: phone });
    test("a pasted URL goes through the upload route and on the prompt", async ({ page }) => {
      await page.setViewportSize({ width, height });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admitFiles(page, true);
      const wire = await stub(page);
      await openFiles(page, { phone, list: "sent" });

      await page.locator('[data-testid="files-add"]').click();
      await expect(page.locator('[data-testid="files-index"]')).toBeChecked();
      await page.locator('[data-act="add-text"]').click();
      const form = page.locator('[data-testid="files-addtext"]');
      await expect(page.locator('[data-testid="addtext-content"]')).toBeFocused();
      await page.locator('[data-testid="addtext-content"]').fill(URL_TEXT);
      await expect(page.locator('[data-testid="addtext-name"]')).toHaveValue(NAME);
      if (phone) {
        for (const id of ["addtext-save", "addtext-close", "addtext-name", "addtext-content"]) {
          expect((await page.locator(`[data-testid="${id}"]`).boundingBox())?.height ?? 0, id).toBeGreaterThanOrEqual(43.5);
        }
      }
      // The form itself must not overflow its container (the desktop page's own width is not this unit's).
      expect(await form.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
      await page.locator('[data-testid="addtext-save"]').click();

      await expect.poll(() => wire.uploads.length).toBe(1);
      expect(wire.uploads[0].url).toContain(`name=${NAME}`);
      expect(wire.uploads[0].url).toContain("index=1");
      expect(wire.uploads[0].body).toBe(`${URL_TEXT}\n`);
      await expect.poll(() => wire.pastes).toEqual([{ text: `@${uploaded(1, NAME).path as string} ` }]);
      await expect(form).toHaveCount(0);
      // On the phone the sheet gave way to the prompt.
      if (phone) await reopenSheet(page);
      await expect(sentRow(page)).toHaveCount(1);
      await expect(sentRow(page)).toContainText(NAME);
      await expect(sentRow(page)).toHaveAttribute("data-state", "sent");
      expect(wire.outbound).toEqual([]);
    });
  });
}
