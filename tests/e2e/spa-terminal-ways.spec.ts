import { test, expect, type Locator, type Page } from "./test";
import { BASE, installCloseWatcherStub } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { BOX } from "./fixtures/convview-phone";
import { openMore } from "./fixtures/phone-more";
import { READER, READER_SCROLL, turnsSettled } from "./fixtures/reader";
import { pressTermMoreRow } from "./fixtures/term-more";

// WAYS-BUTTON: another way from one of the person's messages, and back to it. The daemon of the suite has no terminal
// tier, so the sessions, the plan and the acts are fakes with SYNTHETIC content; the page is real. Every reason and
// every sentence is pinned in web/src/terminal/ways; held here is what only a browser shows: nothing on the screen
// moves when a terminal goes back, also where nobody pressed, a finger finds the button, and nothing is sent.

/** The conversation after going back. */
const COPY = "019f0000-abcd-7000-8000-000000000001";
const TOTAL = 24;
const CHOSEN = 18;
const TEXT = `synthetic prompt number ${CHOSEN}\n\n  and its second part`;
const turnId = (n: number): string => `t-${String(n).padStart(12, "0")}`;
const FIELD = '[data-testid="kb-drive-input"]';
const tid = (id: string): string => `[data-testid="${id}"]`;

const TURNS = Array.from({ length: TOTAL }, (_, n) => ({
  id: turnId(n),
  ordinal: n,
  role: n % 2 === 0 ? "human" : "assistant",
  ts: null,
  sidechain: false,
  agent_id: null,
  items: [{ item: "Prose", text: n === CHOSEN ? TEXT : n % 2 === 0 ? `synthetic prompt number ${n}` : `synthetic answer ${n}. ${"filler text for height ".repeat(14)}` }],
  raw_lines: [n],
}));

interface Daemon {
  /** What was posted, by the last part of its path. */
  posted: Array<{ op: string; json: Record<string, unknown> }>;
  /** Refuse the next act with this sentence. */
  refuse: string | null;
  pasted(): unknown[];
  /** The terminal goes back, as another device would do it. */
  goBack(request: string): void;
}

async function open(page: Page, phone: boolean, harness: string): Promise<Daemon> {
  if (phone) await installCloseWatcherStub(page);
  const stats = (await installFakeTerminal(page, {
    total: 300,
    seedLines: 300,
    harness,
    tailText: BOX,
    drive: true,
    bracketPaste: true,
    viewer: "ws-e2eviewer01",
    project: "nocode",
  })) as unknown as { drive: Array<{ op: string; json: unknown }>; listRow(patch: Record<string, unknown>): void };
  let step: Record<string, unknown> | null = null;
  const now = (): number => Math.floor(Date.now() / 1000);
  const origin = { kind: "back", harness, session_id: SID, title: "Synthetic talk", captured: true, left_at: { n: CHOSEN / 2 + 1 }, by: "you", at_unix: now(), state: "opened", proof: "act" };
  const daemon: Daemon = {
    posted: [],
    refuse: null,
    pasted: () => stats.drive.filter((d) => d.op === "paste").map((d) => d.json),
    goBack: (request) => {
      step = { act: "back", request, term: TERM_ID, state: "opened", from_session_id: SID, session_id: COPY, turn_id: turnId(CHOSEN), fresh: true, at_unix: now() };
      stats.listRow({ session_id: COPY, state: "idle", origin });
    },
  };
  const gen = `${now() - 30}-${TOTAL}`;
  await page.route(`**/api/sessions/${SID}/view*`, (route) => {
    const u = new URL(route.request().url());
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let turns = TURNS;
    if (/^\d+$/.test(spec)) turns = TURNS.slice(-Number(spec));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      turns = TURNS.filter((t) => t.ordinal >= a && t.ordinal <= b);
    }
    return route.fulfill({
      json: {
        grammar: "session-view/1",
        session_id: SID,
        kb: "mem",
        artifact_id: "synthetic",
        turns_total: TOTAL,
        turns_returned: turns.length,
        ...(fields.includes("turns") ? { turns } : {}),
        ...(fields.includes("conversation")
          ? { conversation: { schema: "conversation/1", total: 0, from: null, next_cursor: null, capture_gen: gen, unchanged: u.searchParams.get("conv_gen") === gen, rows: [] } }
          : {}),
      },
    });
  });
  // The copy is not saved yet.
  await page.route(`**/api/sessions/${COPY}**`, (route) => route.fulfill({ status: 404, json: {} }));
  await page.route(`**/api/sessions/${COPY}/**`, (route) => route.fulfill({ status: 404, json: {} }));
  await page.route("**/api/sessions/live-status", (route) => route.fulfill({ json: { sessions: [] } }));
  await page.route(/\/api\/terms\/way\?/, (route) =>
    route.fulfill({
      json: { session_id: SID, harness, turn_id: turnId(CHOSEN), term: TERM_ID, n: CHOSEN / 2 + 1, after: 2, first: false, in_a_turn: false, pictures: 0, works: false, stopped: true },
    }),
  );
  await page.route(`**/api/terms/${TERM_ID}/way`, (route) => (step === null ? route.fulfill({ status: 404, json: {} }) : route.fulfill({ json: step })));
  await page.route(new RegExp(`/api/terms/${TERM_ID}/(go-back|return)$`), (route) => {
    const json = route.request().postDataJSON() as Record<string, unknown>;
    const op = route.request().url().split("/").pop() ?? "";
    daemon.posted.push({ op, json });
    if (daemon.refuse !== null) {
      const detail = daemon.refuse;
      daemon.refuse = null;
      return route.fulfill({ status: 409, contentType: "application/problem+json", body: JSON.stringify({ detail }) });
    }
    if (op === "go-back") daemon.goBack(String(json.request));
    else {
      step = { act: "return", request: json.request, term: TERM_ID, state: "opened", from_session_id: COPY, session_id: SID, fresh: false, at_unix: now() };
      stats.listRow({ session_id: SID, state: "idle" });
    }
    return route.fulfill({ json: step });
  });
  await page.addInitScript(() => window.localStorage.setItem("kb.term.openAs", "conversation"));
  await page.goto(`${BASE}/term/${TERM_ID}`);
  await expect(page.locator(READER)).toContainText(`synthetic answer ${TOTAL - 1}`, { timeout: 30_000 });
  await turnsSettled(page);
  return daemon;
}

const turn = (page: Page, n: number): Locator => page.locator(`${READER} [data-turn="${turnId(n)}"]`);
const topOf = async (l: Locator): Promise<number> => (await l.boundingBox())!.y;

/** The chosen message stands in the middle of the conversation. */
async function readChosen(page: Page): Promise<void> {
  await page.locator(READER_SCROLL).evaluate((el, id) => {
    const t = el.querySelector(`[data-turn="${id}"]`)!;
    el.scrollTop += t.getBoundingClientRect().top - el.getBoundingClientRect().top - el.clientHeight / 2;
  }, turnId(CHOSEN));
  await page.waitForTimeout(400);
  await turnsSettled(page);
}

for (const vp of [
  { tag: "computer, claude", phone: false, harness: "claude", use: { viewport: { width: 1280, height: 800 } } },
  { tag: "phone 390x844, claude", phone: true, harness: "claude", use: { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true } },
]) {
  test.describe(`from here (${vp.tag})`, () => {
    test.use(vp.use);

    test("go back: nothing moves, the message comes back on a press and is not sent, and Return works at once", async ({ page }) => {
      const daemon = await open(page, vp.phone, vp.harness);
      await readChosen(page);
      const from = turn(page, CHOSEN).locator(tid("convview-from-here"));
      if (vp.phone) {
        const box = (await from.boundingBox())!;
        expect(Math.min(box.width, box.height)).toBeGreaterThanOrEqual(43.5);
      }
      await expect(turn(page, CHOSEN - 1).locator(tid("convview-from-here"))).toHaveCount(0);
      const before = await topOf(turn(page, CHOSEN - 1));
      await from.click();
      await expect(page.locator(tid("from-here-quote"))).toHaveText(`"synthetic prompt number ${CHOSEN}"`);
      await expect(page.locator(tid("from-here-back-second"))).toHaveText("This message and your 2 after it stay in the earlier way.");
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);

      await page.locator(tid("from-here-back-go")).click();
      await expect(page.locator(tid("from-here-sheet"))).toHaveCount(0);
      await expect(page.locator(tid("way-start-says"))).toHaveText(`You went back to before message ${CHOSEN / 2 + 1}.`);
      await expect(turn(page, CHOSEN)).toHaveCount(0);
      await page.waitForTimeout(500);
      expect(Math.abs((await topOf(turn(page, CHOSEN - 1))) - before)).toBeLessThanOrEqual(2);
      expect(daemon.posted).toEqual([{ op: "go-back", json: { session_id: SID, turn_id: turnId(CHOSEN), request: expect.any(String) } }]);

      await expect(page.locator(FIELD)).toHaveValue("");
      await page.locator(tid("way-start-put")).click();
      await expect(page.locator(FIELD)).toHaveValue(TEXT);
      expect(daemon.pasted()).toEqual([]);

      daemon.refuse = "There is text on the prompt. Send it or clear it first.";
      await page.locator(tid("way-start-return")).click();
      await expect(page.locator(tid("way-start-says"))).toHaveText("There is text on the prompt. Send it or clear it first.");
      await page.locator(tid("way-start-return")).click();
      await expect(turn(page, TOTAL - 1)).toBeAttached();
      await expect(page.locator(tid("way-start"))).toHaveCount(0);
      expect(daemon.posted.slice(1).map((p) => [p.op, p.json.session_id])).toEqual([
        ["return", SID],
        ["return", SID],
      ]);
    });

    test("another device went back: here the page does not move and says it once", async ({ page }) => {
      await page.addInitScript(() => localStorage.setItem("kb:sse:transport", "direct"));
      let tell: () => void = () => undefined;
      const told = new Promise<void>((resolve) => (tell = resolve));
      let served = false;
      await page.route("**/api/events**", async (route) => {
        if (served) await new Promise((r) => setTimeout(r, 4_000));
        else {
          served = true;
          await told;
          return route.fulfill({ status: 200, contentType: "text/event-stream", body: `id: 1\nevent: term.state\ndata: ${JSON.stringify({ payload: { id: TERM_ID } })}\n\n` });
        }
        return route.fulfill({ status: 200, contentType: "text/event-stream", body: ": idle\n\n" }).catch(() => undefined);
      });
      const daemon = await open(page, vp.phone, vp.harness);
      await readChosen(page);
      const before = await topOf(turn(page, CHOSEN - 1));
      daemon.goBack("another-device");
      tell();
      await expect(turn(page, CHOSEN)).toHaveCount(0, { timeout: 20_000 });
      await expect(page.locator(tid("convview-ways"))).toContainText("This terminal went back to before message");
      await expect(page.locator(tid("way-start"))).toHaveCount(0);
      await page.waitForTimeout(500);
      expect(Math.abs((await topOf(turn(page, CHOSEN - 1))) - before)).toBeLessThanOrEqual(2);
      expect(daemon.posted).toEqual([]);
    });

    test("More has the last five messages, and older ones on a press", async ({ page }) => {
      await open(page, vp.phone, vp.harness);
      if (vp.phone) {
        await openMore(page);
        await page.locator(tid("kb-term-more-from-earlier")).click();
      } else await pressTermMoreRow(page, "kb-term-more-from-earlier");
      const picks = page.locator(tid("from-here-pick"));
      await expect(page.locator(tid("from-here-now"))).toBeVisible();
      await expect(picks).toHaveCount(5);
      await expect(picks.first()).toContainText(`synthetic prompt number ${TOTAL - 2}`);
      if (vp.phone) expect((await picks.first().boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
      await page.locator(tid("from-here-older")).click();
      await expect(picks).toHaveCount(10);
      await page.locator(tid("from-here-cancel")).click();
      await expect(page.locator(tid("from-here-list"))).toHaveCount(0);
    });
  });
}
