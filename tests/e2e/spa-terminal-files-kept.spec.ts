import { test, expect, type Page } from "./test";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, answer, expectTouch, file, layer, listing, nameOf, openFiles, openProject, sentRow, storedAs, uploaded } from "./fixtures/files-tab";

// FXKEPT — a file of the project kept in kb, and a file kb kept added to a terminal. /ls, /files/keep, /files/kept
// (the list), /kept/{id} (the stored original), /files (upload) and /paste are mocked with synthetic names and bytes.
// Keep asks once; after a reload the choice about searching is remembered; "From kb" sends the kept bytes into the
// terminal and the pasted text is the runner path (no Enter). CHROMIUM only.

const NAME = "my out.txt";
// The runner stores a file under a name without spaces.
const SHORT = "my-out.txt";
const LIST_URL = /\/api\/terms\/files\/kept(\?|$)/;

interface Wire {
  keeps: unknown[];
  uploads: { url: string; body: string; intent: string | undefined }[];
  pastes: unknown[];
}

const item = (id: string): Record<string, unknown> => ({ id, name: NAME, size: 5, kept_at: 1_700_000_000, term_id: TERM_ID, mime: "text/plain", sha256: "0".repeat(64), stub_rel: `u/${id}.html`, indexed: true });

/** Stub every route the flow touches; the kept list grows with each Keep. */
async function stub(page: Page, before: Record<string, unknown>[] = []): Promise<Wire> {
  const wire: Wire = { keeps: [], uploads: [], pastes: [] };
  const kept = [...before];
  await page.route(LIST_URL, (route) => route.fulfill(answer({ items: kept, next_cursor: null, kb: "files" })));
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const q = new URL(route.request().url()).searchParams;
    if (q.get("recent") === "1") return route.fulfill(answer({ since_unix: 0, entries: [], truncated: false, skipped: 0 }));
    if (q.get("root") === "up") return route.fulfill(answer(listing("up", "/run/synthetic/up", wire.uploads.length > 0 ? [file(storedAs(1, SHORT), 1, 5)] : [])));
    return route.fulfill(answer(listing("cwd", "/work/synthetic", [file(NAME, 60, 5)])));
  });
  await page.route(`**/api/terms/${TERM_ID}/file?*`, (route) => route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Length": "5" }, body: "hello" }));
  await page.route(`**/api/terms/${TERM_ID}/files/keep`, async (route) => {
    wire.keeps.push(route.request().postDataJSON());
    kept.unshift(item("kid1"));
    await route.fulfill(answer({ name: NAME, bytes: 5, sha256: "0".repeat(64), kb: { status: "stored", reason: null, id: "kid1", stub_rel: "u/kid1.html", created: true, inlined: true } }));
  });
  await page.route(`**/api/terms/${TERM_ID}/kept/*`, (route) => route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Length": "5" }, body: "hello" }));
  await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
    const r = route.request();
    wire.uploads.push({ url: r.url(), body: (r.postDataBuffer() ?? Buffer.alloc(0)).toString("utf8"), intent: r.headers()["x-kb-intent"] });
    await route.fulfill(answer(uploaded(1, SHORT, { status: "stored", reason: null, id: "kid1", stub_rel: "u/kid1.html", created: false })));
  });
  await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
    wire.pastes.push(route.request().postDataJSON());
    await route.fulfill(answer({}));
  });
  return wire;
}

/** Opens the one file of the project and presses Keep in kb; the question is there then. */
async function askKeep(page: Page): Promise<ReturnType<Page["getByRole"]>> {
  await openProject(page);
  await nameOf(page.locator('[data-testid="files-entry"]')).click();
  await layer(page).getByRole("button", { name: "Keep in kb" }).click();
  const ask = page.getByRole("dialog", { name: `Keep ${NAME} in kb?` });
  await expect(ask).toBeVisible();
  return ask;
}

async function openFromKb(page: Page): Promise<void> {
  await page.locator('[data-testid="files-add"]').click();
  await page.locator('[data-act="add-kb"]').click();
  await expect(page.locator('[data-testid="files-from-kb"]')).toBeVisible();
}

test.describe("FXKEPT Keep in kb, and From kb (desktop)", () => {
  test("keep, reload, and add it from kb", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admitFiles(page, true);
    const wire = await stub(page);
    await openFiles(page, { list: "sent" });

    const ask = await askKeep(page);
    await ask.locator('[data-testid="files-keep-index"]').check();
    await ask.getByRole("button", { name: "Keep in kb" }).click();
    await expect.poll(() => wire.keeps).toEqual([{ path: NAME, root: "cwd", index: true }]);
    // The button is the way to the copy now.
    await expect(layer(page).getByRole("link", { name: "Page of my out.txt in kb" })).toHaveAttribute("href", "/a/files/u/kid1.html");

    // Reload: the choice about searching is remembered, and nothing is kept by asking.
    await page.reload();
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    const again = await askKeep(page);
    await expect(again.locator('[data-testid="files-keep-index"]')).toBeChecked();
    await again.getByRole("button", { name: "Cancel" }).click();
    expect(wire.keeps).toHaveLength(1);
    await page.locator('[data-testid="files-project-close"]').click();

    await openFromKb(page);
    const row = page.locator('[data-testid="kept-row"]');
    await expect(row).toHaveCount(1);
    await expect(row).toContainText(NAME);
    await expect(row).toContainText("This terminal");
    // The name filter works over the loaded rows.
    await page.locator('[data-testid="kept-filter"]').fill("zzz");
    await expect(row).toHaveCount(0);
    await page.locator('[data-testid="kept-filter"]').fill("OUT");
    await expect(row).toHaveCount(1);

    // Add: the kept bytes go up unchanged, with indexing off.
    await row.getByRole("button", { name: `Add ${NAME}` }).click();
    await expect.poll(() => wire.uploads.length).toBe(1);
    expect(wire.uploads[0].body).toBe("hello");
    expect(wire.uploads[0].url).toContain("name=my%20out.txt");
    expect(wire.uploads[0].url).not.toContain("index=1");
    expect(wire.uploads[0].intent).toBe("terminal");
    expect(wire.keeps).toHaveLength(1);

    // Written on the prompt by itself, one line, no Enter; the layer is gone and the file has its row.
    await expect.poll(() => wire.pastes).toEqual([{ text: `@${uploaded(1, SHORT).path as string} ` }]);
    await expect(page.locator('[data-testid="files-from-kb"]')).toHaveCount(0);
    await expect(sentRow(page)).toHaveCount(1);
    // By the name it had, as a file that is sent.
    await expect(sentRow(page)).toContainText(NAME);
  });

  test("FLOORS3: a fresh profile keeps with the index box unchecked and sends index:false", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admitFiles(page, true);
    const wire = await stub(page);
    await openFiles(page);
    const ask = await askKeep(page);
    await expect(ask.locator('[data-testid="files-keep-index"]')).not.toBeChecked();
    await ask.getByRole("button", { name: "Keep in kb" }).click();
    await expect.poll(() => wire.keeps).toEqual([{ path: NAME, root: "cwd", index: false }]);
  });
});

test.describe("FXKEPT From kb (phone)", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("the layer fills the screen with 44 px targets", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admitFiles(page, true);
    await stub(page, [item("kid1")]);
    await openFiles(page, { phone: true, list: "sent" });
    await openFromKb(page);
    const box = page.locator('[data-testid="files-from-kb"]');
    await expect(box.locator('[data-testid="kept-row"]')).toHaveCount(1);
    // Close, the row and its Add.
    await expectTouch(box, 360, 3);
    expect((await box.locator('[data-testid="kept-filter"]').boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    expect(await box.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
  });
});
