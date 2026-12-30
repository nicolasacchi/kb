import { test, expect } from "./test";
import { PORT } from "./helpers";

// A memory is its name, one quiet line, and "...". Everything technical is behind the page's own "...".
const LIST = `http://127.0.0.1:${PORT}/memory?scope=global`;

test.describe("memory rows", () => {
  test("a row is as high as the page takes it for, and opens the memory wherever it is pressed", async ({ page }) => {
    await page.goto(LIST);
    const row = page.getByTestId("memory-item").first();
    await expect(row).toBeVisible({ timeout: 10_000 });
    await expect(row.getByTestId("memory-meta")).toContainText("given");
    const box = (await row.boundingBox())!;
    expect(box.height).toBe(52);
    await page.mouse.click(box.x + box.width / 2, box.y + box.height - 6);
    await expect(page).toHaveURL(/\/a\/mem\//);
  });

  test("the row menu stands over the rows under it and closes with Escape", async ({ page }) => {
    await page.goto(LIST);
    const row = page.getByTestId("memory-item").first();
    await expect(row).toBeVisible({ timeout: 10_000 });
    await row.getByTestId("memory-more").click();
    // A click only lands when nothing covers it.
    await page.getByTestId("memory-act-forget").click({ trial: true });
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("memory-act-forget")).toHaveCount(0);
  });

  test("the reader's place in the address: another order, and Back from a memory", async ({ page }) => {
    await page.goto(LIST);
    await expect(page.getByTestId("memory-item").first()).toBeVisible({ timeout: 10_000 });
    await page.getByTestId("memory-menu").click();
    await page.getByTestId("memory-sort-strongest").click();
    await expect(page).toHaveURL(/scope=global&sort=strongest$/);
    await page.getByTestId("memory-item").first().getByRole("link").click();
    await expect(page).toHaveURL(/\/a\/mem\//);
    await page.goBack();
    await expect(page).toHaveURL(/scope=global&sort=strongest$/);
    await expect(page.getByTestId("memory-item").first()).toBeVisible({ timeout: 10_000 });
  });
});
