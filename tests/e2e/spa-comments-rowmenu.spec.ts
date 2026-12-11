import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";
import { openCommentMenu } from "./fixtures/comments";

// DK-COMMENTS - on desktop the rarer comment verbs live in the row's "comment verbs" Menu; expand, reply,
// resolve and jump stay visible buttons. This drives the real daemon: the menu opens and holds the verbs, and
// "make private" flips the row into a private note.

const BODY = `ROWMENU-${Date.now()}`;

test("a comment row's verbs menu holds cite, tags, private and delete; resolve stays visible", async ({ page, request }) => {
  const docs = (await (await request.get(`${BASE}/api/kb/canon/docs?limit=50`)).json()) as {
    id: string;
    path: string;
    source_relative: string;
  }[];
  const doc = docs.find((d) => d.path.endsWith("kitchen-sink.html"));
  expect(doc).toBeTruthy();
  const r = await request.post(`${BASE}/api/kb/canon/review/${doc!.id}/comments`, {
    data: { body: BODY, anchor: { kind: "file" }, author: "you" },
  });
  expect(r.status()).toBe(201);

  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`${BASE}/a/canon/${doc!.source_relative}`);
  await page.locator('[data-kb-act="dock-comments"]').click();
  const panel = page.getByRole("complementary", { name: "comments" });
  const row = panel.locator(".cp__row", { hasText: BODY });
  await expect(row).toBeVisible({ timeout: 10_000 });
  await expect(row.getByRole("button", { name: "resolve" })).toBeVisible();

  const menu = await openCommentMenu(page, row);
  for (const name of ["cite", "tags", "make private", "delete comment"]) {
    await expect(menu.getByRole("menuitem", { name })).toBeVisible();
  }
  await menu.getByRole("menuitem", { name: "make private" }).click();
  await expect(row.locator(".cp__note-lock")).toBeVisible({ timeout: 10_000 });
});
