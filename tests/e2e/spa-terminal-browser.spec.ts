import { test, expect, type Locator, type Page, type WebSocketRoute } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";

// BROWSER - the browser of an agent, watched, taken over and given back. The runner, its browser and the login page
// are made up here: the picture is drawn by this file, and what the page of kb sends is played on it. The routes of
// the daemon have their own test with a fake runner (crates/kb-server/tests/terms_browser.rs). CHROMIUM only.

const VIEW = "v7k2m9qa";
const HOLD = "5f0c2a9b7d1e4c3a8b6f0e2d4c6a8b0d";
const PAGE_W = 1280;
const PAGE_H = 800;
/** Where the made-up page has its fields and its button, in its own pixels. */
const SPOT = { name: { x: 640, y: 300 }, password: { x: 640, y: 400 }, button: { x: 640, y: 500 } } as const;
type Spot = keyof typeof SPOT;
const QUESTION = "Please log in to the made-up shop in the kb browser.";

interface Status {
  state: "none" | "idle" | "agent" | "person";
  page: { n: number; address: string; login: boolean } | null;
  field: { kind: string; choices: string[]; chosen: number | null } | null;
  person_since_unix: number | null;
}
type Event = { kind: "tap"; x: number; y: number } | { kind: "wheel"; dy: number } | { kind: "text"; text: string } | { kind: "key"; key: string } | { kind: "choose"; index: number };

/** The runner: one browser with one made-up shop in it. */
class FakeRunner {
  status: Status = { state: "agent", page: { n: 1, address: "https://shop.example/login", login: true }, field: null, person_since_unix: null };
  readonly typed: Record<"name" | "password", string> = { name: "", password: "" };
  readonly seqs: number[] = [];
  focus: "name" | "password" | null = null;
  loggedIn = false;
  got = 0;
  sockets = 0;
  private frame = 0;
  private ws: WebSocketRoute | null = null;
  private jpeg = Buffer.alloc(0);

  constructor(private readonly page: Page) {}

  wire(): object {
    return { gone: null, setup: "ready", program: "Chromium (made up)", logins: "temporary", kept: false, ...this.status };
  }
  async draw(): Promise<void> {
    const shot = await this.page.evaluate(
      ({ w, h, title }) => {
        const c = document.createElement("canvas");
        c.width = w;
        c.height = h;
        const g = c.getContext("2d")!;
        g.fillStyle = "#ffffff";
        g.fillRect(0, 0, w, h);
        g.fillStyle = "#102030";
        g.font = "48px sans-serif";
        g.fillText(title, 420, 200);
        return c.toDataURL("image/jpeg", 0.7).split(",")[1]!;
      },
      { w: PAGE_W, h: PAGE_H, title: this.loggedIn ? "Your orders" : "Made-up shop" },
    );
    this.jpeg = Buffer.from(shot, "base64");
  }
  say(): void {
    this.ws?.send(JSON.stringify({ t: "state", view: VIEW, here: this.status.state === "person", status: this.wire() }));
  }
  picture(): void {
    if (this.status.page === null) return;
    this.frame += 1;
    const head = Buffer.alloc(16);
    head.writeUInt8(1, 0);
    head.writeUInt8(1, 1);
    head.writeUInt32BE(this.frame, 4);
    head.writeUInt32BE(this.status.page.n, 8);
    head.writeUInt16BE(PAGE_W, 12);
    head.writeUInt16BE(PAGE_H, 14);
    this.ws?.send(Buffer.concat([head, this.jpeg]));
  }
  async connect(ws: WebSocketRoute): Promise<void> {
    this.sockets += 1;
    this.ws = ws;
    ws.onMessage((m) => {
      if ((JSON.parse(String(m)) as { t: string }).t === "got") this.got += 1;
    });
    await this.draw();
    this.say();
    this.picture();
  }
  private async play(e: Event): Promise<void> {
    if (e.kind === "tap") {
      const x = (e.x / 65_535) * PAGE_W;
      const y = (e.y / 65_535) * PAGE_H;
      const hit = (Object.keys(SPOT) as Spot[]).find((k) => Math.abs(SPOT[k].x - x) < 150 && Math.abs(SPOT[k].y - y) < 30);
      this.focus = hit === "name" || hit === "password" ? hit : null;
      if (hit === "button") await this.submit();
    } else if (e.kind === "text" && this.focus !== null) this.typed[this.focus] += e.text;
    else if (e.kind === "key") {
      if (e.key === "tab") this.focus = this.focus === "name" ? "password" : null;
      if (e.key === "backspace" && this.focus !== null) this.typed[this.focus] = this.typed[this.focus].slice(0, -1);
      if (e.key === "enter") await this.submit();
    }
    const kind = this.focus === null ? "none" : this.focus === "name" ? "text" : "password";
    this.status.field = { kind, choices: [], chosen: null };
  }
  private async submit(): Promise<void> {
    if (this.typed.name === "" || this.typed.password === "") return;
    this.loggedIn = true;
    this.focus = null;
    this.status.page = { n: 1, address: "https://shop.example/orders", login: false };
    await this.draw();
  }
  async install(): Promise<void> {
    const at = `**/api/terms/${TERM_ID}/browser`;
    const ok = (body: object) => ({ status: 200, contentType: "application/json", headers: { "Cache-Control": "no-store" }, body: JSON.stringify(body) });
    await this.page.route(at, (route) => route.fulfill(ok(this.wire())));
    await this.page.route(`${at}/*`, async (route) => {
      const req = route.request();
      const op = new URL(req.url()).pathname.split("/").pop();
      expect(req.headers()["x-kb-intent"]).toBe("terminal");
      const body = (req.postData() === null ? {} : req.postDataJSON()) as { view?: string; hold?: string; seq?: number; page?: number; events?: Event[] };
      if (op === "ticket") return route.fulfill(ok({ ticket: "made-up-ticket", expires_in: 30, term: TERM_ID }));
      if (op === "take") {
        expect(body.view).toBe(VIEW);
        this.status = { ...this.status, state: "person", person_since_unix: 1_760_000_000, field: { kind: "none", choices: [], chosen: null } };
        this.say();
        return route.fulfill(ok({ hold: HOLD, reloaded: true, status: this.wire() }));
      }
      expect(body.hold).toBe(HOLD);
      if (op === "input") {
        this.seqs.push(body.seq!);
        for (const e of body.events!) await this.play(e);
        this.say();
        this.picture();
        return route.fulfill(ok({ seq: body.seq, done: body.events!.length, status: this.wire() }));
      }
      expect(op).toBe("give");
      this.status = { ...this.status, state: "idle", field: null, person_since_unix: null };
      this.say();
      return route.fulfill(ok({ emptied: 0, status: this.wire() }));
    });
    await this.page.routeWebSocket(new RegExp(`/api/terms/${TERM_ID}/browser/ws\\?`), (ws) => void this.connect(ws));
  }
}

async function open(page: Page, phone: boolean): Promise<FakeRunner> {
  await installFakeTerminal(page, { total: 300, seedLines: 100, harness: "claude", ...(phone ? { drive: true } : {}) });
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as { terminal?: object };
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true, terminal: { files: null, exec: false, ...j.terminal, enabled: true, browser: true } } });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: [
          {
            session_id: SID,
            harness: "claude",
            holder: "agent",
            state: "working",
            source: "hook",
            confidence: "observed",
            since_unix: 1_760_000_000,
            since_secs: 10,
            resume: "",
            blocked: true,
            blocked_since_unix: 1_760_000_000,
            blocked_tool: "AskUserQuestion",
            request: { kind: "question", tool: "AskUserQuestion", question: QUESTION, options: ["Done", "I cannot"] },
            term: TERM_ID,
          },
        ],
      },
    }),
  );
  const runner = new FakeRunner(page);
  await runner.install();
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.getByTestId("term-shell")).toHaveAttribute("data-kb-term-layout", phone ? "phone" : "desktop", { timeout: 20_000 });
  return runner;
}

const at = (page: Page, id: string): Locator => page.getByTestId(id);

/** Where a place of the made-up page is on the screen. */
async function spot(page: Page, name: Spot): Promise<{ x: number; y: number }> {
  // It is fitted to its room a frame after the room changed.
  let last = "";
  await expect
    .poll(async () => {
      const was = last;
      last = JSON.stringify(await at(page, "browser-picture").boundingBox());
      return last === was;
    })
    .toBe(true);
  const b = JSON.parse(last) as { x: number; y: number; width: number; height: number };
  return { x: b.x + (SPOT[name].x / PAGE_W) * b.width, y: b.y + (SPOT[name].y / PAGE_H) * b.height };
}

test.describe("BROWSER on a computer", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("from the question: watch, take over, log in, give back", async ({ page }) => {
    const runner = await open(page, false);
    await at(page, "ask-browser").click({ timeout: 25_000 });
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}\\?browser=`));
    const view = at(page, "browser-view");
    await expect(view).toHaveAttribute("data-link", "open");
    await expect(at(page, "browser-who")).toHaveText("The agent is using it.");
    await expect(at(page, "browser-address")).toHaveText("https://shop.example/login");
    await expect(at(page, "browser-picture")).toBeVisible();
    await expect.poll(() => runner.got).toBeGreaterThan(0);

    // Watching sends nothing.
    const name = await spot(page, "name");
    await page.mouse.click(name.x, name.y);
    expect(runner.seqs).toEqual([]);

    await at(page, "browser-take").click();
    await expect(at(page, "browser-who")).toHaveText("You are using it. The agent waits.");
    await expect(at(page, "browser-login-note")).toHaveText("After this the agent can act here in your name.");

    const there = await spot(page, "name");
    await page.mouse.click(there.x, there.y);
    const field = at(page, "browser-field");
    await expect(field).toBeFocused();
    await expect(field).toHaveAttribute("type", "text");
    await page.keyboard.type("niccolò");
    await page.keyboard.press("Backspace");
    await page.keyboard.type("ò");
    await page.keyboard.press("Tab");
    await expect(field).toHaveAttribute("type", "password");
    await expect(field).toHaveValue("");
    await page.keyboard.type("made-up-secret");
    await expect.poll(() => runner.typed).toEqual({ name: "niccolò", password: "made-up-secret" });
    await page.keyboard.press("Enter");
    await expect(at(page, "browser-address")).toHaveText("https://shop.example/orders");
    expect(runner.seqs).toEqual(runner.seqs.map((_, i) => i + 1));

    await at(page, "browser-give").click();
    await expect(at(page, "browser-who")).toHaveText("The agent is not using it now.");
    await expect(field).toHaveCount(0);

    // Nothing of it is left in this browser, and Close leads back to the terminal.
    expect(await page.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }]))).not.toContain("made-up-secret");
    await at(page, "browser-close").click();
    await expect(view).toHaveCount(0);
    await expect(page).toHaveURL(new RegExp(`/terminals/${TERM_ID}$`));
  });
});

test.describe("BROWSER on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("the same with fingers: tap, type, the key for the next field, the button of the page", async ({ page }) => {
    const runner = await open(page, true);
    await at(page, "ask-browser").tap({ timeout: 25_000 });
    await expect(at(page, "browser-picture")).toBeVisible();
    await at(page, "browser-take").tap();
    const field = at(page, "browser-field");
    await expect(field).toBeVisible();
    // The keyboard of the phone comes when it is asked.
    await expect(field).not.toBeFocused();

    // Nearer first: the page is as wide as a computer's.
    await at(page, "browser-zoom").tap();
    await expect.poll(async () => (await at(page, "browser-picture").boundingBox())!.width).toBeGreaterThan(900);
    await at(page, "browser-zoom").tap();
    await expect.poll(async () => (await at(page, "browser-picture").boundingBox())!.width).toBeLessThan(400);

    const name = await spot(page, "name");
    await page.touchscreen.tap(name.x, name.y);
    await expect.poll(() => runner.focus).toBe("name");
    await field.tap();
    await field.pressSequentially("anna");
    await at(page, "browser-key-tab").tap();
    await expect(field).toHaveAttribute("type", "password");
    await expect(field).toBeFocused();
    await field.pressSequentially("made-up");
    const button = await spot(page, "button");
    await page.touchscreen.tap(button.x, button.y);
    await expect(at(page, "browser-address")).toHaveText("https://shop.example/orders");
    expect(runner.typed).toEqual({ name: "anna", password: "made-up" });

    await at(page, "browser-give").tap();
    await expect(at(page, "browser-who")).toHaveText("The agent is not using it now.");
  });
});
