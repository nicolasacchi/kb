import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// NOW2 - the project's board stands in the Now tab: the questions that wait for the operator at the top, what another
// session took on its own row, and his notes for all agents. The board is a small one that behaves as the daemon's
// does (a post changes it, the page reads it again); its texts are made up. The same for Claude Code, omp and a plain
// shell, which has no session. A row keeps its height and its place when it is answered or removed. CHROMIUM only.

const PROJECT = "synthetic"; // the fake terminal's cwd is /synthetic
const OTHER_SID = "spec-other-session";
const at = (id: string) => `[data-testid="${id}"]`;

type Post = Record<string, unknown> & { seq: number; kind: string };
interface Sent {
  kind: string;
  line: string;
  re?: number;
  prov: { harness: string; origin: string };
}

const post = (seq: number, kind: string, over: Record<string, unknown> = {}): Post => ({
  seq,
  id: `p${seq}`,
  kind,
  line: `synthetic ${kind} ${seq}`,
  who: { origin: "agent", harness: "claude", session_short: "zzzz", tag: "claude/zzzz" },
  age_secs: 240,
  tier: "whole",
  marks: 0,
  pinned: false,
  contested: false,
  body: null,
  marks_by: [],
  has_sketch: false,
  ...over,
});

/** The board behind the page. `sent` is what the page posted. */
async function mockBoard(page: Page): Promise<{ sent: Sent[] }> {
  const other = { origin: "agent", harness: "omp", session_id: OTHER_SID, session_short: "oooo", tag: "omp/oooo" };
  let open: Post[] = [
    post(2, "warn", { line: "synthetic warning of an agent" }),
    post(3, "ask", { line: "synthetic agent-to-agent ask", to: "claude" }),
    post(4, "ask", { line: "which page first? going with the short one - ok, or the long one?", to: "you", waits_for_you: true }),
    post(5, "take", { line: "the total with two discounts", subject: "shop/order.ts", who: other, liveness: "live" }),
  ];
  const before = new Map<number, Post[]>();
  const sent: Sent[] = [];
  let head = 7;
  await page.route(new RegExp(`/api/slates/${PROJECT}\\?view=board`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({
        slug: PROJECT,
        head_seq: head,
        topics: [],
        folded_found_idea: 0,
        sections: Object.fromEntries(["now", "warn", "hand", "ask", "take", "found_idea", "tried"].map((k) => [k, open.filter((p) => p.kind === k)])),
      }),
    }),
  );
  await page.route(`**/api/slates/${PROJECT}/posts`, async (route) => {
    const body = route.request().postDataJSON() as Sent;
    sent.push(body);
    head += 1;
    before.set(head, open);
    if (body.kind === "warn") open = [...open, post(head, "warn", { line: body.line, age_secs: 0, who: { origin: "human", harness: "spa", session_short: "", tag: "you" } })];
    // The board as it was before the post that is taken back: an answered question waits again, a note is gone.
    else if (body.kind === "drop") open = before.get(body.re!) ?? open;
    else open = open.filter((p) => p.seq !== body.re);
    await route.fulfill({
      status: 201,
      contentType: "application/json",
      body: JSON.stringify({ post: { seq: head }, displaced: [], displaced_total: 0, nudge: null, head_seq: head }),
    });
  });
  return { sent };
}

const termRow = (over: Record<string, unknown>) => ({
  cwd: `/${PROJECT}`,
  started_unix: 1760000000,
  resume_sid: null,
  pane_pid: 1,
  cols: 120,
  rows: 40,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: "local:1",
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  state: "working",
  blocked: false,
  ...over,
});

async function open(page: Page, harness: string): Promise<{ sent: Sent[] }> {
  await installFakeTerminal(page, { total: 300, seedLines: 100, harness, project: PROJECT });
  // This terminal, and another one of the project.
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const terms = [
      termRow({ id: TERM_ID, harness, session_id: harness === "shell" ? null : SID }),
      termRow({ id: "t-other", harness: "omp", session_id: OTHER_SID, pane_pid: 2 }),
    ];
    return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ terms }) });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-now-board.html", project_slug: PROJECT }),
    }),
  );
  const board = await mockBoard(page);
  await page.addInitScript(() => {
    // The tab that is gone was the one he had open.
    if (localStorage.getItem("kb-term-rail-tab") === null) localStorage.setItem("kb-term-rail-tab", "board");
  });
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  return board;
}

/** Where the rows of the tab stand, in the coordinates of what scrolls: a row that moved or grew shows here. */
const places = (page: Page) =>
  page.evaluate(() => {
    const top = document.querySelector('[data-testid="now-rail"]')!.getBoundingClientRect().top;
    const ids = ["now-q", "now-sec-siblings", "now-notes", "now-queue"];
    return ids.map((id) => {
      const el = document.querySelector(`[data-testid="${id}"]`);
      return el === null ? null : Math.round(el.getBoundingClientRect().top - top);
    });
  });
/** The same once the tab has stopped filling in: its parts come from several reads. */
async function restingPlaces(page: Page): Promise<(number | null)[]> {
  let rows = await places(page);
  await expect(async () => {
    const was = rows;
    await page.waitForTimeout(700);
    rows = await places(page);
    expect(rows).toEqual(was);
  }).toPass({ timeout: 20_000 });
  return rows;
}
const heightOf = (page: Page, id: string) => page.locator(at(id)).evaluate((el) => Math.round(el.getBoundingClientRect().height));

for (const harness of ["claude", "omp", "shell"]) {
  test.describe(`NOW2 the board in Now, ${harness}`, () => {
    test.use({ viewport: { width: 1440, height: 1100 }, reducedMotion: "reduce" });

    test("a question is answered where it stands and can be taken back; nothing moves", async ({ page }) => {
      const { sent } = await open(page, harness);
      const tab = page.locator(at("term-tab-now"));
      // A stored choice of the tab that is gone opens Now.
      await expect(tab).toHaveAttribute("aria-selected", "true", { timeout: 20_000 });
      await expect(page.locator(at("term-tab-board"))).toHaveCount(0);
      await expect(tab.locator(".kb-panel__badge")).toHaveText("1", { timeout: 20_000 });
      await expect(page.locator(at("now-q"))).toHaveCount(1);
      await expect(page.locator(at("now-q-line"))).toHaveText("From another agent. Asked 4 min ago.");
      await expect(page.locator(at("now-sibling-line"))).toHaveText("Took 4 min ago: the total with two discounts");
      await expect(page.locator(at("now-queue-body"))).toBeVisible();

      const before = { rows: await restingPlaces(page), high: await heightOf(page, "now-q") };
      await page.locator(at("now-q-yes")).click();
      await expect(page.locator(at("now-q-said"))).toHaveText("You answered: Yes, go with what you suggest.");
      await expect(page.locator(at("now-q-line"))).toHaveText("Read at your next message, or sooner.");
      await expect(page.locator(at("now-q-undo"))).toBeFocused();
      expect({ rows: await places(page), high: await heightOf(page, "now-q") }).toEqual(before);
      await expect(tab.locator(".kb-panel__badge")).toHaveCount(0);

      await page.locator(at("now-q-undo")).click();
      await expect(page.locator(at("now-q-yes"))).toBeVisible();
      await expect(tab.locator(".kb-panel__badge")).toHaveText("1");
      expect({ rows: await places(page), high: await heightOf(page, "now-q") }).toEqual(before);

      await page.locator(at("now-q-write")).click();
      await page.locator(at("now-q-field")).fill("the long one");
      await page.locator(at("now-q-field")).press("Enter");
      await expect(page.locator(at("now-q-said"))).toHaveText("You answered: the long one");
      const prov = { harness: "spa", origin: "human" };
      expect(sent).toEqual([
        { kind: "answer", line: "Yes, go with what you suggest.", re: 4, prov },
        { kind: "drop", line: "Taken back", re: 8, prov },
        { kind: "answer", line: "the long one", re: 4, prov },
      ]);
    });

    test("a note is written, removed and put back in its place", async ({ page }) => {
      const { sent } = await open(page, harness);
      await page.locator(at("now-note-add")).click({ timeout: 20_000 });
      await page.locator(at("now-note-field")).fill("Do not touch the shop until Friday.");
      await page.locator(at("now-note-save")).click();
      const note = page.locator(at("now-note"));
      await expect(note).toHaveCount(1);
      await expect(note.locator(at("now-note-text"))).toHaveText("Do not touch the shop until Friday.");
      // The warning of an agent is not a note of his.
      await expect(page.locator(at("now-notes"))).not.toContainText("synthetic warning of an agent");
      const before = { rows: await restingPlaces(page), high: await heightOf(page, "now-note") };
      await note.locator(at("now-note-remove")).click();
      await expect(note.locator(at("now-note-line"))).toHaveText("Removed");
      expect({ rows: await places(page), high: await heightOf(page, "now-note") }).toEqual(before);
      await note.locator(at("now-note-undo")).click();
      await expect(note.locator(at("now-note-line"))).toHaveText("just now");
      expect({ rows: await places(page), high: await heightOf(page, "now-note") }).toEqual(before);
      expect(sent.map((s) => s.kind)).toEqual(["warn", "drop", "warn"]);
    });
  });
}

test.describe("NOW2 the board in Now, phone 390x844", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: "reduce" });

  test("the closed handle says how many questions wait; each control is a finger high and nothing runs over", async ({ page }) => {
    const { sent } = await open(page, "claude");
    const handle = page.locator(at("term-sheet-handle"));
    await expect(handle).toHaveAccessibleName("Show panels, 1 question for you", { timeout: 20_000 });
    await handle.click();
    await expect(page.locator(at("now-q-yes"))).toBeVisible();
    await expect(handle).toHaveAccessibleName("Hide panels, Now");
    await page.locator(at("now-q-write")).tap();
    const field = page.locator(at("now-q-field"));
    expect(await field.evaluate((el) => parseFloat(getComputedStyle(el).fontSize)), "no zoom at the focus").toBeGreaterThanOrEqual(16);
    for (const id of ["now-q-send", "now-q-cancel", "now-note-add"]) {
      expect((await page.locator(at(id)).boundingBox())!.height, id).toBeGreaterThanOrEqual(43.5);
    }
    const over = await page.locator(at("now-rail")).evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(over).toBeLessThanOrEqual(0);
    await field.fill("the long one");
    await page.locator(at("now-q-send")).tap();
    await expect(page.locator(at("now-q-said"))).toHaveText("You answered: the long one");
    expect(sent.map((s) => s.re)).toEqual([4]);
  });
});
