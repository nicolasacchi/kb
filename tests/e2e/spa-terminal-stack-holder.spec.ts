// BPH-B3 - the holder-death drill on the REAL stack. On 2026-12-22 systemd-oomd killed a kb-term
// holder (the tmux server of one web terminal); the runner then listed the leftover socket as
// `{stale: true}` with null facts and the SPA threw on it, blanking EVERY page. Nothing in the
// suite ever killed a holder. This does: launch a terminal, SIGKILL its tmux server, and assert the
// runner calls it stale, the SPA still renders (terminals page and home, no uncaught page error),
// and the row's Remove action reaps it.
//
// Runs only in the opt-in `terminal-stack` project (KB_E2E_TERMINAL=1, the `term-e2e` CI job).
// All content is synthetic. Waits are bounded polls, never a fixed sleep.

import { test, expect, type Page } from "./test";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { Api, MAIN, collectPageErrors, holderDir, idleHarness, killLaunched, launch, listTerms, tmuxBin } from "./terminal-stack/stack";

const id = (t: string) => `[data-testid="${t}"]`;

/** Open the Completed group that holds `termId`. There is one per project, and it starts OPEN when
 * its project has nothing running, so a blind click on its summary could close it. */
async function openCompletedOf(page: Page, termId: string): Promise<void> {
  const group = page
    .locator(`details${id("hub-group-ended")}`)
    .filter({ has: page.locator(`${id("hub-item")}[data-term="${termId}"]`) });
  await expect(group).toHaveCount(1, { timeout: 30_000 });
  if (!(await group.evaluate((d) => (d as HTMLDetailsElement).open))) await group.locator("summary").click();
  await expect(group).toHaveJSProperty("open", true);
}

test.afterEach(async ({ request }) => {
  await killLaunched(new Api(request));
});

test("holder SIGKILLed: the runner lists it stale, every page still renders, Remove reaps it", async ({ page, request }) => {
  test.setTimeout(240_000);
  const api = new Api(request);
  const errs = collectPageErrors(page);
  const term = await launch(api, idleHarness());
  const sock = join(holderDir(), `${term.id}.sock`);

  // The holder is the tmux server behind that socket; ask it for its own pid, then kill it hard
  // (what the OOM killer does: no SIGHUP, no cleanup, the socket file stays on disk).
  const pidOut = spawnSync(tmuxBin(), ["-S", sock, "list-sessions", "-F", "#{pid}"], { encoding: "utf-8" });
  expect(pidOut.status, `tmux holder pid: ${pidOut.stderr}`).toBe(0);
  const holderPid = Number(pidOut.stdout.trim().split("\n")[0]);
  expect(Number.isInteger(holderPid) && holderPid > 1, `holder pid ${pidOut.stdout}`).toBe(true);
  process.kill(holderPid, "SIGKILL");
  // The pane's own process may outlive its holder; it is not what is under test, so reap it.
  try {
    process.kill(term.panePid, "SIGKILL");
  } catch {
    // already gone
  }

  // (a) the runner lists the leftover as stale, within a bounded wait.
  await expect
    .poll(async () => (await listTerms(api)).find((t) => t.id === term.id)?.stale === true, {
      timeout: 60_000,
      intervals: [250, 500, 1000],
      message: "the runner lists the killed holder's session as stale",
    })
    .toBe(true);

  // (b) the SPA terminals page and the home page still render, with no uncaught page error.
  await page.goto(`${MAIN}/terminals`);
  await expect(page.locator("[data-kb-spine]")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(id("hub-page"))).toBeVisible();
  await openCompletedOf(page, term.id);
  const row = page.locator(`${id("hub-item")}[data-term="${term.id}"]`);
  await expect(row).toBeVisible();
  await expect(row.locator(id("kb-term-end"))).toHaveText("Remove");
  await page.goto(`${MAIN}/`);
  await expect(page.locator("[data-kb-spine]")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator("#root")).not.toBeEmpty();
  expect(errs, "no uncaught page error while a stale row is listed").toEqual([]);

  // (c) Remove reaps it: the kill route clears the leftover and the row disappears.
  await page.goto(`${MAIN}/terminals`);
  await openCompletedOf(page, term.id);
  await page.locator(`${id("hub-item")}[data-term="${term.id}"] ${id("kb-term-end")}`).click();
  await page.locator("dialog.confirm .confirm__go").click();
  await expect(page.locator(`${id("hub-item")}[data-term="${term.id}"]`)).toHaveCount(0, { timeout: 30_000 });
  await expect
    .poll(async () => (await listTerms(api)).some((t) => t.id === term.id), { timeout: 30_000, intervals: [250, 500, 1000] })
    .toBe(false);
  expect(errs, "no uncaught page error after Remove").toEqual([]);
});
