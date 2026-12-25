import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { noHorizontalOverflow } from "./fixtures/phone2-probe";
import { cleanupPhone2, seedPhone2, type Phone2Seed } from "./fixtures/phone2-fixtures";

// PH2-TRIAGE-A (PHUI2) - Memory, Lists, a list's detail and Notes on a phone. At 390x760 with touch: a memory row
// has no hover strip (its verbs live in a More sheet), Pin and More are 44 px, the head is one line and the filter
// opens from a Search icon; a list card has Pin, More and one 44 px Play; a list's title row is
// [back][title][Pin][More] with the rare verbs in a sheet; an entry's read mark is a visible 44 px target that
// opens a sheet whose Move up reorders (no hover, no drag); a note opened from the list scrolls its editor into
// view with a way back. At 1280 the desktop DOM is unchanged (the desktop-DOM hashes are the byte proof; the
// assertions at the end are the readable twin). The caps in phone2-caps.json are enforced by the triage probe.

const TOUCH = { hasTouch: true, isMobile: true } as const;

/** Interactive boxes under any of `roots` smaller than 44 px either way (the probe's sweep, over several roots). */
async function small(page: Page, roots: string[], allow: string[] = []): Promise<string[]> {
  return page.evaluate(
    ({ roots, allow }) => {
      const interactive =
        'a[href], button, input:not([type="hidden"]), select, textarea, summary, [role="button"], [role="tab"], [role="link"], [tabindex]:not([tabindex="-1"])';
      const out: string[] = [];
      for (const root of roots) {
        for (const host of document.querySelectorAll(root)) {
          for (const el of [host, ...host.querySelectorAll(interactive)]) {
            if (!el.matches(interactive)) continue;
            if (allow.some((a) => el.matches(a))) continue;
            const r = el.getBoundingClientRect();
            if (r.width === 0 || r.height === 0) continue;
            const cs = getComputedStyle(el);
            if (cs.visibility === "hidden" || cs.display === "none") continue;
            if (r.width < 43.5 || r.height < 43.5) {
              const cls = [...el.classList].slice(0, 2).map((c) => `.${c}`).join("");
              out.push(`${el.tagName.toLowerCase()}${cls} ${Math.round(r.width)}x${Math.round(r.height)}`);
            }
          }
        }
      }
      return out;
    },
    { roots, allow },
  );
}

const box = async (page: Page, sel: string) => {
  const b = await page.locator(sel).first().boundingBox();
  expect(b, sel).not.toBeNull();
  return b!;
};

test.describe("memory (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  test("a row has no strip: the title keeps its width, Pin and More are 44 px", async ({ page }) => {
    await page.goto(`${BASE}/memory`);
    const row = page.getByTestId("memory-item").first();
    await expect(row).toBeVisible({ timeout: 10_000 });
    await expect(page.locator(".kb-mem__strip")).toHaveCount(0);
    await expect(page.getByTestId("memory-forget")).toHaveCount(0);
    const title = (await row.locator(".kb-mem__title").boundingBox())!;
    expect(title.width, "row title width").toBeGreaterThanOrEqual(180);
    for (const id of ["memory-pin", "memory-more"]) {
      const b = (await row.getByTestId(id).boundingBox())!;
      expect(b.width, id).toBeGreaterThanOrEqual(43.5);
      expect(b.height, id).toBeGreaterThanOrEqual(43.5);
    }
    await expect(row.getByTestId("memory-pin")).toHaveAttribute("aria-pressed", /true|false/);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(1);
  });

  test("More lists lineage, provenance, promote and forget, and Escape closes it once", async ({ page }) => {
    await page.goto(`${BASE}/memory`);
    const row = page.getByTestId("memory-item").first();
    await expect(row).toBeVisible({ timeout: 10_000 });
    await row.getByTestId("memory-more").tap();
    const sheet = page.getByRole("dialog", { name: "memory actions" });
    await expect(sheet).toBeVisible();
    for (const id of ["lineage", "provenance", "promote", "forget"])
      await expect(sheet.getByTestId(`memory-act-${id}`)).toBeVisible();
    const url = page.url();
    await page.keyboard.press("Escape");
    await expect(sheet).toHaveCount(0);
    expect(page.url(), "a sheet closes without a history entry").toBe(url);
  });

  test("Forget asks first; cancelling keeps every memory", async ({ page }) => {
    await page.goto(`${BASE}/memory`);
    const items = page.getByTestId("memory-item");
    await expect(items.first()).toBeVisible({ timeout: 10_000 });
    const before = await items.count();
    await items.first().getByTestId("memory-more").tap();
    await page.getByTestId("memory-act-forget").tap();
    const go = page.locator(".confirm__go");
    await expect(go).toBeVisible();
    await page.locator(".confirm__cancel").tap();
    await expect(go).toHaveCount(0);
    await page.waitForTimeout(300);
    expect(await items.count()).toBe(before);
  });

  test("the head is one line; scope tabs are a 44 px row; the filter opens from a Search icon", async ({ page }) => {
    await page.goto(`${BASE}/memory`);
    await expect(page.getByTestId("memory-item").first()).toBeVisible({ timeout: 10_000 });
    const h1 = await box(page, ".kb-mem__head h1");
    const meta = await box(page, ".kb-mem__head-meta");
    expect(Math.abs(h1.y - meta.y), "title and count share one line").toBeLessThan(h1.height);
    expect(h1.height).toBeLessThan(40);
    for (const s of ["all", "global", "project"]) {
      const b = await box(page, `[data-testid="memory-scope-${s}"]`);
      expect(b.height, s).toBeGreaterThanOrEqual(43.5);
    }
    await expect(page.locator(".kb-mem__search")).toHaveCount(0);
    await page.getByTestId("memory-filter-toggle").tap();
    const input = page.getByLabel("filter memories", { exact: true }).and(page.locator("input"));
    await expect(input).toBeVisible();
    expect(await input.evaluate((el) => getComputedStyle(el).fontSize)).toBe("16px");
    await page.getByTestId("memory-sort").tap();
    const order = page.getByTestId("memory-sort-unverified");
    await expect(order).toHaveAttribute("aria-checked", "false");
    const b = await box(page, '[data-testid="memory-sort-unverified"]');
    expect(b.height, "an order in the menu").toBeGreaterThanOrEqual(43.5);
    await order.tap();
    await expect(page).toHaveURL(/[?&]sort=unverified(&|$)/);
  });

  test("no owned target is under 44 px", async ({ page }) => {
    await page.goto(`${BASE}/memory`);
    await expect(page.getByTestId("memory-item").first()).toBeVisible({ timeout: 10_000 });
    // The row's chips (provenance, link chips, citations) and the decay charts belong to other units.
    const bad = await small(page, [".kb-mem__head", ".kb-mem__bar", ".kb-mem__row .kb-mem__actions", ".kb-mem__row .kb-mem__title", ".kb-mem__decay-ctl"]);
    expect(bad).toEqual([]);
  });
});

test.describe("lists (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });
  test.setTimeout(120_000);

  let seed: Phone2Seed | null = null;
  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    seed = await seedPhone2(request).catch(() => null);
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    await cleanupPhone2(request, seed);
    await request.dispose();
  });

  test("a card has Pin, More and one 44 px Play; New reading list is a header Plus", async ({ page }) => {
    test.skip(!seed?.list, "the probe seed could not create a list");
    await page.goto(`${BASE}/lists`);
    const card = page.getByTestId("list-card").filter({ hasText: "phone2 probe list" }).first();
    await expect(card).toBeVisible({ timeout: 10_000 });
    for (const id of ["list-card-pin", "list-card-more", "list-card-continue"]) {
      const b = (await card.getByTestId(id).boundingBox())!;
      expect(b.width, id).toBeGreaterThanOrEqual(43.5);
      expect(b.height, id).toBeGreaterThanOrEqual(43.5);
    }
    await expect(card.getByRole("button", { name: "Continue reading" })).toHaveCount(1);
    await card.getByTestId("list-card-more").tap();
    await expect(page.getByTestId("list-card-archive")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByLabel("new list title")).toHaveCount(0);
    await page.getByTestId("lists-new-toggle").tap();
    const input = page.getByLabel("new list title");
    await expect(input).toBeVisible();
    expect(await input.evaluate((el) => getComputedStyle(el).fontSize)).toBe("16px");
    const bad = await small(page, [".kb-lists__head", ".kb-lists__new", ".kb-list-card"]);
    expect(bad).toEqual([]);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(1);
  });

  test("a list's title row is [back][title][Pin][More]; More holds the rare verbs", async ({ page }) => {
    test.skip(!seed?.list, "the probe seed could not create a list");
    await page.goto(`${BASE}/lists/${seed!.list!.kb}/${seed!.list!.id}`);
    await expect(page.getByTestId("list-entry").first()).toBeVisible({ timeout: 10_000 });
    const back = await box(page, ".kb-listd__back");
    const pin = await box(page, '[data-testid="listd-pin"]');
    const more = await box(page, '[data-testid="listd-more"]');
    const title = await box(page, ".kb-listd__title");
    expect(back.x).toBeLessThan(title.x);
    expect(title.x).toBeLessThan(pin.x);
    expect(pin.x).toBeLessThan(more.x);
    for (const b of [back, pin, more]) {
      expect(b.width).toBeGreaterThanOrEqual(43.5);
      expect(b.height).toBeGreaterThanOrEqual(43.5);
    }
    await expect(page.locator(".kb-listd__title-btn .kb-listd__pen")).toBeVisible();
    await expect(page.locator(".kb-listd__foot")).toHaveCount(0);
    await page.getByTestId("listd-more").tap();
    const sheet = page.getByRole("dialog", { name: "list actions" });
    for (const id of ["archive", "share", "delete"]) await expect(sheet.getByTestId(`listd-${id}`)).toBeVisible();
    // Link rows are drawn through the route's renderLink (no testid): find them by name.
    for (const name of ["Open as board", "Export markdown", "Export json"])
      await expect(sheet.getByRole("link", { name })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(sheet).toHaveCount(0);
    // Delete asks first; cancelling keeps the list.
    await page.getByTestId("listd-more").tap();
    await page.getByTestId("listd-delete").tap();
    await expect(page.locator(".confirm__go")).toBeVisible();
    await page.locator(".confirm__cancel").tap();
    await expect(page.getByTestId("list-detail")).toBeVisible();
  });

  test("an entry's read mark is a 44 px target; its sheet moves the entry up with no hover and no drag", async ({ page }) => {
    test.skip(!seed?.list, "the probe seed could not create a list");
    await page.goto(`${BASE}/lists/${seed!.list!.kb}/${seed!.list!.id}`);
    const rows = page.getByTestId("list-entry");
    await expect(rows.nth(1)).toBeVisible({ timeout: 10_000 });
    await expect(rows.first()).not.toHaveAttribute("draggable", /.*/);
    const ids = async () => rows.evaluateAll((els) => els.map((e) => (e as HTMLElement).dataset.entryId));
    const before = await ids();
    const mark = rows.nth(1).locator("button.kb-listd__dot");
    const mb = (await mark.boundingBox())!;
    expect(mb.width).toBeGreaterThanOrEqual(43.5);
    expect(mb.height).toBeGreaterThanOrEqual(43.5);
    await expect(mark).toHaveAttribute("aria-label", /^read state: /);
    await mark.tap();
    const sheet = page.getByRole("dialog", { name: "entry actions" });
    await expect(sheet).toBeVisible();
    for (const id of ["up", "down", "note", "remove"]) await expect(sheet.getByTestId(`entry-act-${id}`)).toBeVisible();
    await sheet.getByTestId("entry-act-up").tap();
    await expect(sheet).toHaveCount(0);
    await expect.poll(ids, { timeout: 10_000 }).toEqual([before[1], before[0], ...before.slice(2)]);
    const bad = await small(page, [".kb-listd__head", ".kb-listd__row", ".kb-listd__add"]);
    expect(bad).toEqual([]);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(1);
  });
});

test.describe("notes (390x760)", () => {
  test.use({ viewport: { width: 390, height: 760 }, ...TOUCH });

  let noteId: string | null = null;
  test.beforeAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    const kbs = (await (await request.get(`${BASE}/api/kbs`)).json()) as { name: string }[];
    const r = await request.post(`${BASE}/api/kb/${encodeURIComponent(kbs[0].name)}/notes`, {
      data: { title: "phone2 triage note", body_md: "- [ ] one\n- [ ] two\n" },
    });
    if (r.ok()) noteId = ((await r.json()) as { id: string }).id;
    await request.dispose();
  });
  test.afterAll(async ({ playwright }) => {
    if (!noteId) return;
    const request = await playwright.request.newContext();
    const kbs = (await (await request.get(`${BASE}/api/kbs`)).json()) as { name: string }[];
    await request.delete(`${BASE}/api/kb/${encodeURIComponent(kbs[0].name)}/notes/${noteId}`).catch(() => undefined);
    await request.dispose();
  });

  test("one 44 px head row, 44 px note rows, and the filter opens from a Search icon", async ({ page }) => {
    test.skip(!noteId, "the note could not be created");
    await page.goto(`${BASE}/notes`);
    const row = page.locator(`.kb-notes__main .kb-note-row[data-note-id="${noteId}"]`);
    await expect(row).toBeVisible({ timeout: 10_000 });
    const head = await box(page, ".kb-notes__head");
    expect(head.height, "head is one row").toBeLessThanOrEqual(64);
    expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
    await expect(page.locator(".kb-notes__search")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "New note", exact: true })).toBeVisible();
    await page.getByTestId("notes-filter-toggle").tap();
    const input = page.locator(".kb-notes__search");
    await expect(input).toBeVisible();
    expect(await input.evaluate((el) => getComputedStyle(el).fontSize)).toBe("16px");
    const bad = await small(page, [".kb-notes__head", ".kb-notes__main .kb-note-row", ".kb-notes-panel__new", ".kb-notes-panel__start"]);
    expect(bad).toEqual([]);
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(1);
  });

  test("opening a note brings its editor into view with a back control; Pen and More are 44 px", async ({ page }) => {
    test.skip(!noteId, "the note could not be created");
    await page.goto(`${BASE}/notes`);
    const row = page.locator(`.kb-notes__main .kb-note-row[data-note-id="${noteId}"]`);
    await expect(row).toBeVisible({ timeout: 10_000 });
    await row.tap();
    const editor = page.locator(`.kb-note[data-note-id="${noteId}"]`);
    await expect(editor).toBeVisible({ timeout: 10_000 });
    await expect
      .poll(async () => {
        const b = await editor.boundingBox();
        return b ? b.y >= -1 && b.y < 760 : false;
      })
      .toBe(true);
    await expect(page.getByTestId("notes-back")).toBeVisible();
    for (const id of ["note-edit", "note-more"]) {
      const b = (await page.getByTestId(id).boundingBox())!;
      expect(b.width, id).toBeGreaterThanOrEqual(43.5);
      expect(b.height, id).toBeGreaterThanOrEqual(43.5);
    }
    await page.getByTestId("note-more").tap();
    await expect(page.getByTestId("note-delete")).toBeVisible();
    await page.keyboard.press("Escape");
    await page.getByTestId("notes-back").tap();
    await expect(page).not.toHaveURL(/focus=/);
    await expect(editor).toHaveCount(0);
  });
});

// The desktop DOM is unchanged: the hover strip and the text buttons are still there at 1280.
test.describe("desktop (1280x800)", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("a memory row keeps its hover strip, Forget and the aria-expanded More", async ({ page }) => {
    await page.goto(`${BASE}/memory`);
    const row = page.getByTestId("memory-item").first();
    await expect(row).toBeVisible({ timeout: 10_000 });
    await expect(row.locator(".kb-mem__strip")).toHaveCount(1);
    await expect(row.getByTestId("memory-forget")).toHaveCount(1);
    await expect(row.getByTestId("memory-more")).toHaveAttribute("aria-expanded", "false");
    await expect(page.getByTestId("memory-pin")).toHaveCount(0);
    await expect(page.getByTestId("memory-filter-toggle")).toHaveCount(0);
  });

  test("lists and notes keep their text controls", async ({ page }) => {
    await page.goto(`${BASE}/lists`);
    await expect(page.getByTestId("lists-view")).toBeVisible();
    await expect(page.getByLabel("new list title")).toBeVisible();
    await expect(page.getByTestId("lists-new-toggle")).toHaveCount(0);
    await page.goto(`${BASE}/notes`);
    await expect(page.getByTestId("notes-view")).toBeVisible();
    await expect(page.locator(".kb-notes__search")).toBeVisible();
    await expect(page.getByRole("button", { name: "+ New note" })).toBeVisible();
    await expect(page.getByTestId("notes-filter-toggle")).toHaveCount(0);
  });
});
