import { test, expect } from "./test";
import { BASE } from "./helpers";

// Regression (plan do-a-big-review-staged-wave): the top buttons + sitewide
// links dropped the active kb when navigating away from a reader in a
// NON-first kb — every link fell back to kbs[0] (the first corpus). The
// reader keeps its kb in the URL PATH (/a/:kb/*) while the section views read
// ?kb=, and the nav builders only saw the query string, so on a reader the
// path kb was invisible to them. A single source of truth (useExplicitKb)
// now carries the path kb into every destination.
//
// Here `nocode` is a document corpus that is not the default (`canon` is), so a
// regression would visibly snap these links/pill back to `canon`. The Memory
// door carries no kb: it would narrow the page to what is visible to that kb.
test.describe("kb-space continuity across the top nav", () => {
  const DOORS = ["Search", "Worklog", "Lists"];

  // invariant:33
  test("reading an artifact in another kb keeps that kb on every top link", async ({
    page,
  }) => {
    // index.html is seeded into the `nocode` corpus by global-setup.
    await page.goto(`${BASE}/a/nocode/index.html`);

    // The workspace pill mirrors the path kb, not the first corpus.
    await expect(page.locator(".kb-ws-name")).toHaveText("nocode");

    // Standalone section links carry ?kb=nocode …
    const doors = page.getByRole("navigation", { name: "Primary" });
    for (const name of DOORS) {
      await expect(doors.getByRole("link", { name })).toHaveAttribute(
        "href",
        /[?&]kb=nocode(&|$)/,
      );
    }
    // … and the Library door (the gallery root) too.
    await expect(doors.getByRole("link", { name: "Library" })).toHaveAttribute(
      "href",
      /^\/\?kb=nocode$/,
    );

    await expect(doors.getByRole("link", { name: "Memory" })).toHaveAttribute("href", "/memory");

    // Following a link actually lands on the kb-scoped route — not canon.
    await page
      .getByRole("navigation", { name: "Primary" })
      .getByRole("link", { name: "Search" })
      .click();
    await expect(page).toHaveURL(/\/search\?kb=nocode$/);
    await expect(page.locator(".kb-ws-name")).toHaveText("nocode");
  });

  test("from an open memory the doors lead back to the last document corpus", async ({ page }) => {
    await page.goto(`${BASE}/?kb=nocode`);
    await expect(page.locator(".kb-card").first()).toBeVisible();
    // Inside the app, not a reload: the way back is this tab's last gallery.
    await page.evaluate(() => {
      window.history.pushState({}, "", "/a/mem/pref-tabs.html");
      window.dispatchEvent(new PopStateEvent("popstate"));
    });
    // The page is about the memory, and says so.
    await expect(page.locator(".kb-ws-name")).toHaveText("mem");
    await expect(page.locator(".detail__frame")).toBeVisible();
    const doors = page.getByRole("navigation", { name: "Primary" });
    await expect(doors.getByRole("link", { name: "Library" })).toHaveAttribute("href", "/?kb=nocode");
    await expect(doors.getByRole("link", { name: "Search" })).toHaveAttribute("href", "/search?kb=nocode");
    await expect(doors.getByRole("link", { name: "Memory" })).toHaveAttribute("href", "/memory");
  });

  test("switching the workspace pill on a section view re-scopes it in place", async ({
    page,
  }) => {
    // Pre-fix this jumped to the gallery from any non-gallery view; now it
    // stays on /search and only swaps the kb. (Switching off a READER still
    // leaves to the gallery — covered in spa-views.spec.ts — because the
    // open artifact belongs to the old kb.)
    await page.goto(`${BASE}/search?kb=mem`);
    await expect(page.locator(".kb-ws-name")).toHaveText("mem");

    await page.locator(".kb-selector-wrap .kb-ws").click();
    await page.getByRole("option", { name: /canon/ }).click();
    await expect(page).toHaveURL(/\/search\?kb=canon$/);
    await expect(page.locator(".kb-ws-name")).toHaveText("canon");
  });

  test("a bare / opens the corpus chosen last, never a memory corpus", async ({ page }) => {
    await page.goto(`${BASE}/?kb=nocode`);
    await expect(page.locator(".kb-card").first()).toBeVisible();
    // A look at a memory does not replace the choice.
    await page.goto(`${BASE}/a/mem/pref-tabs.html`);
    await expect(page.locator(".detail__frame")).toBeVisible();
    await page.goto(`${BASE}/`);
    await expect(page).toHaveURL(/\/\?kb=nocode$/);
    await expect(page.locator(".kb-ws-name")).toHaveText("nocode");
  });
});
