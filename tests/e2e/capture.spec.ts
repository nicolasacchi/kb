import { test, expect, type Page } from "@playwright/test";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PORT } from "./helpers";

// U6 (v0.25 quick capture) — end-to-end SPA capture flow: palette → the
// "Capture file…" command → CaptureSheet (picker/kb/sanitize) → multipart
// POST → success toast → watcher/SSE-driven indexing → the artifact lands
// in the gallery carrying its capture-time provenance (`kb-category:
// capture`, `kb-tags: source:upload, from:spa, …`).
//
// Mirrors zz-live-fs.spec.ts's "mutate the watched corpus, poll without a
// reload" pattern, but drives the write through the SPA's own upload path
// (multipart POST) rather than touching the filesystem directly. Fixtures
// are written to an OS tmp dir at test time (deterministic, no repo
// fixtures to keep in sync) and never cleaned up — same non-cleanup stance
// as zz-live-fs's own corpus writes; the daemon + its tmp KB_HOME are torn
// down wholesale by global-teardown.ts at the end of the run.

const BASE = `http://127.0.0.1:${PORT}`;
const FIXTURE_DIR = mkdtempSync(join(tmpdir(), "kb-e2e-capture-"));

/** Collect the paths of `watch.create` events in canon from now on. Only the
 *  live watcher sends that type for a new file. A reconcile pass sends
 *  `watch.modify`, so it cannot stand in for the watcher here. */
async function collectWatchCreates(): Promise<{ paths: string[]; stop: () => void }> {
  const ac = new AbortController();
  const res = await fetch(`${BASE}/api/events?types=watch.create&filter=kb:canon`, {
    signal: ac.signal,
  });
  if (!res.ok || !res.body) throw new Error(`event stream failed: ${res.status}`);
  const reader = res.body.getReader();
  const paths: string[] = [];
  void (async () => {
    const dec = new TextDecoder();
    let buf = "";
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        buf += dec.decode(value, { stream: true });
        const lines = buf.split("\n");
        buf = lines.pop() ?? "";
        for (const line of lines) {
          if (!line.startsWith("data:")) continue;
          const path = JSON.parse(line.slice(5)).payload?.path;
          if (path) paths.push(path);
        }
      }
    } catch {
      // stopped
    }
  })();
  return { paths, stop: () => ac.abort() };
}

async function openCmdk(page: Page): Promise<void> {
  // Click the topbar button rather than press Ctrl+K — Playwright's
  // synthetic keystroke doesn't reliably reach window-level keydown
  // handlers in headless chromium (spa-cmdk.spec.ts precedent).
  await page.getByRole("button", { name: /open search/i }).click();
  await expect(page.getByRole("dialog", { name: "search" })).toBeVisible();
}

async function openCaptureSheet(page: Page): Promise<void> {
  await openCmdk(page);
  // Command palette shows all built-in commands when the query is empty.
  await page.getByRole("option", { name: /Capture file/ }).click();
  await expect(
    page.getByRole("dialog", { name: "capture files" }),
  ).toBeVisible();
}

test.describe("quick capture (U6)", () => {
  test.beforeAll(async () => {
    // The structure snapshots of phone2-desktop-dom.spec.ts, which runs later
    // on the same corpus, count this document. Title Case like every other
    // fixture: the server sorts titles by byte, spa-views.spec.ts by locale.
    const form = new FormData();
    form.append(
      "files",
      new Blob(["# Capture Warmup\n\nThe first capture of the run.\n"], {
        type: "text/markdown",
      }),
      "capture-warmup.md",
    );
    const resp = await fetch(`${BASE}/api/kb/canon/capture`, {
      method: "POST",
      body: form,
    });
    expect(resp.ok, `capture failed: ${resp.status}`).toBe(true);
    const body = (await resp.json()) as { items: { id: string }[] };
    // The watcher reports a file in a folder that did not exist before, too.
    // Well below the 60 s after which a reconcile pass would find it.
    await expect
      .poll(
        async () =>
          (await fetch(`${BASE}/api/kb/canon/artifact/${body.items[0]?.id}`))
            .status,
        { message: "the capture was not indexed", timeout: 20_000 },
      )
      .toBe(200);
  });

  test("capturing a markdown file toasts success and indexes into the canon gallery with the capture category + provenance tag", async ({
    page,
  }) => {
    const stamp = Date.now();
    const title = `Capture E2E Markdown ${stamp}`;
    const fixture = join(FIXTURE_DIR, `capture-md-${stamp}.md`);
    writeFileSync(
      fixture,
      `# ${title}\n\nBody text written by capture.spec.ts to exercise the quick-capture upload path.\n`,
      "utf-8",
    );

    await page.goto(`${BASE}/`);
    // Gallery is live (a known canon card is visible), and give the SSE
    // stream a beat to subscribe before triggering an indexing event —
    // otherwise the artifact.indexed frame can fire before the browser is
    // listening (zz-live-fs precedent).
    await expect(
      page.locator(".kb-card").getByRole("link", { name: /Visualizing the Borrow Checker/ }),
    ).toBeVisible();
    await page.waitForTimeout(1500);

    await openCaptureSheet(page);
    await page
      .locator('[data-testid="capture-file-input"]')
      .setInputFiles(fixture);
    await page.locator('[data-testid="capture-kb"]').selectOption("canon");
    await page.locator('[data-testid="capture-tags"]').fill("e2e-capture");
    const created = await collectWatchCreates();
    const respPromise = page.waitForResponse(
      (r) =>
        r.url().endsWith("/api/kb/canon/capture") &&
        r.request().method() === "POST",
    );
    await page.locator('[data-testid="capture-submit"]').click();
    const body = (await (await respPromise).json()) as {
      items: { source_relative: string }[];
    };
    const rel = body.items[0]?.source_relative;
    expect(rel, "capture response should include the path").toBeTruthy();

    // Success toast names the RESOLVED title — the fixture's own H1, not
    // the (left-blank) sheet title field; capture preserves the uploaded
    // content's authored title and only steers the filename with it.
    await expect(
      page.locator('[data-kb-toast="ok"]').filter({ hasText: title }),
    ).toBeVisible({ timeout: 10_000 });
    // The sheet closes itself on a successful submit.
    await expect(
      page.getByRole("dialog", { name: "capture files" }),
    ).toHaveCount(0);

    // Poll the gallery — no reload, the watcher/SSE path populates the
    // card once indexing completes (generous timeout).
    const card = page.getByRole("link", { name: new RegExp(title) });
    await expect(card).toBeVisible({ timeout: 20_000 });
    // A reconcile pass may have been what indexed it, so the watcher has to
    // have found it too.
    await expect
      .poll(() => created.paths.some((p) => p.endsWith(`/${rel}`)), {
        message: "the watcher never reported the captured file",
        timeout: 20_000,
      })
      .toBe(true);
    created.stop();

    await card.click();
    await expect(
      page.getByRole("navigation", { name: "artifact context" }),
    ).toBeVisible();

    // Passport — the category KV is a `capture` deep-link, stamped at
    // write time by kb-core's capture engine (U1).
    const categoryLink = page.locator(
      '.kb-pinsp__passport-line a.kb-pinsp__kv-link[href*="category=capture"]',
    );
    await expect(categoryLink).toBeVisible();

    // Provenance tag `from:spa` is slugified to `from-spa` at index time
    // (parser::slugify_tag) and rendered as a tag chip.
    await expect(
      page.locator(".kb-pinsp__tagchip-link", { hasText: "from-spa" }),
    ).toBeVisible();
  });

  test("the sanitize toggle strips <script>/onclick from the stored + served HTML source", async ({
    page,
    request,
  }) => {
    const stamp = Date.now();
    const title = `Capture E2E Sanitize ${stamp}`;
    const fixture = join(FIXTURE_DIR, `capture-html-${stamp}.html`);
    writeFileSync(
      fixture,
      `<!doctype html><html><head><meta charset="utf-8"><title>${title}</title></head><body><h1>${title}</h1><script>window.__kbCaptureXssProbe = 1;</script><p onclick="window.__kbCaptureXssProbe = 2">click me</p></body></html>`,
      "utf-8",
    );

    await page.goto(`${BASE}/`);
    await expect(
      page.locator(".kb-card").getByRole("link", { name: /Visualizing the Borrow Checker/ }),
    ).toBeVisible();

    await openCaptureSheet(page);
    await page
      .locator('[data-testid="capture-file-input"]')
      .setInputFiles(fixture);
    await page.locator('[data-testid="capture-kb"]').selectOption("canon");
    await page.locator('[data-testid="capture-sanitize"]').check();

    const respPromise = page.waitForResponse(
      (r) =>
        r.url().endsWith("/api/kb/canon/capture") &&
        r.request().method() === "POST",
    );
    await page.locator('[data-testid="capture-submit"]').click();
    const resp = await respPromise;
    const body = (await resp.json()) as { items: { id: string }[] };
    const id = body.items[0]?.id;
    expect(id, "capture response should include an item id").toBeTruthy();

    await expect(
      page.locator('[data-kb-toast="ok"]').filter({ hasText: title }),
    ).toBeVisible({ timeout: 10_000 });

    // The response id is valid pre-index (#27 — same derivation the
    // indexer uses), but the artifact-bytes endpoint 404s until the
    // watcher has actually indexed the file. Poll it directly rather
    // than round-tripping through the gallery — this is exactly the
    // endpoint the SPA's own download control reads (lib/download.ts),
    // so it's "served", not just "stored on disk".
    await expect(async () => {
      const raw = await request.get(`${BASE}/api/kb/canon/artifact/${id}`);
      expect(raw.status()).toBe(200);
    }).toPass({ timeout: 20_000, intervals: [500] });

    const raw = await request.get(`${BASE}/api/kb/canon/artifact/${id}`);
    const text = await raw.text();
    // Sanitize is a CAPTURE-TIME transform (Decision 3) — the stored
    // source IS the sanitized output, so the served bytes never carried
    // the script/handler in the first place.
    expect(text).not.toContain("<script");
    expect(text).not.toContain("onclick=");
    // The sanitize profile keeps ordinary content — the H1 text survives.
    expect(text).toContain(title);
  });
});

// C3 (v0.26 capture ergonomics) — paste-text capture rides the SAME
// files/watcher/SSE pipeline as a picked file (Decision 1: the
// client-synthesized File goes through the `files` multipart field, never
// the share-sheet `text` stub field), plus the two new C2 chrome entry
// points (Header iconbtn on desktop, BottomTabBar button on mobile) both
// raise the identical CaptureSheet the palette command does.
test.describe("capture ergonomics — paste text + chrome entry points (C3)", () => {
  test("pasting markdown text captures it through the file pipeline: provenance tags, no url-stub tag, body round-trips", async ({
    page,
    request,
  }) => {
    const stamp = Date.now();
    const title = `Capture E2E Paste ${stamp}`;
    const pasteBody = `# ${title}\n\nBody text pasted by capture.spec.ts to exercise the paste-text capture path.\n`;

    await page.goto(`${BASE}/`);
    await expect(
      page.locator(".kb-card").getByRole("link", { name: /Visualizing the Borrow Checker/ }),
    ).toBeVisible();

    await openCaptureSheet(page);
    // Title left blank — the synthesized filename falls back to
    // pasteFile.ts's firstLineStem (the pasted H1 with its `#` stripped),
    // and the server resolves that same H1 as the artifact's title — the
    // same "content wins over filename" shape the file-upload test above
    // exercises. Format stays at its "md" default (no radio click).
    await page.locator('[data-testid="capture-text"]').fill(pasteBody);
    await page.locator('[data-testid="capture-kb"]').selectOption("canon");

    const respPromise = page.waitForResponse(
      (r) =>
        r.url().endsWith("/api/kb/canon/capture") &&
        r.request().method() === "POST",
    );
    await page.locator('[data-testid="capture-submit"]').click();
    const resp = await respPromise;
    const body = (await resp.json()) as { items: { id: string }[] };
    const id = body.items[0]?.id;
    expect(id, "capture response should include an item id").toBeTruthy();

    await expect(
      page.locator('[data-kb-toast="ok"]').filter({ hasText: title }),
    ).toBeVisible({ timeout: 10_000 });
    await expect(
      page.getByRole("dialog", { name: "capture files" }),
    ).toHaveCount(0);

    // Poll the gallery — paste rides the same watcher/SSE path a picked
    // file does.
    const card = page.getByRole("link", { name: new RegExp(title) });
    await expect(card).toBeVisible({ timeout: 20_000 });

    await card.click();
    await expect(
      page.getByRole("navigation", { name: "artifact context" }),
    ).toBeVisible();

    const categoryLink = page.locator(
      '.kb-pinsp__passport-line a.kb-pinsp__kv-link[href*="category=capture"]',
    );
    await expect(categoryLink).toBeVisible();
    // Both provenance tags the capture engine stamps on every batch
    // (`build_tag_list`) — this is the one test asserting the paste path
    // stamps the SAME tags a picked file does, not just `from:spa`.
    await expect(
      page.locator(".kb-pinsp__tagchip-link", { hasText: "source-upload" }),
    ).toBeVisible();
    await expect(
      page.locator(".kb-pinsp__tagchip-link", { hasText: "from-spa" }),
    ).toBeVisible();

    // The stored source IS the pasted markdown (through `files` /
    // `stamp_markdown`, not the share-sheet `text` field's
    // `capture_url_stub` snippet path) — the body round-trips and there is
    // no `kind:url-stub` tag anywhere in the stamped output.
    const raw = await request.get(`${BASE}/api/kb/canon/artifact/${id}`);
    const text = await raw.text();
    expect(text).toContain(
      "Body text pasted by capture.spec.ts to exercise the paste-text capture path.",
    );
    expect(text).not.toContain("kind:url-stub");
  });

  test("desktop: header capture button opens the sheet", async ({ page }) => {
    await page.goto(`${BASE}/`);
    await page.locator('.kb-head [data-kb-act="capture"]').click();
    await expect(
      page.getByRole("dialog", { name: "capture files" }),
    ).toBeVisible();
    await page.getByRole("button", { name: "close" }).click();
    await expect(
      page.getByRole("dialog", { name: "capture files" }),
    ).toHaveCount(0);
  });
});
