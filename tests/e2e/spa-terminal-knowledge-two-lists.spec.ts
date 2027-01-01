import { test, expect, type Page } from "./test";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { admitFiles, expectTouch, NOW } from "./fixtures/files-tab";
import { act, knowledge, memoryRow, mockKnowledge, openKnowledge, openMemory, type KnowledgeWorld } from "./fixtures/knowledge-tab";

// KNOW2 - the two lists of the Knowledge tab, on a computer and on a phone, with Claude Code, omp and a shell: which
// one is open, what a press on an open memory does and that it stands where the buttons stood, and what is set aside.
// Every read is mocked with synthetic memories. CHROMIUM only.

async function stub(page: Page, harness: string, over?: (w: KnowledgeWorld) => void): Promise<KnowledgeWorld> {
  const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, harness });
  stats.listRow(harness === "shell" ? { harness, session_id: null, state: null, cwd: "/w/webshop" } : { harness, cwd: "/w/webshop" });
  await admitFiles(page);
  return mockKnowledge(page, NOW, over);
}

for (const vp of [
  { label: "desktop", width: 1280, height: 720 },
  { label: "phone", width: 390, height: 844 },
]) {
  const phone = vp.width < 600;
  test.describe(`KNOW2 two lists (${vp.label})`, () => {
    test.use({ viewport: { width: vp.width, height: vp.height }, hasTouch: phone, isMobile: phone });

    for (const harness of ["claude", "omp"]) {
      test(`${harness}: Given opens, what is new in Saved is counted, and his choice is kept`, async ({ page }) => {
        await page.addInitScript(
          ([term, at]) => {
            if (localStorage.getItem("kb-term-rail-lists") === null) localStorage.setItem("kb-term-rail-lists", JSON.stringify({ since: 0, seen: { [`knowledge-saved ${term}`]: at }, open: {} }));
          },
          [TERM_ID, (NOW - 600) * 1000] as const,
        );
        await stub(page, harness);
        await openKnowledge(page, phone);
        const list = (id: string) => page.locator(`#knowledge-list-${id}`);
        await expect(list("given")).toHaveAttribute("aria-selected", "true");
        await expect(page.locator('[data-testid="kn-last"] [data-testid="kn-title"]')).toHaveText(["The tests use port 5433", "Short answers"]);
        await expect(memoryRow(page, "port").locator('[data-testid="kn-quiet"]')).toHaveText("webshop, 3 weeks ago");
        await expect(list("saved")).toHaveAccessibleName("Saved, 1 new");
        await list("saved").click();
        await expect(memoryRow(page, "orders").getByRole("img", { name: "New" })).toHaveCount(1);
        await expect(list("saved")).toHaveAccessibleName("Saved");
        await page.reload();
        if (phone) await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
        await page.locator('[data-testid="term-tab-knowledge"]').click({ timeout: 20_000 });
        await expect(list("saved")).toHaveAttribute("aria-selected", "true");
      });
    }

    test("a shell has the field alone, and nobody to ask", async ({ page }) => {
      await stub(page, "shell");
      await openKnowledge(page, phone);
      await expect(knowledge(page).getByRole("tab")).toHaveCount(0);
      await expect(knowledge(page)).toContainText("Find what kb knows about webshop.");
      await page.locator('[data-testid="kn-find"]').fill("port");
      const row = await openMemory(page, "port");
      await act(row, "not").click();
      await act(row, "wrong").click();
      await expect(act(row, "mine")).toBeVisible();
      await expect(act(row, "ask")).toHaveCount(0);
    });

    test("a press says what it did where the buttons stood, and Undo takes it back; no other row moves", async ({ page }) => {
      const w = await stub(page, "claude");
      await openKnowledge(page, phone);
      const row = await openMemory(page, "port");
      await expect(row.locator('[data-testid="kn-text"] p')).toHaveCount(2);
      // From the top of the tab: it may scroll to show what a press opened.
      const top = async (name: string) => Math.round((await act(row, name).boundingBox())!.y - (await knowledge(page).boundingBox())!.y);
      const head = () => top("open");
      const before = [await head(), await top("useful")];
      await act(row, "useful").click();
      await expect(row).toContainText("Marked useful.");
      await expect(act(row, "undo")).toBeFocused();
      expect(await head()).toBe(before[0]);
      // The line may have more than one line of text; its button stays within the line.
      expect(Math.abs((await top("undo")) - before[1])).toBeLessThanOrEqual(12);
      await act(row, "undo").click();
      await expect(act(row, "useful")).toBeFocused();
      expect([await head(), await top("useful")]).toEqual(before);

      await act(row, "not").click();
      await act(row, "wrong").click();
      await expect(row).toContainText("Set aside. kb gives it to no agent until it is corrected.");
      await expect(page.getByRole("button", { name: "Set aside 1" })).toBeVisible();
      await expect(act(row, "ask")).toBeInViewport();
      expect(w.writes.map((x) => x.what.split("/memories/")[1])).toEqual(["port/verdict", "port/verdict?verdict=useful", "port/verdict"]);
      await expect(page.locator('[data-testid="kn-last"] [data-testid="kn-title"]')).toHaveText(["The tests use port 5433", "Short answers"]);
    });

    test("what is set aside is one press away, with Undo; Back is where he was", async ({ page }) => {
      await stub(page, "omp", (w) => {
        w.mems.port.about.verdicts = [{ verdict: "wrong", by: "you", at: NOW - 86_400 }];
        w.mems.short.about.verdicts = [{ verdict: "not_here", project: "webshop", by: "you", at: NOW }];
      });
      await openKnowledge(page, phone);
      await expect(memoryRow(page, "port").locator('[data-testid="kn-quiet"]')).toHaveText("set aside, wrong or old");
      await expect(memoryRow(page, "short").locator('[data-testid="kn-quiet"]')).toHaveText("set aside in webshop, pinned");
      await page.getByRole("button", { name: "Set aside 2" }).click();
      const aside = page.locator('[data-testid="kn-aside"]');
      await expect(aside).toContainText("Set aside for webshop");
      const row = memoryRow(page, "short");
      await act(row, "open").click();
      await act(row, "undo").click();
      await expect(row.locator('[data-testid="kn-quiet"]')).toHaveText("all projects, 5 weeks ago, pinned");
      await act(aside, "back").click();
      await expect(page.getByRole("button", { name: "Set aside 1" })).toBeVisible();
    });

    if (phone) {
      test("under a finger: every control is 44 px and inside the screen, and a field does not zoom the page", async ({ page }) => {
        await stub(page, "claude");
        await openKnowledge(page, true);
        const row = await openMemory(page, "port");
        await act(row, "not").click();
        await expectTouch(knowledge(page), vp.width, 10);
        await act(row, "wrong").click();
        await expectTouch(row.locator(".kb-know__ways"), vp.width, 2);
        expect((await row.locator('[data-testid="kn-right"]').boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
        for (const id of ["kn-find", "kn-right"]) expect(await page.locator(`[data-testid="${id}"]`).evaluate((e) => parseFloat(getComputedStyle(e).fontSize)), id).toBeGreaterThanOrEqual(16);
        await act(row, "undo").click();
        // The menu opens over its button and is whole in the sheet.
        await act(row, "more").click();
        const more = (await act(row, "more").boundingBox())!;
        const menu = (await page.locator(".kb-know__menu").boundingBox())!;
        expect(menu.y + menu.height).toBeLessThanOrEqual(more.y + 1);
        await expectTouch(page.locator(".kb-know__menu"), vp.width, 3);
      });
    }
  });
}
