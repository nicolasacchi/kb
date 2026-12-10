import { expect, test, type Page } from "@playwright/test";
import { FEATURE_BRANCH, TEXT_NEEDLE } from "./fixture-repo";
import { BASE, REPO_NAME } from "./helpers";
import { LONG_PATH, LONG_PATH_NOBREAK, MOCK_SID, SESSION_DIFF_PATH, mockSessionDiff } from "./phone2-find-mocks";
import {
  cwLive,
  cwMade,
  cwRequestClose,
  expectTapHeight,
  installCloseWatcherStub,
  keyboard,
  noHorizontalOverflow,
  sweepTargets,
} from "./phone2-probe";

/// v0.44 X2 (A9.f7) - V80-R7's touch-target floor, asserted in a browser. PHUI2 unit 0b split this
/// file per surface (a pure move: same describe title, same test titles, same assertions). R7 swept six
/// pages (Home, Search, Reader, Reviews, Room, review-diff) with `min-height: 44px` / padding +
/// negative-margin hit-slop under `@media (pointer: coarse)`; `hasTouch` + `isMobile` make the pointer
/// coarse, so the real media query applies.

test.describe("V80-R7 touch targets are >= 44px on the six named pages (A9.f7)", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("Search", async ({ page }) => {
    await page.goto(`${BASE}/search?q=fixture`);
    await expectTapHeight(page, ".kbc-searchpage__input");
  });
});

/// PH2-CFIND - the find surfaces on a phone: Search, Omnibox, Branches, Session diff, plus the 16 px / 44 px
/// sweep on Todos and Compare. Every interactive box is a 44 px target and no page scrolls sideways at 360 and
/// 390. The allow-lists name what is deliberately inline text or owned elsewhere:
///  - `.kbc-metaline a` and `.kbc-todos__hint a`: a link inside a sentence (the paper's rule 7 exempts inline
///    text links);
///  - `input[type=checkbox]`: a native checkbox whose LABEL is the 44 px target (`.kbc-compare__dots-toggle`);
///  - `.kbc-codeview *`: the code surface;
///  - `.kbc-reftypeahead__list *`: the typeahead popover rows (shared with the branch filter, not drawn closed).
///  - Roots are the page's own phone chrome, not the whole page: the per-row inline chips and links of the
///    branch rows and the shared review tabs belong to other surfaces (`ReviewTabs` is owned by the review units).
const FIND_ALLOW = [".kbc-metaline a", ".kbc-todos__hint a", "input[type=checkbox]", ".kbc-codeview *", ".kbc-reftypeahead__list *"];

/** `sweepTargets` over several roots, flattened. */
async function sweepRoots(page: Page, roots: string[], allow: string[] = FIND_ALLOW) {
  const out: { sel: string; w: number; h: number }[] = [];
  for (const r of roots) out.push(...(await sweepTargets(page, r, allow)));
  return out;
}

for (const size of [
  { width: 390, height: 760 },
  { width: 360, height: 640 },
]) {
  test.describe(`find pages at ${size.width}x${size.height}`, () => {
    test.use({ viewport: size, hasTouch: true, isMobile: true });

    test("Search: sticky query row, Group-by chip, no preview, 44 px targets", async ({ page }) => {
      await page.goto(`${BASE}/search?q=fixture`);
      const row = page.locator(".kbc-searchpage__head--phone");
      await expect(row).toBeVisible({ timeout: 15_000 });
      // Chrome above the first result stays within the enforced cap of phone2-caps.json (c-search-first-row-top).
      const resultRow = page.locator(".kbc-search__row").first();
      await expect(resultRow).toBeVisible();
      const firstY = (await resultRow.boundingBox())!.y;
      expect(firstY, "first result row y").toBeLessThanOrEqual(224);
      // The active-row accent is a keyboard cursor: not painted under a coarse pointer.
      const shadow = await resultRow.evaluate((el) => {
        el.classList.add("is-active");
        const cs = getComputedStyle(el);
        const r = { shadow: cs.boxShadow, bg: cs.backgroundColor };
        el.classList.remove("is-active");
        return r;
      });
      expect(shadow.shadow).toBe("none");
      expect(shadow.bg).toBe("rgba(0, 0, 0, 0)");
      await expectTapHeight(page, ".kbc-searchpage__input");
      await expectTapHeight(page, "[data-kbc-search-filter]");
      await expectTapHeight(page, "[data-kbc-search-more]");
      await expectTapHeight(page, ".kbc-searchpage__groupchip-select");
      // The preview is not drawn on a phone and the key-chord copy is gone.
      await expect(page.locator(".kbc-searchpreview")).toHaveCount(0);
      await expect(page.locator(".kbc-searchpage")).not.toContainText(/Alt-[rs\[\]]/);
      // The h1 stays in the DOM (the heading outline) but is visually hidden.
      await expect(page.getByRole("heading", { level: 1, name: "Search" })).toHaveCount(1);
      expect(await noHorizontalOverflow(page)).toBe(0);
    });

    test("Search: the query row stays pinned under the topbar while the page scrolls", async ({ page }) => {
      await page.goto(`${BASE}/search?q=fixture`);
      await expect(page.locator(".kbc-search__row").first()).toBeVisible({ timeout: 15_000 });
      const top = await page.evaluate(() => {
        const scroller = document.querySelector<HTMLElement>(".kbc-approute")!;
        scroller.scrollTop = scroller.scrollHeight;
        return document.querySelector(".kbc-searchpage__head--phone")!.getBoundingClientRect().top;
      });
      const bar = await page.locator(".kbc-topbar").boundingBox();
      expect(Math.abs(top - (bar!.y + bar!.height))).toBeLessThanOrEqual(1);
    });

    test("Search: the Filter sheet toggles a facet through the query box and holds no state", async ({ page }) => {
      await page.goto(`${BASE}/search?q=fixture`);
      const input = page.getByRole("textbox", { name: "search query" });
      await expect(input).toBeVisible({ timeout: 15_000 });
      await page.locator("[data-kbc-search-filter]").click();
      const dlg = page.getByRole("dialog", { name: "Filter and refine" });
      await expect(dlg).toBeVisible();
      await dlg.getByRole("switch", { name: /Facets/ }).click();
      // The sheet wrote `facets:1` into the visible query text, and the Filter count follows the parse.
      await expect(input).toHaveValue(/facets:1/);
      await expect(page.locator("[data-kbc-search-filter] .kb-ibtn__badge")).toHaveText("1");
      await dlg.getByRole("switch", { name: /Facets/ }).click();
      await expect(input).not.toHaveValue(/facets:1/);
      // A prefix row writes through the same box and closes the sheet.
      await dlg.getByRole("button", { name: /symbols prefix/ }).click();
      await expect(input).toHaveValue(/^@/);
      await expect(dlg).toBeHidden();
    });

    test("Search: Group by writes a group: clause", async ({ page }) => {
      await page.goto(`${BASE}/search?q=fixture`);
      const input = page.getByRole("textbox", { name: "search query" });
      await expect(input).toBeVisible({ timeout: 15_000 });
      await page.getByLabel("Group by").selectOption("file");
      await expect(input).toHaveValue(/group:file/);
    });

    test("Branches: one 44 px hero row, a More sheet reaching the three links, scroll rows", async ({ page }) => {
      await page.goto(`${BASE}/r/${REPO_NAME}/~branches`);
      const hero = page.locator("[data-kbc-branches-hero]");
      await expect(hero).toBeVisible({ timeout: 15_000 });
      const box = await hero.boundingBox();
      expect(box!.height).toBeGreaterThanOrEqual(43.5);
      expect(box!.height).toBeLessThanOrEqual(48);
      await expect(hero.locator("[data-kbc-branches-hero-name]")).toHaveText("main");
      await expect(hero.locator("[data-kbc-branches-hero-default]")).toHaveText("default");
      await hero.locator("[data-kbc-branches-hero-more]").click();
      const dlg = page.getByRole("dialog", { name: "Default branch shortcuts" });
      await expect(dlg).toBeVisible();
      await expect(dlg.locator("[data-kbc-branches-hero-browse]")).toBeVisible();
      await expect(dlg.locator("[data-kbc-branches-hero-compare]")).toBeVisible();
      await expect(dlg.locator("[data-kbc-branches-hero-reviews]")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dlg).toBeHidden();
      // The eight views are one scrolling row; Suggested and the raw table start closed.
      const sel = page.locator(".kbc-bviews__selector");
      expect(await sel.evaluate((e) => getComputedStyle(e).flexWrap)).toBe("nowrap");
      await expect(page.locator("[data-kbc-ranked-fold]")).not.toHaveAttribute("open", "");
      await expect(page.locator("[data-kbc-browse]")).not.toHaveAttribute("open", "");
      expect(
        await sweepRoots(page, [".kbc-landing-hero", ".kbc-bviews__selector-row", ".kbc-bviews__filterrow", ".kbc-ranked__summary", ".kbc-browse__summary"]),
        "Branches: boxes under 44",
      ).toEqual([]);
      expect(await noHorizontalOverflow(page)).toBe(0);
    });

    test("Branches: density and the conflict radar live in the More sheet", async ({ page }) => {
      await page.goto(`${BASE}/r/${REPO_NAME}/~branches`);
      await expect(page.locator("[data-kbc-bviews-fav]")).toBeVisible({ timeout: 15_000 });
      await expect(page.locator("[data-kbc-bviews-fav]")).toHaveAttribute("aria-pressed", "false");
      await page.locator("[data-kbc-bviews-more]").click();
      const dlg = page.getByRole("dialog", { name: "Branch view options" });
      await expect(dlg.locator("[data-kbc-bviews-density]")).toBeVisible();
      await expect(dlg.locator("[data-kbc-bviews-radar]")).toBeVisible();
    });

    test("Todos: 16 px inputs, 44 px targets, no sideways scroll", async ({ page }) => {
      await page.goto(`${BASE}/r/${REPO_NAME}/~todos`);
      await expect(page.locator(".kbc-todos")).toBeVisible({ timeout: 15_000 });
      expect(await sweepRoots(page, [".kbc-todos"]), "Todos: boxes under 44").toEqual([]);
      const search = page.locator(".kbc-todos__search");
      if (await search.count()) expect(await search.evaluate((e) => parseFloat(getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
      expect(await noHorizontalOverflow(page)).toBe(0);
    });

    test("Compare: 16 px inputs, 44 px targets, no sideways scroll", async ({ page }) => {
      await page.goto(`${BASE}/r/${REPO_NAME}/~compare?from=main&to=${FEATURE_BRANCH}`);
      await expect(page.locator(".kbc-compare")).toBeVisible({ timeout: 15_000 });
      await expect(page.locator(".kbc-filechange").first()).toBeVisible({ timeout: 15_000 });
      expect(
        await sweepRoots(page, [".kbc-compare__head", ".kbc-compare__rangediff-link", ".kbc-compare__commits", ".kbc-compare__files"]),
        "Compare: boxes under 44",
      ).toEqual([]);
      for (const f of await page.locator(".kbc-compare__head input").all()) {
        if (await f.isVisible()) expect(await f.evaluate((e) => parseFloat(getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
      }
      expect(await noHorizontalOverflow(page)).toBe(0);
    });

    test("Session diff: a 120-char path neither overflows nor shrinks a target", async ({ page }) => {
      expect(LONG_PATH.length).toBeGreaterThanOrEqual(120);
      expect(LONG_PATH_NOBREAK.length).toBeGreaterThanOrEqual(120);
      await mockSessionDiff(page);
      await page.goto(`${BASE}${SESSION_DIFF_PATH}`);
      await expect(page.locator(".kbc-sessiondiff__files li").first()).toBeVisible({ timeout: 15_000 });
      expect(await noHorizontalOverflow(page)).toBe(0);
      // Title is one line; the session id lives in the meta line; Save is an icon button in the header.
      await expect(page.locator(".kbc-sessiondiff .kbc-metaline")).toContainText(MOCK_SID);
      const save = page.locator("[data-kbc-save-set-btn]");
      await expect(save).toHaveAccessibleName("Save as reading set");
      await expectTapHeight(page, "[data-kbc-save-set-btn]");
      expect(await sweepRoots(page, [".kbc-sessiondiff"]), "Session diff: boxes under 44").toEqual([]);
    });

    test("Session diff: the loopback refusal is a short StateCard with the long text behind a disclosure", async ({ page }) => {
      await mockSessionDiff(page, "refused");
      await page.goto(`${BASE}${SESSION_DIFF_PATH}`);
      const err = page.locator("[data-kbc-sessiondiff-error]");
      await expect(err).toBeVisible({ timeout: 15_000 });
      await expect(err.locator(".kb-statecard")).toBeVisible();
      await expect(err.locator("details")).not.toHaveAttribute("open", "");
      expect(await noHorizontalOverflow(page)).toBe(0);
    });
  });
}

/// PH2-CFIND - the Omnibox as a phone overlay: it closes through the platform close request exactly once, it
/// keeps the input focused while the soft keyboard (modelled at vvh 480) is up and still shows result rows.
test.describe("Omnibox on a phone", () => {
  test.use({ viewport: { width: 390, height: 760 }, hasTouch: true, isMobile: true });

  const open = async (page: Page, navigate = true): Promise<void> => {
    if (navigate) await page.goto(`${BASE}/r/${REPO_NAME}`);
    const dialog = page.getByRole("dialog", { name: "search" });
    await expect(async () => {
      if (!(await dialog.isVisible())) await page.locator(".kbc-topbar__search").first().click();
      await expect(dialog).toBeVisible({ timeout: 2_000 });
    }).toPass({ timeout: 15_000 });
  };

  test("fills the viewport, 44 px close and input, no key legend", async ({ page }) => {
    await open(page);
    const box = await page.locator(".kbc-omnibox").boundingBox();
    expect(box!.y).toBeLessThanOrEqual(1);
    expect(box!.width).toBeGreaterThanOrEqual(389);
    await expectTapHeight(page, ".kbc-omnibox__input");
    await expectTapHeight(page, ".kbc-omnibox__close");
    await expect(page.locator(".kbc-omnibox__legend")).toBeHidden();
    await expect(page.locator(".kbc-omnibox__foot")).toBeHidden();
    expect(await page.locator(".kbc-omnibox__input").evaluate((e) => parseFloat(getComputedStyle(e).fontSize))).toBeGreaterThanOrEqual(16);
    expect(await page.locator(".kbc-omnibox__input").getAttribute("placeholder")).toBe("Search, @ symbols, # files");
    expect(await sweepTargets(page, ".kbc-omnibox", [".kbc-omnibox__body *"]), "Omnibox: boxes under 44").toEqual([]);
    expect(await noHorizontalOverflow(page)).toBe(0);
    await page.locator(".kbc-omnibox__close").click();
    await expect(page.getByRole("dialog", { name: "search" })).toBeHidden();
  });

  test("the platform close request closes it once", async ({ page }) => {
    await installCloseWatcherStub(page);
    await open(page);
    expect(await cwLive(page)).toBe(1);
    await cwRequestClose(page);
    await expect(page.getByRole("dialog", { name: "search" })).toBeHidden();
    expect(await cwLive(page)).toBe(0);
    // A second open (same page: the stub's counters survive) is a fresh watcher, not a leftover.
    const made = await cwMade(page);
    await open(page, false);
    expect(await cwMade(page)).toBe(made + 1);
    expect(await cwLive(page)).toBe(1);
  });

  test("with the keyboard up (vvh 480) the input keeps focus, rows stay above it, Escape closes once", async ({ page }) => {
    await open(page);
    await page.locator(".kbc-omnibox__input").fill(TEXT_NEEDLE);
    await keyboard(page, 390, 760, 480);
    const focused = await page.evaluate(() => document.activeElement?.classList.contains("kbc-omnibox__input"));
    expect(focused).toBe(true);
    const dlg = await page.locator(".kbc-omnibox").boundingBox();
    expect(dlg!.y + dlg!.height).toBeLessThanOrEqual(480.5);
    const rows = await page.locator(".kbc-omnibox__body [role=option]").evaluateAll((els) =>
      els.map((e) => e.getBoundingClientRect()).filter((r) => r.height > 0 && r.bottom <= 480.5).length,
    );
    expect(rows).toBeGreaterThanOrEqual(2);
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog", { name: "search" })).toBeHidden();
    // Closed once: the overlay is gone and a reopen shows exactly one dialog, not a stacked leftover.
    await open(page, false);
    await expect(page.getByRole("dialog", { name: "search" })).toHaveCount(1);
  });
});
