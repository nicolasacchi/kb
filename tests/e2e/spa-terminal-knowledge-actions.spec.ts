import { test, expect, type Page } from "./test";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";
import { admitFiles, NOW, reopenSheet } from "./fixtures/files-tab";
import { act, knowledge, memoryRow, mockKnowledge, mockPrompt, openKnowledge, openMemory, type KnowledgeWorld } from "./fixtures/knowledge-tab";

// KNOW2 - what goes on the prompt from the Knowledge tab, and the two ways to write a memory there: a new one from the
// field, and the correction of an old one. Desktop rail and the 390x844 sheet. CHROMIUM only.

async function stub(page: Page): Promise<KnowledgeWorld> {
  const stats = await installFakeTerminal(page, { total: 300, seedLines: 100, harness: "omp" });
  stats.listRow({ harness: "omp", cwd: "/w/webshop" });
  await admitFiles(page);
  const w = await mockKnowledge(page, NOW, (w) => {
    w.mems.port.title = 'The tests\nuse "port" 5433';
  });
  await mockPrompt(page, w);
  return w;
}

for (const phone of [false, true]) {
  test.describe(`KNOW2 Knowledge actions (${phone ? "phone 390x844" : "desktop"})`, () => {
    test.use(phone ? { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } : {});

    test("Put on the prompt is one line without Enter, and the phone's sheet gives way", async ({ page }) => {
      const w = await stub(page);
      await openKnowledge(page, phone);
      const row = await openMemory(page, "port");
      await act(row, "more").click();
      await page.locator('[data-testid="kn-put"]').click();
      await expect.poll(() => w.pastes.length).toBe(1);
      expect(w.pastes[0].enter).toBeUndefined();
      expect(w.pastes[0].text).toBe('[The tests use "port" 5433] (mem/m/port.html)');
      if (phone) await reopenSheet(page);
    });

    test("wrong or old: his words go with the verdict and into the line for the agent", async ({ page }) => {
      const w = await stub(page);
      await openKnowledge(page, phone);
      const row = await openMemory(page, "port");
      await act(row, "not").click();
      await act(row, "wrong").click();
      await expect(row).toContainText("This session has already read it.");
      await row.locator('[data-testid="kn-right"]').fill("it is 5434");
      await act(row, "ask").click();
      await expect.poll(() => w.pastes.length).toBe(1);
      expect(w.pastes[0].enter).toBeUndefined();
      expect(w.pastes[0].text).not.toMatch(/[\r\n]/);
      expect(w.pastes[0].text).toBe(
        'The kb memory port "The tests use \'port\' 5433" is wrong or old. What is right: it is 5434. Check it, then run: kb remember "<text>" --summary "<sentence>" --supersedes port --kb mem',
      );
      await expect.poll(() => w.mems.port.about.verdicts?.[0]?.note).toBe("it is 5434");
    });

    test("Correct it myself: the new one takes its place, and Undo brings the old one back set aside as it was", async ({ page }) => {
      const w = await stub(page);
      await openKnowledge(page, phone);
      const row = await openMemory(page, "port");
      await act(row, "not").click();
      await act(row, "wrong").click();
      await act(row, "mine").click();
      const save = page.locator('[data-testid="kn-form"] [data-act="save"]');
      await expect(save).toBeDisabled();
      await page.locator('[data-testid="kn-form-text"]').fill("The tests use port 5434.");
      await save.click();
      await expect(row.locator('[data-testid="kn-corrected"]')).toContainText("The tests use port 5434.");
      const posted = w.writes.find((x) => x.what === "POST /api/kb/mem/artifacts")!;
      expect(posted.body).toEqual({ title: "The tests use port 5434.", body: "The tests use port 5434.", summary: "The tests use port 5434.", session_id: SID, supersedes: "port", author: "you" });
      await act(row, "undo").click();
      await expect(row.locator('[data-testid="kn-quiet"]')).toHaveText("set aside, wrong or old");
      await expect.poll(() => w.writes.at(-1)?.what).toBe("DELETE /api/kb/mem/memories/fresh/replaces");
    });

    test("the field finds, and saves what it does not find; a refusal keeps his words", async ({ page }) => {
      const w = await stub(page);
      await openKnowledge(page, phone);
      const find = page.locator('[data-testid="kn-find"]');
      await find.fill("refunds");
      await expect(knowledge(page)).toContainText("Nothing found in webshop.");
      expect(Object.fromEntries(w.asked.at(-1)!)).toMatchObject({ q: "refunds", scope: "all", visible_to: "webshop,memory-webshop", here: "webshop", with_set_aside: "true" });
      expect(w.asked.at(-1)!.has("session")).toBe(false);
      await page.getByRole("button", { name: "Save this as a memory" }).click();
      const text = page.locator('[data-testid="kn-form-text"]');
      await expect(text).toHaveValue("refunds");
      await text.fill("Refunds take 14 days. They count from the delivery.");
      await expect(page.locator('[data-testid="kn-form-sentence"]')).toHaveValue("Refunds take 14 days.");
      await expect(page.locator('[data-testid="kn-target"]')).toHaveText("For webshop.");
      await page.route(/\/api\/kb\/mem\/artifacts$/, (r) => r.fulfill({ status: 500, contentType: "application/problem+json", body: JSON.stringify({ title: "Server error", detail: "index busy" }) }), { times: 1 });
      const save = page.locator('[data-testid="kn-form"] [data-act="save"]');
      await save.click();
      await expect(page.getByText("index busy")).toBeVisible();
      await expect(text).toHaveValue("Refunds take 14 days. They count from the delivery.");
      await save.click();
      const row = memoryRow(page, "fresh");
      await expect(row).toContainText("Saved.");
      const posted = w.writes.find((x) => x.what === "POST /api/kb/mem/artifacts")!;
      expect(posted.body).toMatchObject({ body: "Refunds take 14 days. They count from the delivery.", summary: "Refunds take 14 days.", session_id: SID, linked_kbs: ["webshop"], global: false, author: "you" });
      await act(row, "undo").click();
      await expect(row).toHaveCount(0);
      await expect.poll(() => w.writes.at(-1)?.what).toBe("DELETE /api/kb/mem/artifacts/fresh");
      await find.press("Escape");
      await expect(page.locator("#knowledge-list-given")).toBeVisible();
    });
  });
}
