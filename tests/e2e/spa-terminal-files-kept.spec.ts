import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// FXKEPT — "Kept in kb" in the Files tab. /ls, /files/keep, /files/kept (the
// list), /kept/{id} (the stored original), /files (upload) and /paste are
// mocked with synthetic names and bytes. Keep a working-tree file, see it
// listed, reload, see it listed again with the index choice remembered, and
// send it back into the terminal: the upload body is the kept bytes and the
// pasted text is the runner path (no Enter); from then on it is listed as attached. CHROMIUM only.

const NAME = "my out.txt";
// The runner stores a file under a name without spaces, the first digits of its hash before it.
const STORED = "000000000000-my-out.txt";
const RUNNER_PATH = `/run/synthetic/up/${STORED}`;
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
  keeps: unknown[];
  uploads: { url: string; body: string; intent: string | undefined }[];
  pastes: unknown[];
  kept: Record<string, unknown>[];
}

/** Stub every route the flow touches; `kept` is the stateful list. */
async function stub(page: Page, kept: Record<string, unknown>[] = []): Promise<Wire> {
  const wire: Wire = { keeps: [], uploads: [], pastes: [], kept: [...kept] };
  await page.route(LIST_URL, (route) =>
    route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ items: wire.kept, next_cursor: null, kb: "files" }) }),
  );
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const up = new URL(route.request().url()).searchParams.get("root") === "up";
    if (up && wire.uploads.length === 0) {
      return route.fulfill({ status: 404, contentType: "application/problem+json", body: JSON.stringify({ type: "urn:kb:errors:terminal-not-found", title: "Not Found", status: 404, detail: "no such file or directory" }) });
    }
    return route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        root: up ? "up" : "cwd",
        dir: up ? "/run/synthetic/up" : "/work/synthetic",
        entries: [{ name: up ? STORED : NAME, kind: "file", bytes: 5, mtime_unix: 1_700_000_000, hidden: false }],
        truncated: false,
        skipped: 0,
      }),
    });
  });
  await page.route(`**/api/terms/${TERM_ID}/files/keep`, async (route) => {
    wire.keeps.push(route.request().postDataJSON());
    wire.kept.unshift(item("kid1"));
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ name: NAME, bytes: 5, sha256: "0".repeat(64), kb: { status: "stored", reason: null, id: "kid1", stub_rel: "u/kid1.html", created: true, inlined: true } }),
    });
  });
  await page.route(`**/api/terms/${TERM_ID}/kept/*`, (route) =>
    route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Length": "5" }, body: "hello" }),
  );
  await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
    const r = route.request();
    wire.uploads.push({ url: r.url(), body: (r.postDataBuffer() ?? Buffer.alloc(0)).toString("utf8"), intent: r.headers()["x-kb-intent"] });
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        path: RUNNER_PATH,
        name: NAME,
        bytes: 5,
        kind: "text",
        sha256: "0".repeat(64),
        mime: null,
        kb: { status: "stored", reason: null, id: "kid1", stub_rel: "u/kid1.html", created: false, inlined: null },
      }),
    });
  });
  await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
    wire.pastes.push(route.request().postDataJSON());
    await route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
  });
  return wire;
}

function item(id: string): Record<string, unknown> {
  return { id, name: NAME, size: 5, kept_at: 1_700_000_000, term_id: TERM_ID, mime: "text/plain", sha256: "0".repeat(64), stub_rel: `u/${id}.html`, indexed: true };
}

test.describe("FXKEPT Kept in kb (desktop)", () => {
  test("keep, reload, listed, and send back into the terminal", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const wire = await stub(page);

    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    await expect(page.getByText("Nothing kept in kb yet")).toBeVisible();
    await page.getByText("Browse folders", { exact: true }).click();

    // Keep with the index box ticked; the new row appears without a reload.
    await page.locator('[data-testid="files-keep-index"]').check();
    await page.locator('[data-testid="files-entry"]').getByText("Keep in kb").click();
    await expect.poll(() => wire.keeps.length).toBe(1);
    expect(wire.keeps[0]).toEqual({ path: NAME, root: "cwd", index: true });
    await expect(page.locator('[data-testid="kept-row"]')).toHaveCount(1);

    // Reload: still listed, and the index choice is remembered.
    await page.reload();
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    const row = page.locator('[data-testid="kept-row"]');
    await expect(row).toHaveCount(1);
    await expect(row).toContainText(NAME);
    await expect(row.locator('[data-testid="kept-origin"]')).toHaveText("From: This terminal");
    // A reload closes the fold.
    await expect(page.locator('[data-testid="files-keep-index"]')).toHaveCount(0);
    await page.getByText("Browse folders", { exact: true }).click();
    await expect(page.locator('[data-testid="files-keep-index"]')).toBeChecked();

    // Page in kb is the stub permalink.
    await expect(row.getByText("Page in kb")).toHaveAttribute("href", "/a/files/u/kid1.html");

    // The name filter works over the loaded rows.
    await page.locator('[data-testid="kept-filter"]').fill("zzz");
    await expect(row).toHaveCount(0);
    await page.locator('[data-testid="kept-filter"]').fill("OUT");
    await expect(row).toHaveCount(1);

    // Send to this terminal: the kept bytes go up unchanged, with indexing off.
    await row.getByText("Send to this terminal").click();
    await expect.poll(() => wire.uploads.length).toBe(1);
    expect(wire.uploads[0].body).toBe("hello");
    expect(wire.uploads[0].url).toContain("name=my%20out.txt");
    expect(wire.uploads[0].url).not.toContain("index=1");
    expect(wire.uploads[0].intent).toBe("terminal");
    expect(wire.keeps).toHaveLength(1);

    // Written on the prompt by itself, one line, no Enter. It is attached to this terminal now, and listed once.
    await expect.poll(() => wire.pastes).toEqual([{ text: `@${RUNNER_PATH} ` }]);
    await expect(row).toHaveCount(0);
    const attached = page.locator('[data-testid="attached-row"]');
    await expect(attached.locator('[data-act="name"]')).toHaveText("my-out.txt");
    await attached.getByText("Put on the prompt").click();
    await expect.poll(() => wire.pastes.length).toBe(2);
    expect(wire.pastes[1]).toEqual(wire.pastes[0]);
  });

  test("FLOORS3: a fresh profile keeps with the index box unchecked and sends index:false", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const wire = await stub(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
    await page.getByText("Browse folders", { exact: true }).click();
    await expect(page.locator('[data-testid="files-keep-index"]')).not.toBeChecked();
    await page.locator('[data-testid="files-entry"]').getByText("Keep in kb").click();
    await expect.poll(() => wire.keeps.length).toBe(1);
    expect(wire.keeps[0]).toEqual({ path: NAME, root: "cwd", index: false });
  });
});

test.describe("FXKEPT Kept in kb (phone)", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("the section sits in the sheet's Files tab with 44 px targets", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    await stub(page, [item("kid1")]);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
    await page.locator('[data-testid="term-tab-files"]').click();
    const row = page.locator('[data-testid="kept-row"]');
    await expect(row).toHaveCount(1);
    for (const target of [
      page.locator('[data-testid="kept-filter"]'),
      page.locator('[data-testid="files-refresh-all"]'),
      row.locator('[data-act="kept-download"]'),
      row.locator('[data-act="kept-open"]'),
      row.locator('[data-act="kept-send"]'),
    ]) {
      const box = await target.boundingBox();
      expect(box, "target is laid out").not.toBeNull();
      expect(box!.height).toBeGreaterThanOrEqual(43.5);
      expect(box!.width).toBeGreaterThanOrEqual(43.5);
    }
    const rail = await page.locator('[data-testid="files-rail"]').boundingBox();
    const rowBox = await row.boundingBox();
    expect(rowBox!.x + rowBox!.width).toBeLessThanOrEqual(rail!.x + rail!.width + 1);
  });
});
