import { test, expect } from "./test";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, answer, expectTouch, file, layer, listing, nameOf, openFiles, openProject, project, rail, sentRow, storedAs, uploaded } from "./fixtures/files-tab";

// FXPHONE — the Files tab inside the phone sheet at 360x740 with touch
// emulation. /files, /ls, /files/keep and /paste are mocked (synthetic
// names and bytes only). Emulation only: a real Android Firefox / Chrome run
// (downloads, the OS chooser, the real 360 px layout) is a manual check.
// CHROMIUM only.

test.use({ viewport: { width: 360, height: 740 }, hasTouch: true, isMobile: true });

const NAME = "a b'c.txt";

test.describe("FXPHONE Files tab on a phone", () => {
  test("fits 360 px, every control is 44 px, uploads queue, keep sends index:false, paste is quoted", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100 });
    await admitFiles(page, true);
    const uploads: string[] = [];
    const keeps: unknown[] = [];
    const pastes: unknown[] = [];
    await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
      const name = new URL(route.request().url()).searchParams.get("name") ?? "x";
      uploads.push(name);
      await route.fulfill(answer(uploaded(uploads.length, name)));
    });
    await page.route(`**/api/terms/${TERM_ID}/files/keep`, async (route) => {
      keeps.push(route.request().postDataJSON());
      await route.fulfill(answer({ name: NAME, bytes: 5, sha256: "0".repeat(64), kb: { status: "stored", reason: null, id: "kid1", stub_rel: "files/a.html", created: true, inlined: false } }));
    });
    await page.route(`**/api/terms/${TERM_ID}/file?*`, (route) => route.fulfill({ status: 200, headers: { "Content-Type": "application/octet-stream", "Content-Length": "5" }, body: "hello" }));
    await page.route(`**/api/terms/${TERM_ID}/paste`, async (route) => {
      pastes.push(route.request().postDataJSON());
      await route.fulfill(answer({}));
    });
    await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
      const up = new URL(route.request().url()).searchParams.get("root") === "up";
      return route.fulfill(answer(listing(up ? "up" : "cwd", up ? "/run/synthetic/up" : "/synthetic", up ? uploads.map((n, i) => file(storedAs(i + 1, n), 1, 5)) : [file(NAME, 60, 5)])));
    });

    await openFiles(page, { phone: true, list: "sent" });
    // No horizontal scroll at 360 px.
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);

    // Two files through the picker: one row each, the newest on top.
    await page.locator('[data-testid="files-input"]').setInputFiles([
      { name: "one.txt", mimeType: "text/plain", buffer: Buffer.from("hello") },
      { name: "two.txt", mimeType: "text/plain", buffer: Buffer.from("hello") },
    ]);
    // Both are written on the prompt in one go, and the sheet gives way to it; open it again.
    await expect.poll(() => pastes).toEqual([{ text: `@${uploaded(1, "one.txt").path as string} @${uploaded(2, "two.txt").path as string} ` }]);
    const sheet = page.locator('[data-testid="term-sheet"]');
    await expect(sheet).toHaveAttribute("data-open", "0");
    await page.locator('[data-testid="term-sheet-handle"]').click();
    await expect(sentRow(page)).toHaveCount(2);
    await expect(sentRow(page).locator(".kb-rlist__name")).toHaveText(["two.txt", "one.txt"]);
    expect(uploads).toEqual(["one.txt", "two.txt"]);
    await expectTouch(rail(page), 360, 8);

    // The project fills the screen; a file opens over its list.
    await openProject(page);
    await expect(page.locator('[data-testid="files-entry"]')).toHaveCount(1);
    await expectTouch(project(page), 360, 5);
    await nameOf(page.locator('[data-testid="files-entry"]')).tap();
    await expect(page.locator('[data-testid="see-body"]')).toHaveText("hello", { timeout: 15_000 });

    // Keep a file: index is off.
    await layer(page).getByRole("button", { name: "Keep in kb" }).click();
    await page.getByRole("dialog", { name: `Keep ${NAME} in kb?` }).getByRole("button", { name: "Keep in kb" }).click();
    await expect.poll(() => keeps).toEqual([{ path: NAME, root: "cwd", index: false }]);

    // Paste: the single-quoted path, no Enter. Both layers and the sheet give way to the prompt.
    await layer(page).getByRole("button", { name: "Put on the prompt" }).click();
    await expect.poll(() => pastes.length).toBe(2);
    expect(pastes[1]).toEqual({ text: `'/synthetic/a b'\\''c.txt' ` });
    expect(JSON.stringify(pastes)).not.toMatch(/enter/i);
    await expect(layer(page)).toHaveCount(0);
    await expect(project(page)).toHaveCount(0);
    await expect(sheet).toHaveAttribute("data-open", "0");
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(360);
  });
});
