import { test, expect } from "./test";
import { PORT } from "./helpers";

// The /slates list on a phone: with many quiet projects, the active ones are on
// the first screen. The list answer is served by the page route, so no ledger
// has to be aged by two weeks.

const BASE = `http://127.0.0.1:${PORT}`;

test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

const counts = {
  now: 1, warn: 1, hand_unack: 0, ask_open: 0, take_live: 0, take_stale: 0,
  take_contested: 0, found: 2, idea: 0, tried: 0,
};

function row(slug: string, ageDays: number) {
  return {
    slug,
    head_seq: 3,
    generation: 1,
    updated_unix: Math.floor(Date.now() / 1000) - ageDays * 86_400,
    closed: false,
    topics: ["a-topic"],
    counts,
    ask_for_you: 0,
    sessions_served: 0,
    generation_posts: 3,
  };
}

test("30 quiet slates leave both active ones on the first screen", async ({ page }) => {
  const rows = [
    ...Array.from({ length: 30 }, (_, i) => row(`quiet-${i}`, 20 + i)),
    row("active-one", 1),
    row("active-two", 2),
  ];
  await page.route(
    (url) => url.pathname === "/api/slates",
    (route) => route.fulfill({ json: rows }),
  );
  await page.goto(`${BASE}/slates`);

  await expect(page.getByTestId("slate-row-active-one")).toBeInViewport({ ratio: 1 });
  await expect(page.getByTestId("slate-row-active-two")).toBeInViewport({ ratio: 1 });
  await expect(page.locator(".slates-row")).toHaveCount(2);
  const button = page.getByRole("button", { name: "Show 30 quiet projects" });
  const box = await button.boundingBox();
  expect(box!.height).toBeGreaterThanOrEqual(44);
  await button.click();
  await expect(page.locator(".slates-row")).toHaveCount(32);
});
