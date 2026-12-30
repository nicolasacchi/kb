import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";

// The memories by project. The daemon of the suite holds one group (nothing there is linked), so the groups are mocked;
// the last test reads the real ones.
const hit = (id: string, title: string, projects: string[]) => ({
  id,
  kb: "mem",
  title,
  path: `/x/${id}.html`,
  source_relative: `${id}.html`,
  score: 0,
  salience: 0.5,
  pinned: false,
  global: projects.length === 0,
  linked_kbs: projects,
  recall_count: 2,
  recall_used_count: 0,
  recall_weekly: [],
  age_days: 3,
});
const names = ["*", "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta"];
const groups = names.map((name) => ({
  name,
  total: 40,
  hits: [1, 2, 3].map((n) => hit(`${name === "*" ? "all" : name}${n}`, `${name} fact ${n}`, name === "*" ? [] : [name])),
}));

async function mock(page: Page): Promise<string[]> {
  const asked: string[] = [];
  await page.route(/\/api\/memory\/groups/, (r) => r.fulfill({ json: { groups, total: 320, ms: 1 } }));
  await page.route(/\/api\/memory\/recall\?/, (r) => {
    const group = new URL(r.request().url()).searchParams.get("group") ?? "";
    asked.push(group);
    const hits = Array.from({ length: 40 }, (_, n) => hit(`${group}${n}`, `${group} fact ${n}`, [group]));
    return r.fulfill({ json: { hits, total: 40, ms: 1 } });
  });
  return asked;
}

for (const [name, viewport] of [
  ["computer", { width: 1280, height: 800 }],
  ["phone", { width: 390, height: 760 }],
] as const) {
  test(`three of each project, all of one behind its door, and Back finds the place (${name})`, async ({ browser }) => {
    const context = await browser.newContext({ viewport, hasTouch: name === "phone", isMobile: name === "phone" });
    const page = await context.newPage();
    const asked = await mock(page);
    await page.goto(`${BASE}/memory`);
    const shown = page.getByTestId("memory-group");
    await expect(shown).toHaveCount(names.length, { timeout: 10_000 });
    await expect(shown.first().getByRole("heading")).toHaveText("Every project");
    await expect(shown.first().getByTestId("memory-item")).toHaveCount(3);
    expect(asked).toEqual([]);
    const over = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
    expect(over).toBeLessThanOrEqual(1);

    const door = shown.nth(5).getByRole("link", { name: /^Show all/ });
    await door.scrollIntoViewIfNeeded();
    const at = () => page.evaluate(() => document.querySelector("#main > .view")!.scrollTop);
    expect(await at()).toBeGreaterThan(0);
    await door.click();
    await expect(page).toHaveURL(/\/memory\?group=epsilon$/);
    await expect(page.getByText("epsilon fact 0", { exact: true })).toBeInViewport();
    await expect(page.getByTestId("memory-chips").getByRole("link", { name: "epsilon" })).toHaveAttribute("aria-current", "page");
    await page.goBack();
    await expect(shown).toHaveCount(names.length);
    await expect(door).toBeInViewport();
    await context.close();
  });
}

test("the daemon's own groups: a memory without a link is for every project", async ({ page }) => {
  await page.goto(`${BASE}/memory`);
  const first = page.getByTestId("memory-group").first();
  await expect(first.getByRole("heading")).toHaveText("Every project", { timeout: 10_000 });
  await expect(first.getByTestId("memory-item").first()).toBeVisible();
});
