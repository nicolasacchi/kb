// RUNS - the commands of an answer, run from the Conversation view on the REAL stack: the small
// terminal is a real tmux holder behind kb-termd, the shell is a real shell. Only the conversation is
// mocked, with an invented answer.
//
// Runs only in the opt-in `terminal-stack` project (KB_E2E_TERMINAL=1, the `term-e2e` CI job), whose
// main server has `[terminal] exec = true`. All content is synthetic.

import { test, expect, type APIRequestContext, type Locator, type Page } from "./test";
import { join } from "node:path";
import { pressTermMoreRow } from "./fixtures/term-more";
import { Api, MAIN, bindSession, collectPageErrors, killLaunched, launch, newSid, scratch, touch, waitPhase, type Launched } from "./terminal-stack/stack";

const id = (t: string): string => `[data-testid="${t}"]`;
const PASSWORD = "open-sesame";

/** The `/view` read of `sid`: one question, one answer with `blocks`. */
async function mockAnswer(page: Page, sid: string, blocks: string[]): Promise<void> {
  const fence = "```";
  const answer = ["Run these yourself.", ...blocks.map((b) => `${fence}bash\n${b}\n${fence}`)].join("\n\n");
  const turns = [
    { role: "human", text: "What do I have to run?" },
    { role: "assistant", text: answer },
  ].map((t, i) => ({
    id: `t-${String(i).padStart(12, "0")}`,
    ordinal: i,
    role: t.role,
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: t.text }],
    raw_lines: [i],
  }));
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${turns.length}`;
  await page.route(`**/api/sessions/${sid}/view*`, async (route) => {
    const q = new URL(route.request().url()).searchParams;
    const fields = (q.get("fields") ?? "").split(",");
    await route.fulfill({
      json: {
        grammar: "session-view/1",
        session_id: sid,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: turns.length,
        turns_returned: turns.length,
        ...(fields.includes("turns") ? { turns } : {}),
        ...(fields.includes("conversation")
          ? { conversation: { schema: "conversation/1", total: 0, from: null, next_cursor: null, capture_gen: gen, unchanged: q.get("conv_gen") === gen, rows: [] } }
          : {}),
      },
    });
  });
}

async function openConversation(page: Page, term: Launched): Promise<void> {
  await page.goto(`${MAIN}/term/${term.id}`);
  await waitPhase(page, "live");
  await pressTermMoreRow(page, "kb-term-conversation");
  await expect(page.locator("[data-kb-convview]")).toBeVisible({ timeout: 15_000 });
}

async function prepare(page: Page, request: APIRequestContext, blocks: string[]): Promise<Launched> {
  const api = new Api(request);
  const term = await launch(api, { out: scratch("runs"), shell: "printf 'ready\\n'\nexec sleep 3600\n" });
  const sid = newSid();
  await bindSession(api, sid, term);
  await mockAnswer(page, sid, blocks);
  await openConversation(page, term);
  return term;
}

/** The second press. It has to be another gesture: one in the first half second does nothing. */
async function runNow(box: Locator): Promise<void> {
  await expect(box.locator(id("run-sure"))).toBeVisible();
  await box.page().waitForTimeout(700);
  await box.locator(id("run-now")).click();
}

const status = (box: Locator, text: string | RegExp): Promise<void> => expect(box.locator(id("run-status"))).toHaveText(text, { timeout: 60_000 });
const shows = (box: Locator, text: string): Promise<void> => expect(box.locator(`${id("run-screen")} .xterm-rows`)).toContainText(text, { timeout: 30_000 });

test.afterEach(async ({ request }) => {
  await killLaunched(new Api(request));
});

test("two commands share one shell, a password is typed where it is asked for, and the output is there after a reload", async ({ page, request }) => {
  test.setTimeout(240_000);
  const errs = collectPageErrors(page);
  const term = await prepare(page, request, [
    "mkdir -p small && cd small && export WORD=blue\nprintf 'in %s with %s\\n' \"${PWD##*/}\" \"$WORD\"",
    "printf 'Password: '; read -rs ANSWER; echo; echo \"${#ANSWER} letters\"",
  ]);
  const two = page.locator(id("run-box")).nth(0);
  const secret = page.locator(id("run-box")).nth(1);

  // One Run for the block, and the `!` one of the agent is not there.
  await expect(two.locator(id("run-run"))).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(id("convmd-run"))).toHaveCount(0);
  await two.locator(id("run-run")).click();
  await expect(two.locator(`${id("run-list")} code`)).toHaveCount(2);
  await expect(two.locator(id("run-now"))).toHaveText("Run now (2 commands)");
  await runNow(two);
  await shows(two, "in small with blue");
  await status(two, "Done");

  await secret.locator(id("run-run")).click();
  await runNow(secret);
  await status(secret, "Waiting for your password");
  await expect(secret.locator(".xterm-helper-textarea")).toBeFocused({ timeout: 15_000 });
  await page.keyboard.type(PASSWORD);
  await page.keyboard.press("Enter");
  await shows(secret, `${PASSWORD.length} letters`);
  await status(secret, "Done");
  expect(await page.content()).not.toContain(PASSWORD);

  // A new page: both runs stand under their blocks with what they printed.
  await openConversation(page, term);
  await status(two, "Done");
  await shows(two, "in small with blue");
  await status(secret, "Done");
  await shows(secret, `${PASSWORD.length} letters`);

  await two.locator(id("run-close")).click();
  await expect(two.locator(id("run-run"))).toBeVisible({ timeout: 30_000 });
  await expect(secret.locator(id("run-status"))).toHaveText("Done");
  expect(errs).toEqual([]);
});

test("after a failure it goes on in the same shell, and Stop ends a command", async ({ page, request }) => {
  test.setTimeout(240_000);
  const gate = join(scratch("gate"), "ready");
  await prepare(page, request, [`export KEPT=green\ntest -e '${gate}'\necho "still $KEPT"`, "sleep 600"]);
  const three = page.locator(id("run-box")).nth(0);
  await three.locator(id("run-run")).click();
  await runNow(three);
  await status(three, "Failed: it stopped at command 2 (exit code 1)");
  touch(gate);
  await three.locator(id("run-again")).click();
  await runNow(three);
  await shows(three, "still green");
  await status(three, "Done");

  const long = page.locator(id("run-box")).nth(1);
  await long.locator(id("run-run")).click();
  await runNow(long);
  await status(long, "Running");
  await long.locator(id("run-stop")).click();
  await status(long, "Stopped");
  await expect(long.locator(id("run-again"))).toHaveText("Start again");
});
