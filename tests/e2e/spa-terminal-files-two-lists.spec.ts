import { test, expect, type Page } from "./test";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, answer, chooseList, file, forYouRow, listing, nameOf, NOW, openFiles, rail, reopenSheet, sentRow, storedAs, uploaded } from "./fixtures/files-tab";

// FILES2 - the two lists of the Files tab, on a computer and on a phone, with Claude Code, omp and a shell: which one
// is open, what is new, that a file has one row from the moment it is added until it is there, and that no row moves
// under the reader's eyes. Every read is mocked with synthetic names and bytes. CHROMIUM only.

interface Wire {
  /** The upload named so waits here until it is let go. */
  hold: Map<string, () => void>;
  /** What the upload folder holds, newest first. */
  there: ReturnType<typeof file>[];
  docs: unknown[];
  pastes: string[];
}

const doc = (n: number, title: string, ago: number) => ({ id: `d${n}`, kb: "notes", title, path: `/synthetic/handoff/${n}.html`, source_relative: `handoff/${n}.html`, mtime_unix: NOW - ago });

async function stub(page: Page, o: { harness: string; docs?: unknown[]; before?: number; slow?: boolean }): Promise<Wire> {
  const wire: Wire = { hold: new Map(), there: Array.from({ length: o.before ?? 0 }, (_, i) => file(storedAs(100 + i, `before-${i}.txt`), 600 + i)), docs: o.docs ?? [], pastes: [] };
  const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, harness: o.harness, fileDelete: true });
  if (o.harness === "shell") stats.listRow({ harness: "shell", session_id: null, state: null });
  await admitFiles(page, true);
  await page.route("**/api/kbs", (route) => route.fulfill(answer([{ name: "notes", path: "/synthetic", doc_count: 1, last_index_at: null, code_url: null }])));
  await page.route(new RegExp(`/api/sessions/${SID}/memories`), (route) => route.fulfill(answer({ memories: wire.docs })));
  await page.route(`**/api/terms/${TERM_ID}/ls?*`, (route) => {
    const q = new URL(route.request().url()).searchParams;
    if (q.get("recent") === "1") return route.fulfill(answer({ since_unix: 0, entries: [], truncated: false, skipped: 0 }));
    return route.fulfill(answer(q.get("root") === "up" ? listing("up", "/run/synthetic/up", wire.there) : listing("cwd", "/work/synthetic", [])));
  });
  let n = 0;
  await page.route(`**/api/terms/${TERM_ID}/files?*`, async (route) => {
    const name = new URL(route.request().url()).searchParams.get("name") ?? "x";
    const mine = (n += 1);
    if (o.slow) await new Promise<void>((go) => wire.hold.set(name, go));
    wire.there.unshift(file(storedAs(mine, name), 0, 5));
    await route.fulfill(answer(uploaded(mine, name)));
  });
  await page.route(`**/api/terms/${TERM_ID}/paste`, (route) => {
    wire.pastes.push((route.request().postDataJSON() as { text: string }).text);
    return route.fulfill(answer({}));
  });
  return wire;
}

const text = (name: string) => ({ name, mimeType: "text/plain", buffer: Buffer.from("hello") });
const list = (page: Page, id: "foryou" | "sent") => page.locator(`#files-list-${id}`);
/** Where the row of this file stands, from the top of the tab. */
async function topOf(page: Page, name: string): Promise<number> {
  const row = (await sentRow(page).filter({ hasText: name }).boundingBox())!;
  return Math.round(row.y - (await rail(page).boundingBox())!.y);
}

for (const vp of [
  { label: "desktop", width: 1280, height: 720 },
  { label: "phone", width: 390, height: 844 },
]) {
  const phone = vp.width < 600;
  test.describe(`FILES2 two lists (${vp.label})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height }, hasTouch: phone, isMobile: phone });

    for (const harness of ["claude", "omp"]) {
      test(`${harness}: "For you" is open when it has something, what is new is counted, and his choice is kept`, async ({ page }) => {
        // Seen a moment ago: the first of the two is younger than that.
        await page.addInitScript(
          ([term, at]) => {
            if (localStorage.getItem("kb-term-rail-lists") === null) localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: 0, seen: { [`files-foryou ${term}`]: at }, open: {} }));
          },
          [TERM_ID, (NOW - 300) * 1000] as const,
        );
        await stub(page, { harness, docs: [doc(1, "A newer plan", 60), doc(2, "An older plan", 600)], before: 2 });
        await openFiles(page, { phone });
        await expect(list(page, "foryou")).toHaveAttribute("aria-selected", "true");
        await expect(forYouRow(page).locator(".kb-rlist__name")).toContainText(["A newer plan", "An older plan"]);
        await expect(forYouRow(page).nth(0).getByRole("img", { name: "New" })).toHaveCount(1);
        await expect(forYouRow(page).nth(1).getByRole("img", { name: "New" })).toHaveCount(0);
        await expect(list(page, "sent")).toHaveAccessibleName("You sent, 2");
        // It was on the page: the number is gone, the dot stays while he is here.
        await expect(list(page, "foryou")).toHaveAccessibleName("For you");
        await expect(page.locator('[data-testid="files-mark"]')).toHaveCount(0);

        // The switch stays under the finger, whatever the length of the lists.
        const place = page.locator('[data-testid="files-switch"]');
        const before = await place.boundingBox();
        await chooseList(page, "sent");
        await expect(sentRow(page)).toHaveCount(2);
        expect(await place.boundingBox()).toEqual(before);
        await page.reload();
        if (phone) await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
        await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
        await expect(list(page, "sent")).toHaveAttribute("aria-selected", "true");
        await expect(sentRow(page)).toHaveCount(2);
      });
    }

    test("a file has one row from the moment it is added; it and the rows under it keep their place until it is there", async ({ page }) => {
      const wire = await stub(page, { harness: "claude", before: 3, slow: true });
      await openFiles(page, { phone, list: "sent" });
      await expect(sentRow(page)).toHaveCount(3);
      await page.locator('[data-testid="files-input"]').setInputFiles(text("mine.txt"));
      const mine = sentRow(page).filter({ hasText: "mine.txt" });
      await expect(mine).toHaveCount(1);
      await expect(mine).toHaveAttribute("data-state", "sending");
      await expect.poll(() => wire.hold.size).toBe(1);
      const before = [await topOf(page, "mine.txt"), await topOf(page, "before-0.txt"), await topOf(page, "before-2.txt")];
      // It is the first, and pushed the others down once, when he added it.
      expect(before[0]).toBeLessThan(before[1]);
      wire.hold.get("mine.txt")!();
      await expect.poll(() => wire.pastes.length).toBe(1);
      if (phone) await reopenSheet(page);
      await expect(mine).toHaveAttribute("data-state", "sent");
      await expect(sentRow(page)).toHaveCount(4);
      await expect(async () => {
        expect([await topOf(page, "mine.txt"), await topOf(page, "before-0.txt"), await topOf(page, "before-2.txt")]).toEqual(before);
      }).toPass({ timeout: 10_000 });
      // Listed under its stored name too, it is still one row.
      await expect(mine).toHaveCount(1);
      expect(wire.pastes[0]).not.toMatch(/[\r\n]/);
    });

    test("many at once have one line that counts and can cancel; the rows do not move when it is through", async ({ page }) => {
      const wire = await stub(page, { harness: "omp", slow: true });
      await openFiles(page, { phone, list: "sent" });
      await page.locator('[data-testid="files-input"]').setInputFiles(["a.txt", "b.txt", "c.txt"].map(text));
      const line = page.locator('[data-testid="files-batch"]');
      await expect(line).toContainText("Sending 1 of 3");
      await expect(sentRow(page)).toHaveCount(3);
      await expect(line.getByRole("button", { name: "Cancel all" })).toBeVisible();
      const top = await topOf(page, "a.txt");
      for (const name of ["a.txt", "b.txt", "c.txt"]) {
        await expect.poll(() => wire.hold.has(name)).toBe(true);
        wire.hold.get(name)!();
      }
      await expect.poll(() => wire.pastes.length).toBe(1);
      // On a phone the sheet gave way to the prompt, so he left the tab: nothing is left to say.
      if (phone) {
        await reopenSheet(page);
        await expect(sentRow(page)).toHaveCount(3);
        await expect(line).toHaveCount(0);
        return;
      }
      await expect(line).toContainText("3 sent");
      await expect(async () => {
        expect(await topOf(page, "a.txt")).toBe(top);
      }).toPass({ timeout: 10_000 });
    });

    test("a shell has no switch: the tab is what he sent", async ({ page }) => {
      const wire = await stub(page, { harness: "shell", before: 1 });
      await openFiles(page, { phone });
      await expect(sentRow(page)).toHaveCount(1);
      await expect(page.locator('[data-testid="files-switch"]')).toHaveCount(0);
      await page.locator('[data-testid="files-input"]').setInputFiles(text("mine.txt"));
      await expect.poll(() => wire.pastes.length).toBe(1);
      if (phone) await reopenSheet(page);
      await expect(sentRow(page)).toHaveCount(2);
      await nameOf(sentRow(page).first()).focus();
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(vp.width);
    });
  });
}
