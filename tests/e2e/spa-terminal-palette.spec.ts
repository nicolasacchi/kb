import { test, expect, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";

// PALE2E - the desktop command palette of the web terminal, end to end against
// the fake tap (fixtures/fake-tap.mjs). The one CMDPALETTE case in
// spa-term-shell.spec.ts keeps its own test; this file pins the rest of the
// contract: both entry points, the daemon-served catalogue, the harness filter,
// search, arrow keys, the three send shapes (paste, run, chord), the args form,
// and Esc. Every label below is synthetic.

type DriveCall = { op: string; headers: Record<string, string>; json: Record<string, unknown> | null };
type Stats = {
  drive: DriveCall[];
  inputs: string[];
  replyDrive(op: string, status: number, body?: unknown): void;
};

test.use({ viewport: { width: 1440, height: 900 } });

const catalogue = {
  rev: 7,
  harnesses: {
    claude: {
      groups: [
        {
          id: "pal-claude",
          label: "Palette claude",
          origin: "default",
          items: [
            { id: "x1", kind: "command", label: "/pal-compact", text: "/pal-compact", mode: "paste", origin: "default" },
            { id: "x2", kind: "command", label: "/pal-clear", text: "/pal-clear", mode: "paste", origin: "default" },
            { id: "x3", kind: "command", label: "/pal-run", text: "/pal-run", mode: "run", origin: "default" },
            { id: "x4", kind: "command", label: "/pal-unv", text: "/pal-unv", mode: "paste", unverified: true, origin: "default" },
            {
              id: "x5",
              kind: "command",
              label: "/pal-args",
              text: "/pal-args {topic}",
              mode: "run",
              args: [{ name: "topic", hint: "a topic" }],
              origin: "default",
            },
            { id: "x6", kind: "chord", label: "/pal-keys", keys: ["Esc"], origin: "default" },
          ],
        },
      ],
    },
    omp: {
      groups: [
        {
          id: "pal-omp",
          label: "Palette omp",
          origin: "default",
          items: [{ id: "o1", kind: "command", label: "/pal-omp-only", text: "/pal-omp-only", mode: "paste", origin: "default" }],
        },
      ],
    },
  },
};

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

/** Stub the catalogue route; `seen` collects the request headers of every call. */
async function stubCatalogue(page: Page, seen: Record<string, string>[] = []): Promise<void> {
  await page.route("**/api/terms/commands", async (route) => {
    seen.push(route.request().headers());
    await route.fulfill({ json: catalogue });
  });
}

async function openTerminal(page: Page, harness: string, seen?: Record<string, string>[]): Promise<Stats> {
  // `stats.drive` is pinned request by request below. The fake's grid is held by a local attach (its
  // default), so the fit that follows the window when a terminal is opened sends nothing here.
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, harness })) as Stats;
  await admit(page);
  await stubCatalogue(page, seen);
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  const view = page.locator("[data-kb-term]");
  await expect(view).toBeVisible({ timeout: 15_000 });
  await expect(view).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return stats;
}

const BTN = '[data-testid="kb-term-commands-btn"]';
const dialogOf = (page: Page) => page.getByRole("dialog", { name: "Commands" });
const searchOf = (page: Page) => page.getByRole("combobox", { name: "Search commands" });
const labels = (page: Page) => page.locator('[data-testid="kb-cmdp-row"] .kb-cmdp__label');
const ops = (stats: Stats, op: string) => stats.drive.filter((c) => c.op === op);

async function openPalette(page: Page): Promise<void> {
  await page.locator(BTN).click();
  await expect(dialogOf(page)).toBeVisible();
  // Focus is pinned by its own test below; here the field is focused explicitly so the keyboard cases stay independent of it.
  await searchOf(page).focus();
  await expect(searchOf(page)).toBeFocused();
}

test.describe("PALE2E desktop command palette", () => {
  test("the header button opens the dialog and advertises its shortcut", async ({ page }) => {
    await openTerminal(page, "claude");
    const btn = page.locator(BTN);
    await expect(btn).toHaveAttribute("aria-haspopup", "dialog");
    await expect(btn).toHaveAttribute("aria-keyshortcuts", "Alt+K");
    await expect(dialogOf(page)).toHaveCount(0);
    await btn.click();
    await expect(dialogOf(page)).toBeVisible();
    await expect(searchOf(page)).toBeVisible();
  });

  test("the search field holds focus as soon as the dialog opens", async ({ page }) => {
    await openTerminal(page, "claude");
    await page.locator(BTN).click();
    await expect(dialogOf(page)).toBeVisible();
    await expect(searchOf(page)).toBeFocused();
  });

  test("Alt+K opens it without feeding the pane; plain k and Ctrl+K do not open it", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    await page.locator(".xterm-helper-textarea").focus();

    await page.keyboard.press("k");
    await page.keyboard.press("Control+k");
    await expect(dialogOf(page)).toHaveCount(0);

    // Let the two keys above settle, then count the input frames Alt+K adds (none).
    await page.waitForTimeout(300);
    const before = stats.inputs.length;
    await page.keyboard.press("Alt+k");
    await expect(dialogOf(page)).toBeVisible();
    await page.waitForTimeout(300);
    expect(stats.inputs.length).toBe(before);
    expect(stats.drive).toHaveLength(0);
  });

  test("the rows come from the daemon route, fetched with the terminal intent header", async ({ page }) => {
    const seen: Record<string, string>[] = [];
    await openTerminal(page, "claude", seen);
    await openPalette(page);
    await expect(labels(page)).toHaveText(["/pal-compact", "/pal-clear", "/pal-run", "/pal-unv", "/pal-args", "/pal-keys"]);
    expect(seen.length).toBeGreaterThanOrEqual(1);
    expect(seen[0]["x-kb-intent"]).toBe("terminal");
    await expect(page.locator(".kb-cmdp__caption")).toHaveCount(0);
  });

  test("when the route fails the palette says it shows shipped commands and still lists rows", async ({ page }) => {
    await installFakeTerminal(page, { total: 300, seedLines: 100, drive: true, harness: "claude" });
    await admit(page);
    await page.route("**/api/terms/commands", (route) => route.fulfill({ status: 500, contentType: "application/json", body: "{}" }));
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    await openPalette(page);
    await expect(page.getByText("Showing shipped commands")).toBeVisible();
    expect(await labels(page).count()).toBeGreaterThan(0);
    await expect(page.locator('[data-testid="kb-cmdp-row"]', { hasText: "/pal-compact" })).toHaveCount(0);
  });

  test("a claude terminal lists the claude entries and none of the omp ones", async ({ page }) => {
    await openTerminal(page, "claude");
    await openPalette(page);
    await expect(page.locator('[data-testid="kb-cmdp-row"]', { hasText: "/pal-compact" })).toBeVisible();
    await expect(page.locator('[data-testid="kb-cmdp-row"]', { hasText: "/pal-omp-only" })).toHaveCount(0);
  });

  test("an omp terminal lists the omp entry and none of the claude ones", async ({ page }) => {
    await openTerminal(page, "omp");
    await openPalette(page);
    await expect(labels(page)).toHaveText(["/pal-omp-only"]);
    await expect(page.locator('[data-testid="kb-cmdp-row"]', { hasText: "/pal-compact" })).toHaveCount(0);
  });

  test("typing filters the rows best match first, no match says so, and a reopen starts empty", async ({ page }) => {
    await openTerminal(page, "claude");
    await openPalette(page);
    await searchOf(page).fill("/pal-c");
    await expect(labels(page)).toHaveText(["/pal-clear", "/pal-compact"]);
    await searchOf(page).fill("pal-compact");
    await expect(labels(page).first()).toHaveText("/pal-compact");
    await searchOf(page).fill("zzzzqq");
    await expect(labels(page)).toHaveCount(0);
    await expect(page.getByText("No match")).toBeVisible();

    // A type=search field swallows the first Esc to clear itself; empty it so Esc reaches the dialog.
    await searchOf(page).fill("");
    await page.keyboard.press("Escape");
    await expect(dialogOf(page)).toHaveCount(0);
    await openPalette(page);
    await expect(searchOf(page)).toHaveValue("");
    await expect(labels(page)).toHaveCount(6);
  });

  test("arrow keys move the active option and wrap", async ({ page }) => {
    await openTerminal(page, "claude");
    await openPalette(page);
    const selected = page.locator('[role="option"][aria-selected="true"]');
    const active = async (): Promise<string | null> => searchOf(page).getAttribute("aria-activedescendant");
    await expect(selected).toHaveCount(1);
    await expect(selected.locator(".kb-cmdp__label")).toHaveText("/pal-compact");
    const first = await active();
    expect(first).toBeTruthy();
    await expect(page.locator(`[id="${first}"]`)).toHaveAttribute("aria-selected", "true");

    await page.keyboard.press("ArrowDown");
    await expect(selected.locator(".kb-cmdp__label")).toHaveText("/pal-clear");
    expect(await active()).not.toBe(first);
    await page.keyboard.press("ArrowUp");
    await expect(selected.locator(".kb-cmdp__label")).toHaveText("/pal-compact");
    await page.keyboard.press("ArrowUp");
    await expect(selected.locator(".kb-cmdp__label")).toHaveText("/pal-keys");
  });

  test("Enter on a paste entry pastes once, never presses Enter, closes and refocuses the pane", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    await openPalette(page);
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("Enter");
    await expect(dialogOf(page)).toHaveCount(0);
    await expect.poll(() => ops(stats, "paste").length).toBe(1);
    expect(ops(stats, "paste")[0].json).toEqual({ text: "/pal-compact" });
    expect(ops(stats, "enter")).toHaveLength(0);
    expect(ops(stats, "keys")).toHaveLength(0);
    await expect(page.locator('[data-testid="kb-terminal"] .xterm-helper-textarea')).toBeFocused();
  });

  test("a run entry sends one paste carrying enter:true", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    await openPalette(page);
    await searchOf(page).fill("pal-run");
    await page.keyboard.press("Enter");
    await expect(dialogOf(page)).toHaveCount(0);
    await expect.poll(() => ops(stats, "paste").length).toBe(1);
    expect(ops(stats, "paste")[0].json).toEqual({ text: "/pal-run", enter: true });
    expect(ops(stats, "enter")).toHaveLength(0);
  });

  test("a run entry whose Enter the server refuses toasts the reason and closes", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    stats.replyDrive("paste", 200, { entered: false, enter_error: { status: 409, detail: "agent is busy" } });
    await openPalette(page);
    await searchOf(page).fill("pal-run");
    await page.keyboard.press("Enter");
    await expect(page.locator(".kb-toast", { hasText: "Enter not sent: agent is busy" })).toBeVisible();
    await expect(dialogOf(page)).toHaveCount(0);
    expect(ops(stats, "paste")).toHaveLength(1);
    expect(ops(stats, "enter")).toHaveLength(0);
  });

  test("an args entry keeps Send disabled until filled, flags a control character, and fires nothing before Send", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    await openPalette(page);
    await searchOf(page).fill("pal-args");
    await page.keyboard.press("Enter");
    const form = page.getByRole("form", { name: "Arguments for /pal-args" });
    await expect(form).toBeVisible();
    const send = form.getByRole("button", { name: "Send" });
    await expect(send).toBeDisabled();

    const field = form.getByRole("textbox");
    await field.fill("a\u0001b");
    await expect(form.getByRole("alert")).toBeVisible();
    await expect(send).toBeDisabled();

    await field.fill("alpha");
    await expect(form.getByRole("alert")).toHaveCount(0);
    await expect(send).toBeEnabled();
    expect(stats.drive).toHaveLength(0);

    await send.click();
    await expect.poll(() => ops(stats, "paste").length).toBe(1);
    expect(ops(stats, "paste")[0].json).toEqual({ text: "/pal-args alpha", enter: true });
  });

  test("a chord entry sends a keys request and never a paste", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    await openPalette(page);
    await searchOf(page).fill("pal-keys");
    await page.keyboard.press("Enter");
    await expect(dialogOf(page)).toHaveCount(0);
    await expect.poll(() => ops(stats, "keys").length).toBe(1);
    expect(ops(stats, "keys")[0].json).toEqual({ keys: ["Esc"] });
    expect(ops(stats, "paste")).toHaveLength(0);
  });

  test("Esc closes without sending, returns focus to the header button, and rows carry their badges", async ({ page }) => {
    const stats = await openTerminal(page, "claude");
    await openPalette(page);
    const row = (label: string) => page.locator('[data-testid="kb-cmdp-row"]', { hasText: label });
    await expect(row("/pal-compact").locator(".kb-cmdp__badge--paste")).toHaveText("paste");
    await expect(row("/pal-run").locator(".kb-cmdp__badge--run")).toHaveText("run");
    await expect(row("/pal-keys").locator(".kb-cmdp__badge--keys")).toHaveText("keys");
    await expect(row("/pal-unv").locator("[data-testid='kb-cmdp-prov']")).toHaveText("unverified");
    await expect(row("/pal-compact").locator("[data-testid='kb-cmdp-prov']")).toHaveCount(0);

    await page.keyboard.press("Escape");
    await expect(dialogOf(page)).toHaveCount(0);
    await expect(page.locator(BTN)).toBeFocused();
    expect(stats.drive).toHaveLength(0);
  });
});
