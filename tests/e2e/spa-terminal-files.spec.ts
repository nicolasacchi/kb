import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { fileAnswer, installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, answer, file, layer, listing, nameOf, openFiles, openProject, sentRow, storedAs, uploaded } from "./fixtures/files-tab";
import { pressTermMoreRow } from "./fixtures/term-more";

// FXUI — the Files tab of the terminal's right panel. /files, /ls, /file and
// /paste are mocked (synthetic names and bytes only). Upload a non-image, see
// its row and its path on the prompt, write it again from that row (body {text}, no Enter), open a file of the
// project and download it (a real download event, the intent header on the request).
// CHROMIUM desktop only.

const RUNNER_PATH = uploaded(0, "notes.txt").path as string;

const admit = (page: Page): Promise<void> => admitFiles(page);

test.describe("FXUI Files tab", () => {
  test("upload a non-image, paste its path, open a file of the project and download it", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admit(page);
    const uploads: { url: string; intent: string | undefined }[] = [];
    const pastes: unknown[] = [];
    const reads: { url: string; intent: string | undefined }[] = [];
    await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
      uploads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
      await route.fulfill(answer(uploaded(0, "notes.txt")));
    });
    await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
      pastes.push(route.request().postDataJSON());
      await route.fulfill(answer({}));
    });
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, async (route) => {
      const q = new URL(route.request().url()).searchParams;
      if (q.get("recent") === "1") return route.fulfill(answer({ since_unix: 0, entries: [], truncated: false, skipped: 0 }));
      if (q.get("root") !== "up") return route.fulfill(answer(listing("cwd", "/work/synthetic", [file("out.txt")])));
      // The folder is made with the first file.
      if (uploads.length === 0) return route.fulfill(answer({ type: "urn:kb:errors:terminal-not-found", detail: "no such file or directory" }, 404));
      return route.fulfill(answer(listing("up", "/run/synthetic/up", [file(storedAs(0, "notes.txt"), 1, 5)])));
    });
    await page.route(`**/api/terms/${TERM_ID}/file?*`, async (route) => {
      reads.push({ url: route.request().url(), intent: route.request().headers()["x-kb-intent"] });
      await route.fulfill({
        status: 200,
        headers: { "Content-Type": "application/octet-stream", "Content-Disposition": 'attachment; filename="out.txt"', "Content-Length": "5" },
        body: "hello",
      });
    });

    await openFiles(page, { list: "sent" });
    await expect(page.getByText("Nothing sent yet.")).toBeVisible();
    await page.locator('[data-testid="files-input"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("hello") });
    const row = sentRow(page);
    await expect(row).toHaveCount(1);
    await expect(row).toHaveAttribute("data-state", "sent");
    await expect(row).toContainText("notes.txt");
    expect(uploads).toHaveLength(1);
    expect(uploads[0].url).toContain("name=notes.txt");
    expect(uploads[0].url).toContain("index=1");
    expect(uploads[0].intent).toBe("terminal");

    // Written once by itself, a space after it, no Enter; the button writes it again. It is one row all the time.
    await expect.poll(() => pastes).toEqual([{ text: `@${RUNNER_PATH} ` }]);
    await row.getByRole("button", { name: "Put notes.txt on the prompt" }).click();
    await expect.poll(() => pastes.length).toBe(2);
    expect(pastes[1]).toEqual(pastes[0]);
    await expect(row).toHaveCount(1);

    const entry = page.locator('[data-testid="files-entry"]');
    await expect(entry).toHaveCount(0);
    await openProject(page);
    await expect(entry).toHaveCount(1);
    await nameOf(entry).click();
    await expect(page.locator('[data-testid="see-body"]')).toHaveText("hello", { timeout: 15_000 });
    // The file stands beside the list, not over it.
    await expect(entry).toBeVisible();
    const dl = page.waitForEvent("download");
    await layer(page).locator('[data-testid="see-save"]').click();
    expect((await dl).suggestedFilename()).toBe("out.txt");
    expect(reads.length).toBeGreaterThan(1);
    for (const r of reads) {
      expect(r.url).toContain("root=cwd");
      expect(r.url).toContain("path=out.txt");
      expect(r.intent).toBe("terminal");
    }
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
