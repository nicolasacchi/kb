import { test, expect, type Page, type Request } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// CMDKEYS - the configurable palette chord (Settings > Terminal) and the quick
// replies that come from the daemon catalogue (+ the one-shot import of the
// browser-local list). CHROMIUM project only. The default e2e daemon has no
// terminal tier, so the identity and `/api/terms/commands` are answered by a
// small stateful stand-in (the CMDSETTINGS precedent). Every label is synthetic.

const KEY = "kb.term.quickReplies";

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

interface OvGroup {
  id: string;
  label: string;
  items: Record<string, unknown>[];
}

/** A stateful catalogue: one command, one shipped-style reply per harness, plus whatever overlay replies were PUT. */
async function installCatalogue(page: Page, shipped: string[]): Promise<{ puts: Request[] }> {
  const puts: Request[] = [];
  let rev = 0;
  let overlay: Record<string, { groups: OvGroup[] }> = {};
  const harness = (name: string) => ({
    groups: [
      {
        id: "cmdkeys",
        label: "Cmdkeys",
        origin: "default",
        items: [{ id: `c-${name}`, kind: "command", label: "/ck-cmd", text: "/ck-cmd", mode: "paste", origin: "default" }],
      },
      {
        id: "replies",
        label: "Quick replies",
        origin: "default",
        items: [
          ...shipped.map((t, i) => ({ id: `reply-${i}`, kind: "reply", label: t, text: t, origin: "default" })),
          ...(overlay[name]?.groups.flatMap((g) => g.items.map((i) => ({ ...i, origin: "overlay" }))) ?? []),
        ],
      },
    ],
  });
  await page.route("**/api/terms/commands", async (route) => {
    const req = route.request();
    if (req.method() === "PUT") {
      puts.push(req);
      const next = JSON.parse(req.postData() ?? "{}") as { harnesses?: Record<string, { groups: OvGroup[] }> };
      overlay = next.harnesses ?? {};
      rev += 1;
    }
    await route.fulfill({
      status: 200,
      contentType: "application/json",
      headers: { etag: `"${rev}"` },
      body: JSON.stringify({
        rev,
        harnesses: { claude: harness("claude"), omp: harness("omp") },
        overlay: { harnesses: overlay, hidden: {} },
        hidden: {},
      }),
    });
  });
  return { puts };
}

test.describe("CMDKEYS palette chord", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("Settings > Terminal picks Alt+P; the terminal page opens the palette on Alt+P and not on Alt+K", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, harness: "claude" });
    await admit(page);
    await installCatalogue(page, ["yes"]);

    await page.goto(`${BASE}/settings#terminal`);
    const sel = page.getByTestId("settings-palette-chord");
    await expect(sel).toBeVisible({ timeout: 15_000 });
    await sel.selectOption("alt+p");

    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    const view = page.locator("[data-kb-term]");
    await expect(view).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const btn = page.getByTestId("kb-term-commands-btn");
    await expect(btn).toHaveAttribute("aria-keyshortcuts", "Alt+P");
    await expect(btn).toHaveAttribute("title", "Commands (Alt+P)");

    const dlg = page.getByRole("dialog", { name: "Commands" });
    await page.locator(".xterm-helper-textarea").focus();
    await page.keyboard.press("Alt+k");
    await page.waitForTimeout(300);
    await expect(dlg).toHaveCount(0);
    await page.keyboard.press("Alt+p");
    await expect(dlg).toBeVisible();
  });
});

test.describe("CMDKEYS quick replies from the catalogue", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  async function openDrive(page: Page): Promise<void> {
    // The chips live in the inline composer, which the dock shows with direct typing off.
    await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
    await installFakeTerminal(page, { total: 200, seedLines: 200, drive: true, harness: "claude" });
    await page.goto(`${BASE}/sessions/${SID}`);
    await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator("[data-kb-term-viewport]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await expect(page.locator('[data-testid="kb-drive"]')).toBeVisible();
  }
  const chipTexts = (page: Page) =>
    page.locator('[data-testid^="kb-drive-reply-"]').evaluateAll((els) =>
      els.filter((e) => /^kb-drive-reply-\d+$/.test(e.getAttribute("data-testid") ?? "")).map((e) => e.textContent),
    );

  test("the chips are the catalogue's replies, not the local list", async ({ page }) => {
    await page.addInitScript((k) => window.localStorage.setItem(k, JSON.stringify(["local one", "local two"])), KEY);
    await admit(page);
    await installCatalogue(page, ["cat alpha", "cat beta"]);
    await openDrive(page);
    await expect.poll(() => chipTexts(page)).toEqual(["cat alpha", "cat beta"]);
  });

  test("Import moves the local replies into the overlay with If-Match, then the chips follow", async ({ page }) => {
    await page.addInitScript((k) => {
      if (!window.sessionStorage.getItem("seeded")) {
        window.sessionStorage.setItem("seeded", "1");
        window.localStorage.setItem(k, JSON.stringify(["ship it", "go on"]));
      }
    }, KEY);
    await admit(page);
    const api = await installCatalogue(page, ["cat alpha"]);
    await page.goto(`${BASE}/settings#terminal-commands`);
    const go = page.getByTestId("tcs-import-local-go");
    await expect(go).toHaveText("Import 2 local replies", { timeout: 20_000 });
    await go.click();
    await expect(page.getByTestId("tcs-notice")).toHaveText("Imported 2 replies");
    expect(api.puts).toHaveLength(1);
    expect(api.puts[0].headers()["if-match"]).toBe('"0"');
    const body = JSON.parse(api.puts[0].postData() ?? "{}") as {
      harnesses: Record<string, { groups: { id: string; items: { id: string; text: string }[] }[] }>;
    };
    const items = body.harnesses.claude.groups.find((g) => g.id === "replies")!.items;
    expect(items.map((i) => i.text)).toEqual(["ship it", "go on"]);
    expect(items[0].id).toMatch(/^qr-[0-9a-f]{8}$/);
    expect(await page.evaluate((k) => window.localStorage.getItem(k), KEY)).toBeNull();
  });
});

// FLOORS3 - the desktop palette chord end to end: the default chord runs an
// entry into the pane and Esc closes, `off` binds nothing, and a boot-seeded
// pref is read without a Settings round trip. Own catalogue (synthetic labels).

type DriveCall = { op: string; json: unknown };
type TapStats = { drive: DriveCall[]; inputs: string[] };

async function floors3Catalogue(page: Page): Promise<void> {
  const group = {
    id: "fl3",
    label: "Floors3",
    origin: "default",
    items: [
      { id: "f1", kind: "command", label: "/fl3-alpha", text: "/fl3-alpha", mode: "paste", origin: "default" },
      { id: "f2", kind: "command", label: "/fl3-run", text: "/fl3-run", mode: "run", origin: "default" },
      { id: "f3", kind: "command", label: "/fl3-beta", text: "/fl3-beta", mode: "paste", origin: "default" },
    ],
  };
  await page.route("**/api/terms/commands", (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      headers: { etag: '"0"' },
      body: JSON.stringify({
        rev: 0,
        harnesses: { claude: { groups: [group] }, omp: { groups: [group] } },
        overlay: { harnesses: {}, hidden: {} },
        hidden: {},
      }),
    }),
  );
}

async function floors3Open(page: Page): Promise<TapStats> {
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, harness: "claude" })) as unknown as TapStats;
  await admit(page);
  await floors3Catalogue(page);
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await page.locator(".xterm-helper-textarea").focus();
  return stats;
}

test.describe("FLOORS3 palette chord", () => {
  test.use({ viewport: { width: 1440, height: 900 } });
  const dlg = (page: Page) => page.getByRole("dialog", { name: "Commands" });
  const search = (page: Page) => page.getByRole("combobox", { name: "Search commands" });
  const rows = (page: Page) => page.locator('[data-testid="kb-cmdp-row"] .kb-cmdp__label');

  test("the default chord opens, filters, runs the entry into the pane, and Esc closes on reopen", async ({ page }) => {
    const stats = await floors3Open(page);
    await page.keyboard.press("Alt+k");
    await expect(dlg(page)).toBeVisible();
    await expect(rows(page)).toHaveText(["/fl3-alpha", "/fl3-run", "/fl3-beta"]);
    await search(page).fill("fl3-run");
    await expect(rows(page)).toHaveText(["/fl3-run"]);
    await page.keyboard.press("Enter");
    await expect(dlg(page)).toHaveCount(0);
    await expect.poll(() => stats.drive.filter((c) => c.op === "paste").length).toBe(1);
    expect(stats.drive.filter((c) => c.op === "paste")[0].json).toEqual({ text: "/fl3-run", enter: true });

    await page.keyboard.press("Alt+k");
    await expect(dlg(page)).toBeVisible();
    await expect(search(page)).toHaveValue("");
    await page.keyboard.press("Escape");
    await expect(dlg(page)).toHaveCount(0);
    expect(stats.drive.filter((c) => c.op === "paste")).toHaveLength(1);
  });

  test("chord Off: Alt+K, Alt+J and Alt+P open nothing, the button still opens it, with no advertised shortcut", async ({ page }) => {
    await page.addInitScript(() => {
      window.localStorage.setItem("kb.term.paletteChord", "off");
      // The list of terminals has a key of the same set.
      window.localStorage.setItem("kb.term.jumpChord", "off");
    });
    await floors3Open(page);
    const btn = page.getByTestId("kb-term-commands-btn");
    await expect(btn).not.toHaveAttribute("aria-keyshortcuts", /.+/);
    await expect(btn).toHaveAttribute("title", "Commands");
    for (const chord of ["Alt+k", "Alt+j", "Alt+p"]) {
      await page.keyboard.press(chord);
      await page.waitForTimeout(250);
      await expect(dlg(page)).toHaveCount(0);
    }
    await btn.click();
    await expect(dlg(page)).toBeVisible();
  });

  test("a boot-seeded chord is read from storage: Alt+P opens, Alt+K does not", async ({ page }) => {
    await page.addInitScript(() => window.localStorage.setItem("kb.term.paletteChord", "alt+p"));
    await floors3Open(page);
    await expect(page.getByTestId("kb-term-commands-btn")).toHaveAttribute("aria-keyshortcuts", "Alt+P");
    await page.keyboard.press("Alt+k");
    await page.waitForTimeout(300);
    await expect(dlg(page)).toHaveCount(0);
    await page.keyboard.press("Alt+p");
    await expect(dlg(page)).toBeVisible();
  });
});
