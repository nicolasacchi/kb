import { expect, type Locator, type Page } from "@playwright/test";

// DK-COMMENTS - the desktop comments panel keeps its rarer verbs in menus: a row's "comment verbs" Menu
// (cite, tags, private note, keep, delete) and the header's "more comment actions" Menu (export, import).
// Menu items are `role=menuitem`, not buttons, so a spec that used to click them by button role opens the
// menu through these helpers first. Expand, reply, resolve / reopen and jump stay visible buttons.

/** Open a comment row's verb Menu and return the menu. `row` is the `.cp__row` locator. */
export async function openCommentMenu(page: Page, row: Locator): Promise<Locator> {
  await row.getByRole("button", { name: "comment verbs" }).click();
  const menu = page.getByRole("menu", { name: "comment verbs" });
  await expect(menu).toBeVisible();
  return menu;
}

/** Open the header More Menu (export, import) of a comments panel and return the menu. */
export async function openCommentsMore(page: Page, panel: Locator): Promise<Locator> {
  await panel.getByRole("button", { name: "more comment actions" }).click();
  const menu = page.getByRole("menu", { name: "more comment actions" });
  await expect(menu).toBeVisible();
  return menu;
}
