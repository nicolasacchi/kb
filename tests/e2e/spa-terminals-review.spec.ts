import { test, expect, type Locator, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal } from "./fixtures/fake-tap.mjs";

// To review: every terminal whose agent finished a turn since the operator last looked, read and answered on one
// page. The terminals, their sessions, the conversations and the route a message goes to are synthetic, so what the
// page shows and sends is all that is told here; the address is the daemon's own app shell. CHROMIUM only.

const PAGE = `${BASE}/terminals/_review`;
const id = (t: string): string => `[data-testid="${t}"]`;

interface Synthetic {
  id: string;
  name: string;
  state: "waiting" | "working";
  blocked?: boolean;
  /** How long ago its turn ended or began, seconds. */
  ago: number;
  answer: string;
}
const LONG = Array.from({ length: 60 }, (_, i) => `Synthetic paragraph ${i + 1} of a long answer.`).join("\n\n");
const FIRST: Synthetic = { id: "t-e2e-first", name: "Synthetic first", state: "waiting", ago: 900, answer: LONG };
const SECOND: Synthetic = { id: "t-e2e-second", name: "Synthetic second", state: "waiting", ago: 600, answer: "The **second** answer." };
const THIRD: Synthetic = { id: "t-e2e-third", name: "Synthetic third", state: "waiting", ago: 300, answer: LONG };
const ASKS: Synthetic = { id: "t-e2e-asks", name: "Synthetic question", state: "working", blocked: true, ago: 100, answer: "" };
const BUSY: Synthetic = { id: "t-e2e-busy", name: "Synthetic worker", state: "working", ago: 720, answer: "" };

const sidOf = (t: Synthetic): string => `sid-${t.id}`;

interface Fake {
  terms: Synthetic[];
  /** Every message: whose terminal, and its body. */
  sent: Array<{ term: string; body: unknown }>;
  /** The refusal of the next message. */
  refuse: string | null;
}

async function install(page: Page, terms: Synthetic[]): Promise<Fake> {
  const fake: Fake = { terms, sent: [], refuse: null };
  const start = Math.floor(Date.now() / 1000);
  await installFakeTerminal(page, { total: 300, seedLines: 100 });
  // Each was looked at an hour ago in this browser.
  await page.addInitScript(
    ({ sids, at }) => {
      if (localStorage.getItem("kb-term-looked") === null) localStorage.setItem("kb-term-looked", JSON.stringify(sids.map((sid) => [sid, at, null])));
    },
    { sids: terms.map(sidOf), at: (start - 3600) * 1000 },
  );
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      json: {
        terms: fake.terms.map((t) => ({
          id: t.id,
          harness: "claude",
          cwd: "/synthetic/alpha",
          started_unix: start - 7200,
          resume_sid: null,
          pane_pid: 1,
          cols: 120,
          rows: 40,
          bracket_paste_flag: true,
          pane_dead: false,
          exit_code: null,
          grid_owner: "local:1",
          conf_version: 1,
          anchor_pid: null,
          stale: false,
          session_id: sidOf(t),
          state: t.state,
          blocked: t.blocked === true,
          label: t.name,
        })),
      },
    });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: fake.terms.map((t) => ({
          session_id: sidOf(t),
          harness: "claude",
          holder: t.state === "waiting" ? "human" : "agent",
          state: t.state,
          source: "hook",
          confidence: "observed",
          since_unix: start - t.ago,
          since_secs: t.ago,
          resume: "",
          term: t.id,
          blocked: t.blocked === true,
        })),
      },
    }),
  );
  await page.route("**/api/sessions/*/view*", (route) => {
    const sid = new URL(route.request().url()).pathname.split("/")[3];
    const t = terms.find((x) => sidOf(x) === sid);
    if (t === undefined) return route.fallback();
    const turn = (ordinal: number, role: string, items: unknown[]) => ({ id: `t-${String(ordinal).padStart(12, "0")}`, ordinal, role, ts: null, sidechain: false, agent_id: null, items, raw_lines: [] });
    const edit = {
      item: "ToolCall",
      name: "Edit",
      kind: "file",
      headline: "src/synthetic.ts",
      input_view: { kind: "Small", pretty: "" },
      result: { preview: "ok", is_error: false, raw: "" },
      unpaired: false,
      path_for_link: "/synthetic/alpha/src/synthetic.ts",
    };
    const turns = [turn(0, "human", [{ item: "Prose", text: `synthetic prompt of ${t.name}` }]), turn(1, "assistant", [edit, { item: "Prose", text: t.answer }])];
    return route.fulfill({
      json: {
        grammar: "session-view/1",
        session_id: sid,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: turns.length,
        turns_returned: turns.length,
        turns,
        conversation: { schema: "conversation/1", total: 0, from: null, next_cursor: null, capture_gen: `${start - t.ago}-${turns.length}`, unchanged: false, rows: [] },
      },
    });
  });
  await page.route("**/api/terms/*/paste", (route) => {
    const req = route.request();
    fake.sent.push({ term: new URL(req.url()).pathname.split("/")[3], body: req.postDataJSON() });
    const { refuse } = fake;
    fake.refuse = null;
    if (refuse === null) return route.fulfill({ json: { entered: true } });
    return route.fulfill({
      status: 409,
      contentType: "application/problem+json",
      body: JSON.stringify({ type: "urn:kb:errors:terminal-conflict", title: "Conflict", detail: refuse }),
    });
  });
  return fake;
}

const card = (page: Page, t: Synthetic): Locator => page.locator(`${id("review-card")}[data-term="${t.id}"]`);
const field = (page: Page, t: Synthetic): Locator => card(page, t).locator(id("kb-drive-input"));

test.describe("To review, desktop", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("from the door of the Terminals page: read, answer, the next one; Seen, Undo, and the page is empty", async ({ page }) => {
    const fake = await install(page, [THIRD, FIRST, ASKS, SECOND, BUSY]);
    await page.goto(`${BASE}/terminals`);
    const door = page.getByRole("link", { name: "To review 3" });
    await expect(door).toBeVisible({ timeout: 20_000 });
    await door.click();
    await expect(page).toHaveURL(PAGE);

    await expect(page.locator(id("review-card"))).toHaveCount(3);
    expect(await page.locator(id("review-card")).evaluateAll((els) => els.map((e) => e.getAttribute("data-term")))).toEqual([FIRST.id, SECOND.id, THIRD.id]);
    await expect(page.locator(id("review-asks"))).toHaveText("1 terminal asks you something");
    const first = card(page, FIRST);
    await expect(first.locator(id("review-prompt"))).toHaveText(`You: synthetic prompt of ${FIRST.name}`);
    await expect(first.locator(id("review-files"))).toContainText("1 file changed: synthetic.ts");

    // The long answer is folded; opened it is there to its end.
    const end = first.getByText("Synthetic paragraph 60 of a long answer.");
    const fold = first.locator(id("review-text"));
    const folded = (await fold.boundingBox())!.height;
    expect(folded).toBeLessThan(500);
    await first.locator(id("review-all")).click();
    await expect(first.locator(id("review-all"))).toHaveText("Show less");
    expect((await fold.boundingBox())!.height).toBeGreaterThan(folded);
    await end.scrollIntoViewIfNeeded();
    await expect(end).toBeInViewport();

    // Refused: the text stays, with the reason beside it.
    fake.refuse = "somebody else types there";
    await field(page, FIRST).fill("go on with it");
    await field(page, FIRST).press("Enter");
    await expect(first.locator(id("kb-drive-caption"))).toHaveText("somebody else types there");
    await expect(field(page, FIRST)).toHaveValue("go on with it");
    await field(page, FIRST).press("Enter");
    await expect(first).toHaveCount(0);
    const message = { term: FIRST.id, body: { text: "go on with it", enter: true } };
    expect(fake.sent).toEqual([message, message]);
    await expect(field(page, SECOND)).toBeFocused();
    await expect(card(page, SECOND).getByRole("heading", { name: SECOND.name })).toBeInViewport();

    await card(page, SECOND).locator(id("review-seen")).click();
    await card(page, THIRD).locator(id("review-seen")).click();
    await expect(page.locator(id("review-empty"))).toBeVisible();
    await expect(page.locator(id("review-working"))).toContainText(BUSY.name);
    await expect(page.locator(id("review-working"))).toContainText("12m");
    await page.getByRole("button", { name: "Undo" }).click();
    await expect(card(page, THIRD)).toBeVisible();
    await expect(card(page, SECOND)).toHaveCount(0);

    // The Terminals page says the same.
    await page.locator(id("review-hub")).click();
    await expect(page.getByRole("link", { name: "To review 1" })).toBeVisible();
    await expect(page.locator(id("hub-since"))).toHaveCount(1);
    await expect(page.locator(`${id("hub-row")}[data-term="${THIRD.id}"] ${id("hub-since")}`)).toBeVisible();
  });
});

test.describe("To review, phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("44 px targets, no sideways scroll; a reply sent with a tap leaves the keyboard in the next card, which shows from its top", async ({ page }) => {
    await installCloseWatcherStub(page);
    const fake = await install(page, [FIRST, SECOND, THIRD]);
    // Straight to the address: the daemon serves the app there.
    await page.goto(PAGE);
    await expect(card(page, FIRST).locator(id("review-all"))).toBeVisible({ timeout: 20_000 });
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
    const boxes = await page.locator(`${id("review-page")} .kb-review__btn, ${id("review-page")} .kb-drive__send, ${id("review-page")} .kb-drive__input`).evaluateAll((els) =>
      els.map((e) => {
        const r = e.getBoundingClientRect();
        return { what: e.textContent, height: r.height, width: r.width, right: r.right };
      }),
    );
    expect(boxes.length).toBeGreaterThan(10);
    for (const b of boxes) {
      expect(b.height, `${b.what} height`).toBeGreaterThanOrEqual(43.5);
      expect(b.width, `${b.what} width`).toBeGreaterThanOrEqual(43.5);
      expect(b.right, `${b.what} right edge`).toBeLessThanOrEqual(390);
    }

    await field(page, FIRST).tap();
    await field(page, FIRST).fill("yes");
    await card(page, FIRST).locator(id("kb-drive-send")).tap();
    await expect(card(page, FIRST)).toHaveCount(0);
    expect(fake.sent).toEqual([{ term: FIRST.id, body: { text: "yes", enter: true } }]);
    await expect(field(page, SECOND)).toBeFocused();
    await expect(card(page, SECOND).getByRole("heading", { name: SECOND.name })).toBeInViewport();
  });

  test("a card above that leaves by itself does not move what is read", async ({ page }) => {
    test.setTimeout(90_000);
    await installCloseWatcherStub(page);
    const fake = await install(page, [FIRST, SECOND, THIRD]);
    await page.goto(PAGE);
    const third = card(page, THIRD);
    await third.evaluate((el) => el.scrollIntoView({ block: "start" }));
    await expect(third.locator(id("review-all"))).toBeVisible({ timeout: 20_000 });
    await third.locator(id("review-all")).tap();
    await third.evaluate((el) => {
      const view = el.closest(".view")!;
      view.scrollTop += el.getBoundingClientRect().top - view.getBoundingClientRect().top + 300;
    });
    // Two frames: the page has seen where the reader is.
    await page.evaluate(() => new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))));
    const top = (await third.boundingBox())!.y;
    fake.terms = [{ ...FIRST, state: "working", ago: 1 }, SECOND, THIRD];
    await expect(card(page, FIRST)).toHaveCount(0, { timeout: 30_000 });
    expect(Math.abs((await third.boundingBox())!.y - top)).toBeLessThanOrEqual(2);
  });
});
