import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// FILELINK — "Add link or text" in the Files tab. /files (upload), the kept
// list and /ls are mocked with synthetic values. A pasted URL is saved as a
// small text file through the existing upload route: the request carries
// name=link-<host>.url.txt, index=1 and the URL as the body; the form says
// "Saved" and the file is listed as attached to this terminal, and so not once
// more among the kept ones. The URL is never requested. Run at a desktop and a phone width. CHROMIUM only.

const URL_TEXT = "https://example.com/a?b=1";
const NAME = "link-example.com.url.txt";
const LIST_URL = /\/api\/terms\/files\/kept(\?|$)/;

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    // The kept list is asked for only of a daemon that says it has a files corpus.
    const terminal = { ...(j.terminal as object | null), files: { kb: "files", federated: false } };
    await route.fulfill({ response: res, json: { ...j, terminal, terminal_admitted: true } });
  });
}

interface Wire {
  uploads: { url: string; body: string }[];
  outbound: string[];
}

async function stub(page: Page): Promise<Wire> {
  const wire: Wire = { uploads: [], outbound: [] };
  const kept: Record<string, unknown>[] = [];
  page.on("request", (r) => {
    if (new URL(r.url()).hostname.endsWith("example.com")) wire.outbound.push(r.url());
  });
  await page.route(LIST_URL, (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ items: kept, next_cursor: null, kb: "files" }) }),
  );
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const up = new URL(route.request().url()).searchParams.get("root") === "up";
    const entries = up && kept.length > 0 ? [{ name: `000000000000-${NAME}`, kind: "file", bytes: 26, mtime_unix: 1_700_000_000, hidden: false }] : [];
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ root: up ? "up" : "cwd", dir: up ? "/run/synthetic/up" : "/work/synthetic", entries, truncated: false, skipped: 0 }),
    });
  });
  await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
    const r = route.request();
    wire.uploads.push({ url: r.url(), body: (r.postDataBuffer() ?? Buffer.alloc(0)).toString("utf8") });
    kept.unshift({ id: "kid1", name: NAME, size: 26, kept_at: 1_700_000_000, term_id: TERM_ID, mime: "text/plain", sha256: "0".repeat(64), stub_rel: "u/kid1.html", indexed: true });
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        path: `/run/synthetic/up/${NAME}`,
        name: NAME,
        bytes: 26,
        kind: "text",
        sha256: "0".repeat(64),
        mime: null,
        kb: { status: "stored", reason: null, id: "kid1", stub_rel: "u/kid1.html", created: true, inlined: true },
      }),
    });
  });
  return wire;
}

for (const [label, width, height] of [["desktop", 1280, 720], ["phone", 390, 844]] as const) {
  test.describe(`FILELINK Add link or text (${label})`, () => {
    test.use({ hasTouch: width < 600, isMobile: width < 600 });
    test("saves a pasted URL as text through the upload route", async ({ page }) => {
      await page.setViewportSize({ width, height });
      await installFakeTerminal(page, { total: 300, seedLines: 100 });
      await admit(page);
      const wire = await stub(page);

      await page.goto(`${BASE}/term/${TERM_ID}`);
      if (width < 600) await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
      await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });

      await page.getByText("Add link or text", { exact: true }).click();
      await page.locator('[data-testid="addtext-content"]').fill(URL_TEXT);
      await expect(page.locator('[data-testid="addtext-name"]')).toHaveValue(NAME);
      await page.locator('[data-testid="addtext-save"]').click();

      await expect.poll(() => wire.uploads.length).toBe(1);
      expect(wire.uploads[0].url).toContain(`name=${NAME}`);
      expect(wire.uploads[0].url).toContain("index=1");
      expect(wire.uploads[0].body).toBe(`${URL_TEXT}\n`);
      await expect(page.locator('[data-testid="addtext-status"]')).toHaveText("Saved");
      await expect(page.locator('[data-testid="files-upload-list"]')).toContainText("uploaded");
      await expect(page.locator('[data-testid="attached-row"]').getByText("Put on the prompt")).toBeVisible();
      await expect(page.locator('[data-testid="kept-row"]')).toHaveCount(0);
      expect(wire.outbound).toEqual([]);
      if (width < 600) {
        for (const sel of ['[data-testid="addtext-save"]', '[data-testid="addtext-index"]', '[data-testid="addtext-content"]']) {
          const box = await page.locator(sel).locator(sel.includes("index") ? "xpath=ancestor::label" : "xpath=.").boundingBox();
          expect(box?.height ?? 0).toBeGreaterThanOrEqual(44);
        }
      }
      // The section itself must not overflow its container (the desktop page's own width is not this unit's).
      expect(await page.locator('[data-testid="files-addtext"]').evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
    });
  });
}
