import { test, expect } from "./test";
import { PORT } from "./helpers";

// The Memory page over the seeded global corpus (global-setup.ts: "Prefers tabs" and "Deploy pipeline"). The question
// on top of it has a spec of its own (spa-memory-check.spec.ts), over a mocked queue: no memory is really paired here.
const LIST = `http://127.0.0.1:${PORT}/memory?scope=global`;

test.describe("memory view", () => {
  test("importance is changed in its window, and still there after a reload", async ({ page }) => {
    await page.goto(LIST);
    const row = page.getByTestId("memory-item").filter({ hasText: "Deploy pipeline" });
    await expect(row).toBeVisible({ timeout: 10_000 });
    const open = async () => {
      await row.getByTestId("memory-more").click();
      await page.getByTestId("memory-act-importance").click();
      return page.getByTestId("memory-importance-dialog");
    };
    let win = await open();
    const saved = page.waitForResponse((r) => r.url().includes("/salience") && r.request().method() === "PATCH");
    await win.getByTestId("memory-importance-input").fill("0.8");
    await win.getByRole("button", { name: "Save" }).click();
    expect((await saved).ok()).toBe(true);

    await page.reload();
    await expect(row).toBeVisible({ timeout: 10_000 });
    // The daemon reads its own write back a moment later.
    await expect(async () => {
      win = await open();
      const shown = await win.locator("output").textContent();
      await win.getByRole("button", { name: "Cancel" }).click();
      await expect(win).toHaveCount(0);
      expect(shown).toBe("0.80");
    }).toPass({ timeout: 15_000 });
  });

  test("a memory is forgotten after a yes, and its row goes without a reload", async ({ page }) => {
    await page.goto(LIST);
    const items = page.getByTestId("memory-item");
    await expect(items.first()).toBeVisible({ timeout: 10_000 });
    const before = await items.count();
    expect(before).toBeGreaterThanOrEqual(2);
    // "Prefers tabs" stays: other specs look for it.
    await items.filter({ hasText: "Deploy pipeline" }).getByTestId("memory-more").click();
    await page.getByTestId("memory-act-forget").click();
    await page.locator("dialog.confirm .confirm__go").click();
    await expect(items).toHaveCount(before - 1, { timeout: 10_000 });
  });
});
