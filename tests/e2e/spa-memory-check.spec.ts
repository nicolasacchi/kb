import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";

// "To check": one question, two answers. The queue and every write are mocked; no memory of the daemon is touched.
const copy = (kb: string, id: string, day: number, project: string) => ({
  kb,
  id,
  title: "Deploys need the lock",
  summary: `The text of ${id}.`,
  source_relative: `${id}.html`,
  created_unix: day * 86_400,
  reach: { every_project: false, projects: [project] },
});
const PAIR = {
  kb: "mem",
  id: "olderolder11",
  title: "Deploys need the lock",
  source_relative: "olderolder11.html",
  reason_kind: "duplicate",
  reason: "near-duplicate",
  urgency: 1,
  copy: copy("mem", "olderolder11", 20_000, "alpha"),
  other: copy("mem", "newernewer22", 20_300, "beta"),
  other_links: { global: false, linked_kbs: ["alpha", "beta"] },
};
const FLAGGED = {
  kb: "mem",
  id: "wrongwrong33",
  title: "The port is 80",
  source_relative: "wrongwrong33.html",
  reason_kind: "flagged",
  reason: "flagged",
  urgency: 3,
  copy: { ...copy("mem", "wrongwrong33", 20_100, "alpha"), title: "The port is 80" },
  flag_reason: "It moved to 81.",
  flag_comment_id: "c7",
};

async function mock(page: Page): Promise<string[]> {
  const writes: string[] = [];
  let items: unknown[] = [PAIR, FLAGGED];
  await page.route(/\/api\/memory\/triage/, (r) =>
    r.fulfill({
      json: { items, total: items.length, scanned: 9, high_salience_threshold: 0.7, dormant_days: 60 },
    }),
  );
  await page.route(/\/api\/kb\/mem\/memories\/newernewer22\/links$/, (r) => {
    writes.push(`${r.request().method()} links ${r.request().postData()}`);
    return r.fulfill({ json: PAIR.other_links });
  });
  await page.route(/\/api\/kb\/mem\/artifacts\/olderolder11$/, (r) => {
    writes.push(`${r.request().method()} older`);
    items = [FLAGGED];
    return r.fulfill({ json: { ok: true } });
  });
  return writes;
}

for (const [name, viewport] of [
  ["computer", { width: 1280, height: 800 }],
  ["phone", { width: 390, height: 760 }],
] as const) {
  test.describe(`memory: to check (${name})`, () => {
    test.use({ viewport });

    test("a pair is one question; yes asks, links first, then forgets; the next one takes its place", async ({ page }) => {
      const writes = await mock(page);
      await page.goto(`${BASE}/memory`);
      const card = page.getByTestId("memory-check");
      await expect(card).toHaveAttribute("data-kind", "duplicate", { timeout: 10_000 });
      await expect(page.getByTestId("memory-check-copy")).toHaveCount(2);
      await expect(card.getByRole("button")).toHaveCount(3); // See both, and the two answers
      const yes = page.getByTestId("memory-check-yes");
      await expect(yes).toHaveText("Forget the older copy");
      expect((await yes.boundingBox())!.height).toBeGreaterThanOrEqual(name === "phone" ? 43.5 : 36);
      const over = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      expect(over).toBeLessThanOrEqual(1);

      await yes.click();
      await page.locator(".confirm__cancel").click();
      expect(writes).toEqual([]);

      await yes.click();
      await page.locator(".confirm__go").click();
      await expect(card).toHaveAttribute("data-kind", "flagged");
      await expect(page.getByTestId("memory-check-count")).toHaveText("1 of 1");
      expect(writes).toEqual(['PUT links {"global":false,"linked_kbs":["alpha","beta"]}', "DELETE older"]);
    });

    test("'Not now' hides the question on this device", async ({ page }) => {
      const writes = await mock(page);
      await page.goto(`${BASE}/memory`);
      const card = page.getByTestId("memory-check");
      await expect(card).toHaveAttribute("data-kind", "duplicate", { timeout: 10_000 });
      await page.getByTestId("memory-check-no").click();
      await expect(card).toHaveAttribute("data-kind", "flagged");
      await page.reload();
      await expect(card).toHaveAttribute("data-kind", "flagged", { timeout: 10_000 });
      expect(writes).toEqual([]);
    });
  });
}
