import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { fileAnswer, installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { pressTermMoreRow } from "./fixtures/term-more";

// FXUI — the Files tab of the terminal's right panel. /files, /ls, /file and
// /paste are mocked (synthetic names and bytes only). Upload a non-image, see
// its row and its path on the prompt, write it again from the attached files (body {text}, no Enter), browse to a file and
// download it (a real download event, the intent header on the request).
// CHROMIUM desktop only.

// The runner puts the first digits of a file's hash before its name.
const STORED = "000000000000-notes.txt";
const RUNNER_PATH = `/run/synthetic/up/${STORED}`;

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

test.describe("FXUI Files tab", () => {
  test("upload a non-image, paste its path, browse and download a file", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const uploads: { url: string; intent: string | undefined }[] = [];
    const pastes: unknown[] = [];
    const downloads: { url: string; intent: string | undefined }[] = [];
    await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
      uploads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          path: RUNNER_PATH,
          name: "notes.txt",
          bytes: 5,
          kind: "text",
          sha256: "0".repeat(64),
          mime: null,
          kb: { status: "skipped", reason: "not-configured", id: null, stub_rel: null, created: null, inlined: null },
        }),
      });
    });
    await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
      pastes.push(route.request().postDataJSON());
      await route.fulfill({ status: 200, contentType: "application/json", body: "{}" });
    });
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      if (new URL(route.request().url()).searchParams.get("root") === "up") {
        const there = uploads.length > 0;
        await route.fulfill({
          status: there ? 200 : 404,
          contentType: "application/json",
          body: JSON.stringify(
            there
              ? { root: "up", dir: "/run/synthetic/up", entries: [{ name: STORED, kind: "file", bytes: 5, mtime_unix: 1_700_000_000, hidden: false }], truncated: false, skipped: 0 }
              : { type: "urn:kb:errors:terminal-not-found", detail: "no such file or directory" },
          ),
        });
        return;
      }
      await route.fulfill({
        status: 200,
        contentType: "application/json",
        body: JSON.stringify({
          root: "cwd",
          dir: "/work/synthetic",
          entries: [{ name: "out.txt", kind: "file", bytes: 5, mtime_unix: 1_700_000_000, hidden: false }],
          truncated: false,
          skipped: 0,
        }),
      });
    });
    await page.route(`**/api/terms/${TERM_ID}/file?*`, async (route) => {
      downloads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
      await route.fulfill({
        status: 200,
        headers: { "Content-Type": "application/octet-stream", "Content-Disposition": 'attachment; filename="out.txt"', "Content-Length": "5" },
        body: "hello",
      });
    });

    await page.goto(`${BASE}/term/${TERM_ID}`);
    await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });

    await expect(page.getByText("Nothing attached yet.")).toBeVisible();
    await page.locator('[data-testid="files-input"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("hello") });
    const row = page.locator('[data-testid="files-upload-row"]');
    await expect(row).toHaveCount(1);
    await expect(row).toHaveAttribute("data-status", "done");
    expect(uploads).toHaveLength(1);
    expect(uploads[0].url).toContain("name=notes.txt");
    expect(uploads[0].url).toContain("index=1");
    expect(uploads[0].intent).toBe("terminal");

    // Written once by itself, a space after it, no Enter; the button writes it again.
    await expect.poll(() => pastes).toEqual([{ text: `@${RUNNER_PATH} ` }]);
    const attached = page.locator('[data-testid="attached-row"]');
    await expect(attached).toHaveCount(1);
    await expect(attached.locator('[data-act="name"]')).toHaveText("notes.txt");
    await attached.getByText("Put on the prompt").click();
    await expect.poll(() => pastes.length).toBe(2);
    expect(pastes[1]).toEqual(pastes[0]);

    const entry = page.locator('[data-testid="files-entry"]');
    await expect(entry).toHaveCount(0);
    await page.getByText("Browse folders", { exact: true }).click();
    await expect(entry).toHaveCount(1);
    const dl = page.waitForEvent("download");
    await entry.getByText("Download").click();
    const download = await dl;
    expect(download.suggestedFilename()).toBe("out.txt");
    expect(downloads).toHaveLength(1);
    expect(downloads[0].url).toContain("root=cwd");
    expect(downloads[0].url).toContain("path=out.txt");
    expect(downloads[0].intent).toBe("terminal");
  });

  test("in full screen, More > Upload files: two files are one write with both references, no Enter, and the terminal has the keyboard", async ({ page }) => {
    const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true });
    await admit(page);
    await page.goto(`${BASE}/term/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await pressTermMoreRow(page, "kb-term-more-fullscreen");
    await expect(page.locator("[data-kb-term-fullscreen]")).toHaveCount(1);
    const chooser = page.waitForEvent("filechooser");
    await pressTermMoreRow(page, "kb-term-more-attach");
    const files = ["one.txt", "two.md"].map((name) => ({ name, mimeType: "text/plain", buffer: Buffer.from("hello") }));
    await (await chooser).setFiles(files);
    const of = (op: string) => stats.drive.filter((c: { op: string }) => c.op === op);
    await expect.poll(() => of("paste").length).toBe(1);
    expect(of("files").map((c: { name: string }) => c.name)).toEqual(["one.txt", "two.md"]);
    expect((of("paste")[0].json as { text: string }).text).toBe(files.map((f) => `@${fileAnswer(f.name, 5).path} `).join(""));
    await expect(page.locator(".xterm-helper-textarea")).toBeFocused();
    await expect(page.locator("[data-kb-term-fullscreen]")).toHaveCount(1);
    await page.waitForTimeout(400);
    expect(of("paste")).toHaveLength(1);
    expect(of("enter")).toEqual([]);
    expect(of("keys")).toEqual([]);
  });
});
