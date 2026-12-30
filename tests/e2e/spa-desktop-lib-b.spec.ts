import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";

// The page Search on a computer: the corpus you are in answers first, then the others and the memories under it, in
// groups that never move what is above them; the field; the keyboard. The e2e daemon has two corpora of documents
// (canon, nocode) and one of memories (mem), and no sessions.

const search = (qs: string) => `${BASE}/search?${qs}`;
const groups = (page: Page) => page.locator(".kb-search-group__name");
const isWide = (u: string, holds: string) => {
  const p = new URL(u).searchParams;
  return p.get("scope") === "all" && (p.get("holds") ?? "").includes(holds);
};

test.beforeEach(({ browserName }) => {
  test.skip(browserName !== "chromium", "desktop search is Chromium only");
});

test.describe("desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 }, hasTouch: false });

  test("what another corpus holds is found too, under a heading of its own", async ({ page }) => {
    // "configured" is in the one document of nocode.
    await page.goto(search("kb=canon&q=configured"));
    const others = page.getByRole("list", { name: "In other corpora" });
    await expect(others.getByRole("link", { name: "Open No code url" })).toBeVisible();
    await expect(others.getByRole("link", { name: "Open No code url" })).toHaveAttribute("href", /^\/a\/nocode\//);
  });

  test("a memory is found, and the chip shows memories alone", async ({ page }) => {
    await page.goto(search("kb=canon&q=quetzal"));
    await expect(page.getByRole("list", { name: "Memories" }).getByRole("link", { name: "Open Deploy pipeline" })).toBeVisible();
    await expect(page.getByText("Nothing in canon with these words.")).toBeVisible();
    await page.getByRole("button", { name: "Memories", exact: true }).click();
    await expect(page).toHaveURL(/kind=memories/);
    await expect(groups(page)).toHaveText(["Memories"]);
    await expect(page.getByRole("link", { name: "Look on the page Memory" })).toHaveAttribute("href", "/memory?q=quetzal");
  });

  test("the first group is there before the rest answers; a late one is a line, and nothing moves when its answer comes", async ({ page }) => {
    let answer = () => {};
    const held = new Promise<void>((r) => (answer = r));
    await page.route((u) => u.pathname === "/api/search" && isWide(u.href, "documents"), async (route) => {
      await held;
      await route.continue();
    });
    await page.goto(search("kb=canon&q=code"));
    const first = page.locator(".kb-search-card").first();
    await expect(first).toBeVisible();
    await expect(page.getByText("Looking in the other places")).toBeVisible();
    await expect(groups(page)).toHaveText(["In canon"]);
    const before = await first.boundingBox();
    const late = page.getByRole("region", { name: "Other corpora" });
    await expect(late).toContainText("Other corpora: late.", { timeout: 10_000 });
    const show = late.getByRole("button", { name: "Show Other corpora" });
    await expect(show).toBeDisabled();
    const line = await late.boundingBox();
    answer();
    await expect(show).toBeEnabled();
    expect(await first.boundingBox()).toEqual(before);
    expect(await late.boundingBox()).toEqual(line);
    await show.click();
    await expect(page.getByRole("heading", { name: "In other corpora" })).toBeVisible();
    expect(await first.boundingBox()).toEqual(before);
  });

  test("a corpus that gives no answer is named", async ({ page }) => {
    await page.route((u) => u.pathname === "/api/search" && isWide(u.href, "documents"), async (route) => {
      const res = await route.fetch();
      const body = await res.json();
      await route.fulfill({ response: res, json: { ...body, degraded: [{ kb: "nocode", lane: "search", error_class: "timeout" }] } });
    });
    await page.goto(search("kb=canon&q=code"));
    await expect(page.getByText("No answer from: nocode.")).toBeVisible();
    await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();
  });

  test("typing does not ask every corpus at every letter", async ({ page }) => {
    const wide: string[] = [];
    page.on("request", (r) => {
      if (r.url().includes("/api/search?") && isWide(r.url(), "documents")) wide.push(new URL(r.url()).searchParams.get("q") ?? "");
    });
    await page.goto(search("kb=canon"));
    await page.locator(".kb-search__input").pressSequentially("kitchen", { delay: 150 });
    await expect.poll(() => wide.at(-1), { timeout: 10_000 }).toBe("kitchen");
    // Seven letters and one pause. A slow machine may see one more pause, never one for each letter.
    expect(wide.length).toBeLessThanOrEqual(2);
  });

  test("the X shows with text and empties the field and the address", async ({ page }) => {
    await page.goto(search("kb=canon&q=canon"));
    const input = page.locator(".kb-search__input");
    await expect(input).toHaveValue("canon");
    await page.getByRole("button", { name: "Clear the search" }).click();
    await expect(input).toHaveValue("");
    await expect(input).toBeFocused();
    await expect.poll(() => new URL(page.url()).searchParams.get("q")).toBeNull();
    await expect(page.getByRole("button", { name: "Clear the search" })).toHaveCount(0);
  });

  test("j and k still move the result cursor and Ctrl-K still opens the palette", async ({ page }) => {
    await page.goto(search("kb=canon&caps=code"));
    await expect(page.locator(".kb-search-card").first()).toBeVisible();
    await page.locator("body").click({ position: { x: 5, y: 300 } });
    await page.keyboard.press("j");
    await expect(page.locator('[data-kb-cursor="true"]')).toHaveCount(1);
    await page.keyboard.press("Control+k");
    await expect(page.getByRole("dialog", { name: "search" })).toBeVisible();
  });
});

test.describe("phone (390 px)", () => {
  test.use({ viewport: { width: 390, height: 760 }, hasTouch: true, isMobile: true });

  test("the same groups in the same order, without boxes", async ({ page }) => {
    await page.goto(search("kb=canon&q=quetzal"));
    await expect(page.getByRole("list", { name: "Memories" }).getByRole("link", { name: "Open Deploy pipeline" })).toBeVisible();
    expect(await page.locator(".kb-search-group").first().evaluate((el) => getComputedStyle(el).borderTopWidth)).toBe("0px");
  });
});
