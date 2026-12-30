import { test, expect } from "./test";
import { PORT } from "./helpers";

// "How memory works", behind the page's "...": what an agent would get for a sentence, and how strict the choice is.
test("the door leads to it, and the preview shows what an agent would get", async ({ page }) => {
  await page.goto(`http://127.0.0.1:${PORT}/memory`);
  await page.getByTestId("memory-menu").click();
  await page.getByTestId("memory-how-door").click();
  await expect(page).toHaveURL(/\/memory\?view=how$/);
  await expect(page.getByTestId("memory-policy")).toBeVisible();

  const sim = page.getByTestId("agent-eye-simulator");
  await expect(sim.getByTestId("agent-eye-simulator-idle")).toBeVisible();
  await sim.getByTestId("agent-eye-simulator-input").fill("quetzal pipeline deploys");
  // A real recall: a block or an honest "nothing", never a spinner that stays.
  await expect(
    sim.getByTestId("agent-eye-simulator-block").or(sim.getByTestId("agent-eye-simulator-nohits")),
  ).toBeVisible({ timeout: 10_000 });

  await page.goBack();
  await expect(page.getByTestId("memory-view")).toBeVisible();
});
