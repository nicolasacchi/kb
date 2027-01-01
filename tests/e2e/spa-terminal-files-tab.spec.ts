import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, chooseList, expectTouch, forYouRow, layer, nameOf, openFiles, openProject, project, sentRow } from "./fixtures/files-tab";
import { quadPng } from "./spa-terminal-gfx-lib";

// FILESTAB - one file of the Files tab: a document of the session, a file the agent wrote, a file he sent. Each opens
// where one stands, and closing it comes back to its row. The two lists are in `spa-terminal-files-two-lists.spec.ts`. Every read is mocked with synthetic names and bytes.
// CHROMIUM only. On the phone Back is the page's own `history.back()` with CloseWatcher taken away (what the swipe does
// on iOS); a real phone is still to be tried by hand.

const NOW = Math.floor(Date.now() / 1000);
const json = (body: unknown, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
const listing = (root: string, dir: string, entries: unknown[]) => ({ root, dir, entries, truncated: false, skipped: 0 });
const file = (name: string, ago = 60) => ({ name, kind: "file", bytes: 40, mtime_unix: NOW - ago, hidden: false });
const LONG = "a-rather-long-file-name-without-any-place-to-break-it-in-the-middle-of-the-row.md";

async function stub(page: Page, harness = "claude"): Promise<{ reads: { url: string; intent: string | undefined }[] }> {
  const wire = { reads: [] as { url: string; intent: string | undefined }[] };
  await installFakeTerminal(page, { total: 300, seedLines: 100, harness, fileDelete: true });
  await admitFiles(page, true);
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
  const iso = (ago: number): string => new Date((NOW - ago) * 1000).toISOString();
  const turn = (n: number, role: string, ago: number, items: unknown[]) => ({ id: `t-${String(n).padStart(12, "0")}`, ordinal: n, role, ts: iso(ago), sidechain: false, agent_id: null, items, raw_lines: [n] });
  const wrote = { item: "ToolCall", name: "Write", kind: "other", headline: "", input_view: { kind: "Small", pretty: "" }, result: { preview: "", is_error: false, raw: "" }, unpaired: false, path_for_link: `/synthetic/docs/${LONG}` };
  await page.route(`**/api/sessions/${SID}/view*`, (route) => {
    if (new URL(route.request().url()).searchParams.get("fields") !== "turns") return route.fallback();
    const turns = [turn(1, "human", 120, [{ item: "Prose", text: "write it down" }]), turn(2, "assistant", 50, [wrote, { item: "Prose", text: `It is in docs/${LONG}.` }])];
    return route.fulfill(json({ grammar: "session-view/1", session_id: SID, turns }));
  });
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

/** The file the agent wrote and named. */
const written = (page: Page) => forYouRow(page).filter({ hasText: LONG });

for (const harness of ["claude", "omp"]) {
  test.describe(`FILESTAB on the computer (${harness})`, () => {
    test.beforeEach(async ({ page }) => {
      await page.setViewportSize({ width: 1280, height: 720 });
    });

    test("a draft of the session is listed and opens here, with the way to its page in kb; a memory is not listed", async ({ page }) => {
      await stub(page, harness);
      await openFiles(page, { list: "foryou" });
      await expect(forYouRow(page)).toHaveCount(2);
      await expect(forYouRow(page).filter({ hasText: "Synthetic memory" })).toHaveCount(0);
      const draft = forYouRow(page).filter({ hasText: "Synthetic draft" });
      await expect(draft).toContainText("Draft in kb 12m ago");
      await nameOf(draft).click();
      const link = layer(page).getByRole("link", { name: "Open in kb" });
      await expect(link).toHaveAttribute("href", "/a/notes/handoff/draft.html");
      const opened = page.waitForEvent("popup");
      await link.click();
      await expect.poll(async () => new URL((await opened).url()).pathname).toBe("/a/notes/handoff/draft.html");
      // The terminal stays where it was.
      expect(new URL(page.url()).pathname).toContain(TERM_ID);
    });

    test("a Markdown file the agent wrote opens here, drawn; Escape closes it and nothing else", async ({ page }) => {
      const wire = await stub(page, harness);
      await openFiles(page, { list: "foryou" });
      const name = nameOf(written(page));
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

    test("FILEDELETE the bin of a sent file asks, deletes it, and the row leaves", async ({ page }) => {
      await stub(page, harness);
      let there = true;
      const sent: { url: string; intent: string | undefined }[] = [];
      await page.route(new RegExp(`/api/terms/${TERM_ID}/ls\\?.*root=up`), (route) => route.fulfill(json(listing("up", "/run/synthetic/up", there ? [file("111111111111-notes.txt")] : []))));
      await page.route(`**/api/terms/${TERM_ID}/files/*`, (route) => {
        expect(route.request().method()).toBe("DELETE");
        there = false;
        sent.push({ url: new URL(route.request().url()).pathname, intent: route.request().headers()["x-kb-intent"] });
        return route.fulfill(json({ name: "111111111111-notes.txt", kb: "removed" }));
      });
      await openFiles(page, { list: "sent" });
      const bin = sentRow(page).getByRole("button", { name: "Delete notes.txt" });
      await bin.click();
      const ask = page.getByRole("dialog", { name: "Delete notes.txt?" });
      await expect(ask).toContainText("What " + (harness === "omp" ? "omp" : "Claude") + " has read stays in its conversation.");
      await ask.getByRole("button", { name: "Keep it" }).click();
      await expect(ask).toHaveCount(0);
      expect(sent).toEqual([]);
      await bin.click();
      await ask.getByRole("button", { name: "Delete" }).click();
      await expect(sentRow(page)).toHaveCount(0);
      expect(sent).toEqual([{ url: `/api/terms/${TERM_ID}/files/111111111111-notes.txt`, intent: "terminal" }]);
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
    await chooseList(page, "sent");
    await expect(sentRow(page)).toHaveCount(1);
    await rail.locator('[data-testid="files-add"]').click();
    // The switch, Add and what it opens, the row with its two buttons, the foot.
    await expectTouch(rail, 360, 11);
    await rail.locator('[data-act="add-text"]').click();
    await expectTouch(rail, 360, 11);
    await rail.locator('[data-testid="addtext-close"]').click();
    await openProject(page);
    await expect(project(page).locator('[data-testid="files-entry"]')).toHaveCount(2);
    await expectTouch(project(page), 360, 7);
    await page.locator('[data-testid="files-project-close"]').click();
    await chooseList(page, "foryou");
    await expect(forYouRow(page)).toHaveCount(2);
    await expectTouch(rail, 360, 5);
    // What scrolls is the sheet, not the tab: the foot stands at its bottom, over the rows.
    const wider = await rail.evaluate((el) => {
      let box: Element | null = el;
      while (box !== null && !/auto|scroll/.test(getComputedStyle(box).overflowY)) box = box.parentElement;
      return box === null || box === el ? "the tab itself scrolls" : box.scrollWidth - box.clientWidth;
    });
    expect(wider).toBe(0);
    // Chromium 161 counts the third of a pixel that the sheet's fractional height leaves out.
    await expect(rail.locator('[data-testid="files-all"]')).toBeInViewport({ ratio: 0.99 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);

    await nameOf(written(page)).click();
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
  name: PICTURE,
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
    await page.locator('[data-testid="term-tab-knowledge"]').click();
    await pastePicture(page);
    const card = page.locator('[data-testid="just-attached"]');
    await expect(card.locator("img")).toBeVisible({ timeout: 15_000 });
    expect(await drawn(page, '[data-testid="just-attached"] img')).toBe(640);
    expect(wire.pictures).toEqual(["terminal"]);
    await expect(card).toContainText("shot.png");
    // The tab and the keyboard stay, and the card is whole on the page.
    await expect(page.locator('[data-testid="term-tab-knowledge"]')).toHaveAttribute("aria-selected", "true");
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();
    const box = (await card.boundingBox())!;
    expect(box.y + box.height).toBeLessThanOrEqual(900);
    await card.getByRole("button", { name: "Show in Files" }).click();
    await expect(card).toHaveCount(0);
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();
    const row = sentRow(page).first();
    await expect(row).toBeInViewport();
    await expect(row.locator(".kb-rlist__pic img")).toBeAttached({ timeout: 15_000 });
    await row.getByRole("button", { name: "Open shot.png" }).click();
    await expect(page.getByRole("dialog", { name: "shot.png" }).getByAltText("shot.png")).toBeVisible({ timeout: 15_000 });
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
