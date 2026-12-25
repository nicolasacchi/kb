import { test, expect, type APIRequestContext, type Page } from "./test";
import { BASE } from "./helpers";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { SIZES, boxOf, noHorizontalOverflow, probeSurface, sweepTargets, type Region, type Size } from "./fixtures/phone2-probe";
import { kitchenSinkId } from "./fixtures/phone2-fixtures";

// PH2-TRIAGE-B - the inbox, the capture sheet and the ambient page on a phone (390x760, touch) plus the desktop
// twins at 1280. The desktop DOM hashes are the byte proof; these are the readable assertions.

const TOUCH = { hasTouch: true, isMobile: true } as const;
const HINT = "kb:inbox:swipe-hint";

let artifactId: string | null = null;
const created: string[] = [];

test.beforeAll(async ({ playwright }) => {
  const request: APIRequestContext = await playwright.request.newContext();
  artifactId = await kitchenSinkId(request).catch(() => null);
  if (artifactId) {
    for (const [author, body] of [
      ["claude", "triageb: agent question nobody answered"],
      ["you", "triageb: my own note"],
    ] as const) {
      const r = await request.post(`${BASE}/api/kb/canon/review/${artifactId}/comments`, { data: { body, author, anchor: { kind: "file" } } });
      if (r.status() === 201) created.push(((await r.json()) as { id: string }).id);
    }
  }
  await request.dispose();
});
test.afterAll(async ({ playwright }) => {
  const request = await playwright.request.newContext();
  if (artifactId) for (const id of created) await request.post(`${BASE}/api/kb/canon/review/${artifactId}/comments/${id}/resolve`).catch(() => undefined);
  await request.dispose();
});

const PROPOSAL = {
  items: [
    { kb: "mem", id: "p_triageb00001", schema: "kb-proposal/1", created_at: 1_700_000_000, title: "triageb proposal", body: "candidate body", category: "memory-user", tags: [], global: true, linked_kbs: [], source: "agent" },
  ],
  total: 1,
};
const mockProposals = (page: Page) => page.route("**/api/proposals*", (r) => r.fulfill({ json: PROPOSAL }));

test.describe("inbox (390x760)", () => {
  test.use({ viewport: SIZES[0], ...TOUCH });

  test("a row has no inline buttons; tapping it shows the thumb rail, 44 px, accent and warn only", async ({ page }) => {
    await page.goto(`${BASE}/inbox`);
    const row = page.locator(".inbox-comment").first();
    await expect(row).toBeVisible();
    await expect(page.locator('[data-kb-act="inbox-resolve"], [data-kb-act="inbox-reply"], [data-kb-act="inbox-archive"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="inbox-thumb-rail"]')).toHaveCount(0);
    await row.locator(".inbox-comment__excerpt").click();
    const rail = page.locator('[data-testid="inbox-thumb-rail"]');
    await expect(rail).toBeVisible();
    for (const b of await rail.locator("button").all()) {
      const box = (await b.boundingBox())!;
      expect(box.width).toBeGreaterThanOrEqual(43.5);
      expect(box.height).toBeGreaterThanOrEqual(43.5);
    }
    const colors = await page.evaluate(() => {
      const c = (sel: string) => {
        const probe = document.createElement("span");
        probe.style.color = getComputedStyle(document.documentElement).getPropertyValue(sel).trim();
        document.body.appendChild(probe);
        const out = getComputedStyle(probe).color;
        probe.remove();
        return out;
      };
      const rail = (n: string) => getComputedStyle(document.querySelector(`.inbox-rail__btn--${n}`)!).color;
      return { resolve: rail("resolve"), reply: rail("reply"), archive: rail("archive"), accent: c("--accent"), warn: c("--warn") };
    });
    expect(colors.resolve).toBe(colors.accent);
    expect(colors.reply).toBe(colors.warn);
    expect(colors.archive).toBe(colors.warn);
  });

  test("an unanswered agent comment carries the 'needs you' mark", async ({ page }) => {
    test.skip(created.length === 0, "seed refused");
    await page.goto(`${BASE}/inbox`);
    await expect(page.locator('.inbox-comment [role="img"][aria-label="needs you"]').first()).toBeVisible();
  });

  test("the page subtitle is gone and nothing under 44 px except the allowed card links", async ({ page }) => {
    await page.goto(`${BASE}/inbox`);
    await expect(page.locator(".inbox-comment").first()).toBeVisible();
    await expect(page.locator(".inbox-view__sub")).toHaveCount(0);
    const small = await sweepTargets(page, ".inbox-view");
    console.log(`PHUI2-TRIAGEB sweep inbox: ${small.map((s) => `${s.sel} ${s.w}x${s.h}`).join("; ") || "none"}`);
    expect(small.filter((s) => /inbox-comment__act|proposal-row__act|inbox-card__archive/.test(s.sel))).toEqual([]);
  });

  test("the swipe hint toast shows once and not again after a reload", async ({ page }) => {
    // Clear the flag on the FIRST load only (sessionStorage survives the reloads below).
    await page.addInitScript((k) => {
      if (!sessionStorage.getItem("triageb-init")) {
        sessionStorage.setItem("triageb-init", "1");
        localStorage.removeItem(k);
      }
    }, HINT);
    await page.goto(`${BASE}/inbox`);
    await expect(page.locator(".kb-toast", { hasText: "Swipe a row right to resolve, left to reply." })).toHaveCount(1);
    expect(await page.evaluate((k) => localStorage.getItem(k), HINT)).toBe("1");
    await page.reload();
    await expect(page.locator(".inbox-comment").first()).toBeVisible();
    await page.waitForTimeout(500);
    await expect(page.locator(".kb-toast", { hasText: "Swipe a row" })).toHaveCount(0);
  });

  test("proposal Approve and Reject are 44 px with an icon and the word", async ({ page }) => {
    await mockProposals(page);
    await page.goto(`${BASE}/inbox`);
    for (const act of ["proposal-approve", "proposal-reject"]) {
      const b = page.locator(`[data-kb-act="${act}"]`);
      await expect(b).toBeVisible();
      const box = (await b.boundingBox())!;
      expect(box.width).toBeGreaterThanOrEqual(43.5);
      expect(box.height).toBeGreaterThanOrEqual(43.5);
      await expect(b.locator("svg")).toHaveCount(1);
    }
    await expect(page.getByRole("button", { name: "Approve" })).toBeVisible();
    await expect(page.locator(".proposals-section__sub")).toHaveCount(0);
  });
});

test.describe("capture sheet (phone)", () => {
  test.use({ viewport: SIZES[0], ...TOUCH });

  const open = async (page: Page) => {
    await page.goto(`${BASE}/`);
    await page.locator('.kb-head [data-kb-act="capture"]').click();
    const dlg = page.getByRole("dialog", { name: "capture files" });
    await expect(dlg).toBeVisible();
    return dlg;
  };

  test("opens a slim sheet with the paste area focused; Options folds title and tags", async ({ page }) => {
    const dlg = await open(page);
    await expect(page.locator("dialog.capture-sheet")).toHaveCount(0);
    expect(await page.evaluate(() => (document.activeElement as HTMLElement | null)?.dataset.testid)).toBe("capture-text");
    await expect(page.locator('[data-testid="capture-title"]')).toBeHidden();
    await expect(page.locator('[data-testid="capture-tags"]')).toBeHidden();
    const opt = dlg.getByRole("button", { name: "Options" });
    await expect(opt).toHaveAttribute("aria-expanded", "false");
    await opt.click();
    await expect(opt).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator('[data-testid="capture-title"]')).toBeVisible();
    await expect(page.locator('[data-testid="capture-tags"]')).toBeVisible();
    const submit = page.locator('[data-testid="capture-submit"]');
    await expect(submit).toContainText("Capture");
    const box = (await submit.boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(43.5);
  });

  test("the Capture button stays on screen at 360x640", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 640 });
    await open(page);
    const box = (await page.locator('[data-testid="capture-submit"]').boundingBox())!;
    expect(box.y + box.height).toBeLessThanOrEqual(640.5);
    expect(box.y).toBeGreaterThanOrEqual(0);
  });

  test("close button closes it", async ({ page }) => {
    await open(page);
    await page.getByRole("button", { name: "close" }).click();
    await expect(page.getByRole("dialog", { name: "capture files" })).toHaveCount(0);
  });

  test("Escape closes it", async ({ page }) => {
    await open(page);
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog", { name: "capture files" })).toHaveCount(0);
    await expect(page.locator('.kb-head [data-kb-act="capture"]')).toBeVisible();
  });
});

test.describe("ambient (phone)", () => {
  test.use({ viewport: SIZES[0], ...TOUCH });

  test("no raw unix seconds, no nested scroll panes, no sideways scroll", async ({ page }) => {
    await page.goto(`${BASE}/ambient`);
    await expect(page.locator('[data-testid="ambient-view"]')).toBeVisible();
    // The view shell renders before the day card's data; the panels the two checks below measure come with
    // the data (after an identity wait of up to 2 s), so let them arrive first.
    await page.locator('[data-testid="ambient-never"]').waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
    const overflowY = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>(".kb-ambient__panel")].map((p) => getComputedStyle(p).overflowY));
    for (const o of overflowY) expect(o).not.toBe("auto");
    expect(await noHorizontalOverflow(page)).toBeLessThanOrEqual(1);
    // Second navigation: the "while you were away" line exists only in since mode. A bare /ambient in a fresh
    // context has no watermark, stays the day card and never renders it, so the raw-seconds check needs a
    // since permalink (unix seconds) to have anything to read.
    await page.goto(`${BASE}/ambient?since=${Math.floor(Date.now() / 1000) - 3600}`);
    const fleet = page.locator('[data-testid="ambient-fleet"]');
    await expect(fleet).toBeVisible({ timeout: 20_000 });
    expect(await fleet.innerText()).not.toMatch(/\d{10}/);
  });
});

test.describe("desktop (1280x800)", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("inbox keeps the inline buttons and no swipe hint", async ({ page }) => {
    await page.goto(`${BASE}/inbox`);
    await expect(page.locator(".inbox-comment").first()).toBeVisible();
    await expect(page.locator(".inbox-comment__act").first()).toBeVisible();
    await expect(page.locator('[data-kb-act="inbox-resolve"]').first()).toContainText("Resolve");
    await expect(page.locator('[data-kb-act="inbox-reply"]').first()).toContainText("Reply");
    await expect(page.locator(".kb-toast", { hasText: "Swipe a row" })).toHaveCount(0);
  });
});

// ---- caps (phone2-caps.json, owner TRIAGE-B) -----------------------------------------------------------------
// The caps file is the one place the numbers live; `enforced` is what CI holds. The ambient grid, page and panels
// rows and the inbox items row are not asserted: the ambient page now scrolls as a document (its height is its
// content, by design) and the inbox list height follows however many comments the run left open.

type Dim = { h?: number; w?: number };
type CapRow = { surface: string; size: string; keyboard: string; region: string; owner: string; kind: string; cap: Dim | null; enforced: Dim | null };
const CAPS = JSON.parse(readFileSync(join(__dirname, "fixtures", "phone2-caps.json"), "utf8")) as { rows: CapRow[] };
const mine = CAPS.rows.filter((r) => r.owner === "TRIAGE-B" && r.cap && r.enforced);
const asSize = (s: string): Size => {
  const [width, height] = s.split("x").map(Number);
  return { width, height };
};
const NOT_ASSERTED = new Set(["ambient grid", "ambient page", "ambient panels", "inbox items"]);

function judge(rows: Parameters<typeof boxOf>[0], surface: string): string[] {
  const bad: string[] = [];
  for (const c of mine.filter((r) => r.surface === surface && !NOT_ASSERTED.has(`${r.surface} ${r.region}`))) {
    const box = boxOf(rows, c.surface, asSize(c.size), c.region, c.keyboard);
    const at = `${c.surface} ${c.size} ${c.keyboard} ${c.region}`;
    if (!box) {
      bad.push(`${at}: no measured box (selector matched nothing)`);
      continue;
    }
    const lim = c.enforced!;
    if (lim.h !== undefined && box.h > lim.h) bad.push(`${at}: h ${box.h} > ${lim.h}`);
    if (lim.w !== undefined && box.w > lim.w) bad.push(`${at}: w ${box.w} > ${lim.w}`);
  }
  return bad;
}

test.describe("PH2TRIAGEB caps (phone2-caps.json, owner TRIAGE-B)", () => {
  test.use({ ...TOUCH, viewport: SIZES[0] });
  test.setTimeout(240_000);

  const SPINE: Region = { sel: ".kb-head" };

  test("caps: inbox", async ({ page }, info) => {
    const rows = await probeSurface(page, info, {
      surface: "inbox",
      open: async (p) => {
        await p.goto(`${BASE}/inbox`);
        await p.locator(".inbox-view").first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
      },
      regions: { spine: SPINE, page: { sel: ".inbox-view" }, head: { sel: ".inbox-view__head" } },
    });
    for (const line of judge(rows, "inbox")) expect.soft(false, line).toBe(true);
  });

  test("caps: ambient", async ({ page }, info) => {
    const rows = await probeSurface(page, info, {
      surface: "ambient",
      open: async (p) => {
        await p.goto(`${BASE}/ambient`);
        await p.locator('[data-testid="ambient-view"]').first().waitFor({ state: "visible", timeout: 20_000 }).catch(() => undefined);
      },
      regions: { head: { sel: ".kb-ambient__head" } },
    });
    for (const line of judge(rows, "ambient")) expect.soft(false, line).toBe(true);
  });

  test("caps: capture-sheet", async ({ page }, info) => {
    const rows = await probeSurface(page, info, {
      surface: "capture-sheet",
      open: async (p) => {
        await p.goto(`${BASE}/`);
        await p.locator('.kb-head [data-kb-act="capture"]').click();
        await p.locator("[data-kb-sheet]").waitFor({ state: "visible", timeout: 20_000 });
      },
      regions: {
        dialog: { sel: "[data-kb-sheet]" },
        "dialog fields": { sel: "[data-kb-sheet] input:not([type=file]):not([type=hidden]), [data-kb-sheet] textarea, [data-kb-sheet] select", all: true },
        "dialog buttons": { sel: "[data-kb-sheet] .capture-phone button", all: true },
        "close button": { sel: ".capture-phone__x" },
      },
      keyboard: true,
      beforeKeyboard: async (p) => {
        await p.locator('[data-testid="capture-text"]').focus().catch(() => undefined);
      },
    });
    for (const line of judge(rows, "capture-sheet")) expect.soft(false, line).toBe(true);
  });
});
