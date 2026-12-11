import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";
import { ARTIFACT } from "./fixtures/phone2-fixtures";

// PH2-TOOLS-B - the phone comment loop end to end in the reader sheet: add a comment through the
// [paperclip][editor][send] composer, reply from the per-comment strip, resolve, reopen, and delete from the
// row's More sheet behind the confirm modal (Cancel keeps it, the confirm button removes it).

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 760 } });

test("phone: add, reply, resolve, reopen and delete (with the confirm modal) a comment", async ({ page }) => {
  await page.goto(`${BASE}${ARTIFACT}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 });
  await page.locator('[data-kb-act="inspect"]').click();
  await page.locator('.kb-pinsp [data-kb-act="dock-comments"]').click();
  const panel = page.getByRole("complementary", { name: "comments" });
  await expect(panel).toBeVisible();

  // Add.
  const body = `ph2-toolsb-${Date.now()}`;
  await panel.getByRole("textbox", { name: "file-scope comment" }).fill(body);
  await panel.getByRole("button", { name: "add file-scope" }).click();
  const row = panel.locator(".cp__row", { hasText: body });
  await expect(row).toBeVisible({ timeout: 5_000 });

  // The strip is Reply, Resolve, (Jump,) More in one row.
  const acts = await row.locator(".cp__row-actions--phone > *").evaluateAll((els) => els.map((e) => e.getAttribute("data-cp-act")));
  expect(acts.slice(0, 2)).toEqual(["reply", "resolve"]);
  expect(acts[acts.length - 1]).toBe("more");

  // Reply.
  await row.getByRole("button", { name: "reply", exact: true }).click();
  await row.getByRole("textbox", { name: "reply body" }).fill("a phone reply");
  await row.getByRole("button", { name: "send reply" }).click();
  await expect(row.getByText("a phone reply")).toBeVisible({ timeout: 5_000 });

  // Resolve: it leaves the open filter, shows under All, and offers Reopen.
  await row.getByRole("button", { name: /^resolve/ }).click();
  await expect(panel.getByText(body)).toHaveCount(0, { timeout: 5_000 });
  await panel.getByRole("tab", { name: /^all/ }).click();
  await expect(row).toBeVisible({ timeout: 5_000 });
  await row.getByRole("button", { name: /^reopen/ }).click();
  await panel.getByRole("tab", { name: /^open/ }).click();
  await expect(row).toBeVisible({ timeout: 5_000 });

  // Delete: Cancel keeps it, the confirm button removes it.
  const del = async () => {
    await row.getByLabel("more comment verbs").click();
    await page.getByRole("dialog", { name: "comment verbs" }).getByRole("button", { name: "delete comment" }).click();
  };
  await del();
  await page.locator(".confirm__cancel").click();
  await expect(row).toBeVisible();
  await del();
  await page.locator(".confirm__go").click();
  await expect(panel.getByText(body)).toHaveCount(0, { timeout: 5_000 });
});

test("phone: Esc over the head More sheet closes only that sheet, the reader sheet stays open", async ({ page }) => {
  await page.goto(`${BASE}${ARTIFACT}`);
  await page.locator(".kb-ctxbar").waitFor({ state: "visible", timeout: 20_000 });
  await page.locator('[data-kb-act="inspect"]').click();
  await page.locator('.kb-pinsp [data-kb-act="dock-comments"]').click();
  await page.getByLabel("more comment actions").click();
  const more = page.getByRole("dialog", { name: "comment actions" });
  await expect(more).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(more).toHaveCount(0);
  await expect(page.locator(".kb-pinsp")).toBeVisible();
  await expect(page.locator(".detail--inspector-open")).toHaveCount(1);
  expect(await page.evaluate(() => document.body.style.overflow)).toBe("hidden");
});
