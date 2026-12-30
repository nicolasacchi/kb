import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { quadPng } from "./spa-terminal-gfx-lib";

// FILESTAB - the Files tab as one simple list of lists: what the session showed, what changed in its folder, what is
// attached, what is kept, and that a file opens where one stands. Every read is mocked with synthetic names and bytes.
// CHROMIUM only. On the phone Back is the page's own `history.back()` with CloseWatcher taken away (what the swipe does
// on iOS); a real phone is still to be tried by hand.

const NOW = Math.floor(Date.now() / 1000);
const json = (body: unknown, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
const listing = (root: string, dir: string, entries: unknown[]) => ({ root, dir, entries, truncated: false, skipped: 0 });
const file = (name: string, ago = 60) => ({ name, kind: "file", bytes: 40, mtime_unix: NOW - ago, hidden: false });
const LONG = "a-rather-long-file-name-without-any-place-to-break-it-in-the-middle-of-the-row.md";

async function stub(page: Page, harness = "claude"): Promise<{ reads: { url: string; intent: string | undefined }[] }> {
  const wire = { reads: [] as { url: string; intent: string | undefined }[] };
  await installFakeTerminal(page, { total: 300, seedLines: 100, harness });
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    const terminal = { ...(j.terminal as object | null), files: { kb: "files", federated: false } };
    await route.fulfill({ response: res, json: { ...j, terminal, terminal_admitted: true } });
  });
  await page.route("**/api/kbs", (route) => route.fulfill(json([{ name: "notes", path: "/synthetic", doc_count: 1, last_index_at: null, code_url: null }])));
  await page.route(new RegExp(`/api/sessions/${SID}/memories`), (route) =>
    route.fulfill(
      json({
        memories: [
          { id: "d1", kb: "notes", title: "Synthetic draft", path: "/synthetic/handoff/draft.html", source_relative: "handoff/draft.html", mtime_unix: NOW - 720 },
          { id: "m1", kb: "notes", title: "Synthetic memory", path: "/synthetic/m.md", source_relative: "m.md", kb_salience: 0.5 },
        ],
      }),
    ),
  );
  // The page opens in a tab of its own, which the routes of this one do not reach.
  await page.context().route(/\/a\/notes\/handoff\/draft\.html/, (route) => route.fulfill({ status: 200, contentType: "text/html", body: "<h1>The draft</h1>" }));
  await page.route(/\/api\/terms\/files\/kept(\?|$)/, (route) =>
    route.fulfill(
      json({
        items: [{ id: "kid1", name: "kept.txt", size: 40, kept_at: NOW - 7200, term_id: "t-other", session_id: "s-other", mime: "text/plain", sha256: "2".repeat(64), stub_rel: "u/kid1.html", indexed: false }],
        next_cursor: null,
        kb: "files",
      }),
    ),
  );
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const q = new URL(route.request().url()).searchParams;
    if (q.get("recent") === "1") return route.fulfill(json({ since_unix: 0, entries: [{ path: `docs/${LONG}`, name: LONG, bytes: 40, mtime_unix: NOW - 60 }], truncated: false, skipped: 0 }));
    if (q.get("root") === "up") return route.fulfill(json(listing("up", "/run/synthetic/up", [file("111111111111-notes.txt")])));
    return route.fulfill(json(listing("cwd", "/work/synthetic", [{ ...file("docs"), kind: "dir" }, file("out.txt")])));
  });
  await page.route(`**/api/terms/${TERM_ID}/file?*`, (route) => {
    wire.reads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
    return route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Disposition": "attachment" }, body: "# Synthetic title\n\nA **strong** word.\n" });
  });
  return wire;
}

const layer = (page: Page) => page.locator('[data-testid="see-layer"]');
const changed = (page: Page) => page.locator('[data-testid="agent-recent-row"]');

for (const harness of ["claude", "omp"]) {
  test.describe(`FILESTAB on the computer (${harness})`, () => {
    test.beforeEach(async ({ page }) => {
      await page.setViewportSize({ width: 1280, height: 720 });
    });

    test("a draft of the session is listed and opens its page in kb; a memory is not listed", async ({ page }) => {
      await stub(page, harness);
      await page.goto(`${BASE}/term/${TERM_ID}`);
      await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
      const shown = page.locator('[data-testid="shown-row"]');
      await expect(shown).toHaveCount(1);
      await expect(shown).toContainText("notes · draft 12m ago");
      const link = shown.getByRole("link", { name: "Synthetic draft" });
      await expect(link).toHaveAttribute("href", "/a/notes/handoff/draft.html");
      const opened = page.waitForEvent("popup");
      await link.click();
      await expect.poll(async () => new URL((await opened).url()).pathname).toBe("/a/notes/handoff/draft.html");
      // The terminal stays where it was.
      expect(new URL(page.url()).pathname).toContain(TERM_ID);
    });

    test("a Markdown file of the folder opens here, drawn; Escape closes it and nothing else", async ({ page }) => {
      const wire = await stub(page, harness);
      await page.goto(`${BASE}/term/${TERM_ID}`);
      await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
      const name = changed(page).locator('[data-act="name"]');
      await name.click();
      await expect(layer(page).locator("strong")).toHaveText("strong", { timeout: 15_000 });
      expect(wire.reads).toHaveLength(1);
      expect(wire.reads[0].url).toContain(`root=cwd&path=docs%2F${LONG}`);
      expect(wire.reads[0].intent).toBe("terminal");
      await page.keyboard.press("Escape");
      await expect(layer(page)).toHaveCount(0);
      await expect(page.locator('[data-testid="files-rail"]')).toBeVisible();
      await expect(name).toBeFocused();
    });
  });
}

test.describe("FILESTAB on a phone", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("every control is 44 px and nothing is wider than the page; Back closes the open file, then the sheet", async ({ page }) => {
    await page.addInitScript(() => {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    });
    await stub(page);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
    await page.locator('[data-testid="term-tab-files"]').click();
    const rail = page.locator('[data-testid="files-rail"]');
    await expect(rail.locator('[data-testid="kept-row"]')).toHaveCount(1);
    await expect(rail.locator('[data-testid="attached-row"]')).toHaveCount(1);
    await expect(rail.locator('[data-testid="shown-row"]')).toHaveCount(1);
    await rail.getByText("Browse folders", { exact: true }).click();
    await rail.getByText("Add link or text", { exact: true }).click();
    await expect(rail.locator('[data-testid="files-entry"]')).toHaveCount(2);

    const controls = rail.locator('button, a, summary, label, textarea, input:not([type="checkbox"]):not([hidden])');
    const n = await controls.count();
    expect(n).toBeGreaterThan(20);
    for (let i = 0; i < n; i += 1) {
      const el = controls.nth(i);
      const what = (await el.evaluate((e) => e.outerHTML)).slice(0, 120);
      const box = (await el.boundingBox())!;
      expect(box, what).not.toBeNull();
      expect(box.height, what).toBeGreaterThanOrEqual(43.5);
      expect(box.x + box.width, what).toBeLessThanOrEqual(361);
    }
    expect(await rail.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);

    await changed(page).locator('[data-act="name"]').click();
    await expect(layer(page).locator("strong")).toHaveText("strong", { timeout: 15_000 });
    const sheet = page.locator('[data-testid="term-sheet"]');
    await page.evaluate(() => history.back());
    await expect(layer(page)).toHaveCount(0);
    // A close of the sheet would come one step later.
    await page.waitForTimeout(300);
    await expect(sheet).toHaveAttribute("data-open", "1");
    await page.evaluate(() => history.back());
    await expect(sheet).toHaveAttribute("data-open", "0");
    expect(new URL(page.url()).pathname).toContain(TERM_ID);
  });
});

// PICPREVIEW - a picture that was just uploaded can be seen without opening the Files tab.
const PICTURE = "222222222222-shot.png";
const uploaded = {
  path: `/run/synthetic/up/${PICTURE}`,
  name: "shot.png",
  bytes: 900,
  kind: "image",
  sha256: "2".repeat(64),
  mime: "image/png",
  kb: { status: "skipped", reason: "not-configured", id: null, stub_rel: null, created: null, inlined: null },
};

/** The upload, and the picture behind its door from then on. */
async function stubPicture(page: Page, harness: string): Promise<{ pictures: (string | undefined)[] }> {
  const wire = { pictures: [] as (string | undefined)[] };
  let there = false;
  await stub(page, harness);
  await page.route(`**/api/terms/${TERM_ID}/files?*`, (route) => {
    there = true;
    return route.fulfill(json(uploaded));
  });
  await page.route(`**/api/terms/${TERM_ID}/paste`, (route) => route.fulfill(json({})));
  await page.route(new RegExp(`/api/terms/${TERM_ID}/ls\\?.*root=up`), (route) =>
    route.fulfill(json(listing("up", "/run/synthetic/up", [file("111111111111-notes.txt"), ...(there ? [{ ...file(PICTURE, 1), bytes: 900 }] : [])]))),
  );
  await page.route(new RegExp(`/api/terms/${TERM_ID}/file\\?.*shot\\.png`), (route) => {
    wire.pictures.push(route.request().headers()["x-kb-intent"]);
    return route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Disposition": "attachment" }, body: quadPng(640, 360) });
  });
  return wire;
}

/** Paste a picture into the terminal; its bytes are the ones the door gives back. */
const pastePicture = (page: Page): Promise<void> =>
  page.evaluate(() => {
    const ta = document.querySelector<HTMLElement>('[data-testid="kb-terminal"] .xterm-helper-textarea')!;
    ta.focus();
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(900)], "shot.png", { type: "image/png" }));
    ta.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  });

const drawn = (page: Page, sel: string) => page.locator(sel).evaluate((e) => (e as HTMLImageElement).naturalWidth);

for (const harness of ["claude", "omp"]) {
  test(`PICPREVIEW on the computer (${harness}): the picture is on the panel at once, and whole in the Files tab`, async ({ page }) => {
    await page.setViewportSize({ width: 1600, height: 900 });
    const wire = await stubPicture(page, harness);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await page.locator('[data-testid="term-tab-board"]').click();
    await pastePicture(page);
    const card = page.locator('[data-testid="just-attached"]');
    await expect(card.locator("img")).toBeVisible({ timeout: 15_000 });
    expect(await drawn(page, '[data-testid="just-attached"] img')).toBe(640);
    expect(wire.pictures).toEqual(["terminal"]);
    await expect(card).toContainText("shot.png");
    // The tab and the keyboard stay, and the card is whole on the page.
    await expect(page.locator('[data-testid="term-tab-board"]')).toHaveAttribute("aria-selected", "true");
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();
    const box = (await card.boundingBox())!;
    expect(box.y + box.height).toBeLessThanOrEqual(900);
    await card.getByRole("button", { name: "Show in Files" }).click();
    await expect(card).toHaveCount(0);
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();
    const row = page.locator('[data-testid="attached-row"]').first();
    const whole = row.getByRole("button", { name: "Large view of shot.png" });
    await expect(whole).toBeInViewport();
    expect((await whole.boundingBox())!.height).toBeCloseTo(160, 0);
    await whole.click();
    await expect(page.getByRole("dialog", { name: "Picture" }).getByAltText("shot.png")).toBeVisible();
  });
}

test.describe("PICPREVIEW on a phone", () => {
  test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

  test("the picture stands in the dock where the upload was shown; its close is 44 px", async ({ page }) => {
    await stubPicture(page, "claude");
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator('[data-testid="kb-drive"]')).toBeVisible({ timeout: 30_000 });
    await page.locator('[data-testid="kb-drive"] input[type="file"]').first().setInputFiles({ name: "shot.png", mimeType: "image/png", buffer: quadPng(640, 360) });
    const line = page.locator('[data-testid="kb-drive"] [data-testid="just-attached-line"]');
    await expect(line.locator("img")).toBeVisible({ timeout: 15_000 });
    await expect(line).toContainText("shot.png");
    const close = line.getByRole("button", { name: "Close the preview" });
    const box = (await close.boundingBox())!;
    expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(43.5);
    expect(box.x + box.width).toBeLessThanOrEqual(361);
    expect((await line.boundingBox())!.height).toBeLessThanOrEqual(55);
    await close.tap();
    await expect(line).toHaveCount(0);
  });
});
