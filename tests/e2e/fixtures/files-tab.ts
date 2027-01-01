// The Files tab of a terminal, for the specs: what the daemon says of its files, and the ways through the tab.
// Every name and byte is synthetic.

import { expect, type Locator, type Page } from "@playwright/test";
import { BASE } from "../helpers";
import { TERM_ID } from "./fake-tap.mjs";

export const NOW = Math.floor(Date.now() / 1000);

export const answer = (body: unknown, status = 200) => ({ status, contentType: "application/json", body: JSON.stringify(body) });
export const listing = (root: string, dir: string, entries: unknown[], more: Record<string, unknown> = {}) => ({ root, dir, entries, truncated: false, skipped: 0, ...more });
export const file = (name: string, ago = 60, bytes = 40) => ({ name, kind: "file", bytes, mtime_unix: NOW - ago, hidden: false });
/** The runner puts the first 12 digits of a file's hash before its name. */
export const storedAs = (n: number, name: string): string => `${n.toString(16).padStart(12, "0")}-${name}`;

/** What an upload answers; `n` makes the hash. */
export function uploaded(n: number, name: string, kb: Record<string, unknown> = {}): Record<string, unknown> {
  const stored = storedAs(n, name);
  return {
    path: `/run/synthetic/up/${stored}`,
    name: stored,
    bytes: 5,
    kind: "text",
    sha256: n.toString(16).padStart(12, "0").padEnd(64, "0"),
    mime: null,
    kb: { status: "skipped", reason: "not-configured", id: null, stub_rel: null, created: null, inlined: null, ...kb },
  };
}

/** The visitor may use terminals. `kept`: this kb has a corpus for files. */
export async function admitFiles(page: Page, kept = false): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    const terminal = kept ? { ...(j.terminal as object | null), files: { kb: "files", federated: false } } : j.terminal;
    await route.fulfill({ response: res, json: { ...j, terminal, terminal_admitted: true } });
  });
}

export const rail = (page: Page): Locator => page.locator('[data-testid="files-rail"]');
export const sentRow = (page: Page): Locator => page.locator('[data-testid="sent-row"]');
export const forYouRow = (page: Page): Locator => page.locator('[data-testid="foryou-row"]');
export const layer = (page: Page): Locator => page.locator('[data-testid="see-layer"]');
export const project = (page: Page): Locator => page.locator('[data-testid="files-project"]');
/** The button of a row that opens it. */
export const nameOf = (row: Locator): Locator => row.locator('[data-act="name"]');

/** One of the two lists. Pressed also when it is open: which one is open first depends on what is there. */
export async function chooseList(page: Page, list: "foryou" | "sent"): Promise<void> {
  const to = page.locator(`#files-list-${list}`);
  await to.click();
  await expect(to).toHaveAttribute("aria-selected", "true");
}

export async function openFiles(page: Page, o: { phone?: boolean; list?: "foryou" | "sent" } = {}): Promise<void> {
  await page.goto(`${BASE}/term/${TERM_ID}`);
  if (o.phone) await page.locator('[data-testid="term-sheet-handle"]').click({ timeout: 20_000 });
  await page.locator('[data-testid="term-tab-files"]').click({ timeout: 20_000 });
  await expect(rail(page)).toBeVisible({ timeout: 15_000 });
  if (o.list !== undefined) await chooseList(page, o.list);
}

/** On a phone the sheet gives way to the prompt once something is written there: open it again. */
export async function reopenSheet(page: Page): Promise<void> {
  await expect(page.locator('[data-testid="term-sheet"]')).toHaveAttribute("data-open", "0");
  await page.locator('[data-testid="term-sheet-handle"]').click();
}

export async function openProject(page: Page): Promise<void> {
  await page.locator('[data-testid="files-all"]').click();
  await expect(project(page)).toBeVisible();
}

/** Every control inside `box` is at least 44 px high and inside a screen of `width`. */
export async function expectTouch(box: Locator, width: number, atLeast: number): Promise<void> {
  const controls = box.locator('button, a, summary, label, textarea, input:not([type="checkbox"]):not([hidden])');
  const n = await controls.count();
  expect(n).toBeGreaterThanOrEqual(atLeast);
  for (let i = 0; i < n; i += 1) {
    const el = controls.nth(i);
    if (!(await el.isVisible())) continue;
    const what = (await el.evaluate((e) => e.outerHTML)).slice(0, 120);
    const at = (await el.boundingBox())!;
    expect(at.height, what).toBeGreaterThanOrEqual(43.5);
    expect(at.x + at.width, what).toBeLessThanOrEqual(width + 1);
  }
}
