import { test, expect } from "./test";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { e2ePort } from "./helpers";
import { SETTLE, boxesOf } from "./fixtures/boxes";

// DISP14 - the Dispatch board end to end: a daemon of its own (port 4740) with
// `[dispatch]` and `[terminal]` both on, a hand-seeded SYNTHETIC ledger holding
// two acts that wait for the operator, and a real browser that opens /dispatch,
// reads the full text, clicks Approve and watches the row leave Needs-you and
// read `queued` - with exactly one approve row appended to the ledger.
// DISP31: the acts are RECENT (a pending act expires after five minutes) and the
// first is an `ask` (a kind with no delivery path, so approving it is one row);
// the second is a `send` whose raw text lives nowhere (what a restart leaves
// behind): its Approve is refused `text-lost`, the card says so, Deny clears it.
//
// A daemon of its own, not the shared one: the shared daemon runs with both
// tiers off, and turning them on there would move every other spec's DOM.
// Named `zzz-` like the other specs that add state the rest never expect.

const REPO_ROOT = resolve(__dirname, "..", "..");
const KB_SERVER_BIN = resolve(REPO_ROOT, "target", "fast", "kb-server");
const SPA_DIST = resolve(REPO_ROOT, "web", "dist");
const PORT = e2ePort(4740);
const BASE = `http://127.0.0.1:${PORT}`;
const DAEMON = "dispatch-e2e";
const INTERRUPT_TEXT = "stop what you are doing and read the new brief first";
const PENDING_TEXT = "please run the migration for the demo project, then report the row count";

let proc: ChildProcess | null = null;
let ledgerPath = "";

function row(o: Record<string, unknown>): string {
  return JSON.stringify(o);
}

function ledgerLines(): string[] {
  return readFileSync(ledgerPath, "utf-8")
    .split("\n")
    .filter((l) => l.trim() !== "");
}

async function waitForDaemon(timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`${BASE}/api/identity`);
      if (r.ok) return true;
    } catch {
      // not up yet
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  return false;
}

test.beforeAll(async () => {
  const tmp = mkdtempSync(join(tmpdir(), "kb-dispatch-e2e-"));
  const source = join(tmp, "corpus");
  mkdirSync(source, { recursive: true });
  writeFileSync(join(source, "seed.md"), "# seed\n\none doc\n", "utf-8");
  const cfg = join(tmp, "kb.toml");
  writeFileSync(
    cfg,
    `[daemon]
name = "${DAEMON}"

[server]
addr = "127.0.0.1:${PORT}"

[defaults]
disable_embedder_fallback = true

[terminal]
enabled = true

[dispatch]
enabled = true

[kb.demo]
path = "${source}"
`,
    "utf-8",
  );
  // KB_HOME = <tmp>/{state,config,cache}; the daemon's state is <state>/<name>.
  const dispatchDir = join(tmp, "state", DAEMON, "dispatch");
  mkdirSync(dispatchDir, { recursive: true });
  mkdirSync(join(tmp, "config"), { recursive: true });
  mkdirSync(join(tmp, "cache"), { recursive: true });
  ledgerPath = join(dispatchDir, "ledger.jsonl");
  const zeros = "0".repeat(64);
  const nowSecs = Math.floor(Date.now() / 1000);
  const LOST_TEXT = "a send whose raw text died with the previous process";
  writeFileSync(
    ledgerPath,
    [
      row({
        seq: 1,
        id: "d-1",
        at: nowSecs,
        kind: "ask",
        from: { kind: "session", id: "s-demo-aa11", harness: "claude", strength: "claimed" },
        to: { session_id: "s-demo-bb22", harness: "omp", cwd_basename: "demo" },
        depth: 0,
        body: { scrubbed: PENDING_TEXT, sha256: zeros, len: PENDING_TEXT.length },
        consent: "operator",
      }),
      row({
        seq: 2,
        id: "d-2",
        at: nowSecs,
        kind: "send",
        from: { kind: "session", id: "s-demo-cc33", harness: "claude", strength: "claimed" },
        to: { session_id: "s-demo-dd44", harness: "omp", cwd_basename: "demo" },
        depth: 0,
        body: { scrubbed: LOST_TEXT, sha256: zeros, len: LOST_TEXT.length },
        consent: "operator",
      }),
      // DISP33: an interrupt waiting for the operator. It is only read, never approved.
      row({
        seq: 3,
        id: "d-3",
        at: nowSecs,
        kind: "interrupt",
        from: { kind: "session", id: "s-demo-ee55", harness: "claude", strength: "claimed" },
        to: { session_id: "s-demo-ff66", harness: "claude", cwd_basename: "demo" },
        depth: 0,
        body: { scrubbed: INTERRUPT_TEXT, sha256: zeros, len: INTERRUPT_TEXT.length },
        consent: "operator",
      }),
      // DISPSTALE: d-4 is approved by the first test below; d-5 is seeded 290 s old, so its five minutes end 10 s
      // from now and the daemon's own 1 s sweep (boot-tracked pending acts) expires it with no tap at all. The sweep
      // only starts when the expiry test approves d-6, so a slow boot cannot expire d-5 before the page shows it. The
      // 10 s keep the expiry clear of the re-reads that the page load and d-6's approval cause. Both are gone before
      // the suite that counts three cards runs. The ledger is only written here, before the daemon opens it: the
      // daemon owns its seq counter afterwards.
      row({
        seq: 4,
        id: "d-4",
        at: nowSecs,
        kind: "ask",
        from: { kind: "session", id: "s-demo-aa11", harness: "claude", strength: "claimed" },
        to: { session_id: "s-demo-bb22", harness: "omp", cwd_basename: "demo" },
        depth: 0,
        body: { scrubbed: "a question whose card must close on the tap alone", sha256: zeros, len: 50 },
        consent: "operator",
      }),
      row({
        seq: 5,
        id: "d-5",
        at: nowSecs - 290,
        kind: "ask",
        from: { kind: "session", id: "s-demo-aa11", harness: "claude", strength: "claimed" },
        to: { session_id: "s-demo-bb22", harness: "omp", cwd_basename: "demo" },
        depth: 0,
        body: { scrubbed: "a question nobody answered in time", sha256: zeros, len: 35 },
        consent: "operator",
      }),
      // DISPSTALE: a send the expiry test approves with an edited text, only to make the daemon build its delivery
      // service (the 1 s sweep that expires pending acts runs inside it; production builds it with the first ask).
      row({
        seq: 6,
        id: "d-6",
        at: nowSecs,
        kind: "send",
        from: { kind: "session", id: "s-demo-cc33", harness: "claude", strength: "claimed" },
        to: { session_id: "s-demo-gg77", harness: "omp", cwd_basename: "demo" },
        depth: 0,
        body: { scrubbed: "starter", sha256: zeros, len: 7 },
        consent: "operator",
      }),
      "",
    ].join("\n"),
    "utf-8",
  );

  proc = spawn(KB_SERVER_BIN, ["--config", cfg], {
    env: {
      ...process.env,
      KB_HOME: tmp,
      KB_SPA_DIST: SPA_DIST,
      RUST_LOG: "warn",
    },
    stdio: "ignore",
  });
  const ok = await waitForDaemon(30_000);
  if (!ok) {
    proc.kill("SIGTERM");
    throw new Error(`dispatch daemon on :${PORT} never came up`);
  }
});

test.afterAll(() => {
  proc?.kill("SIGTERM");
  proc = null;
});

// DISPSTALE - the board must follow the operator's own tap and the daemon's own expiry with no reload. These run FIRST
// (the counting suite below expects d-4, d-5 and d-6 gone from Needs-you).
test.describe.configure({ mode: "serial" });
test.describe("DISPSTALE: the board follows the tap and the expiry", () => {
  test("Approve leaves Needs-you with no reload even when the event stream delivers nothing", async ({ page }) => {
    // `?sse=direct` runs the stream in this tab, where the route below can cut it.
    await page.route("**/api/events*", (r) => r.abort());
    await page.goto(`${BASE}/dispatch?sse=direct`);
    const need = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-4"]');
    await expect(need).toHaveCount(1);
    await need.getByRole("button", { name: /^Approve d-4/ }).click();
    await expect(need).toHaveCount(0, { timeout: 10_000 });
    const act = page.locator('[data-testid="dispatch-act"][data-act-id="d-4"]');
    await expect(act.getByTestId("dispatch-state")).toHaveAttribute("data-state", "queued");
  });

  test("a pending act the daemon expires on its own leaves Needs-you by the event stream, with no reload", async ({ page }) => {
    test.setTimeout(90_000);
    await page.goto(`${BASE}/dispatch`);
    const need = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-5"]');
    await expect(need).toHaveCount(1);
    // The sweep lives in the delivery service, which the daemon builds on first use: approve the starter send.
    const res = await page.request.post(`${BASE}/api/dispatch/d-6/approve`, {
      headers: { Origin: BASE, "X-Kb-Intent": "terminal" },
      data: { text: "starter text" },
    });
    expect(res.status(), await res.text()).toBeLessThan(300);
    // Nobody taps d-5: the daemon's sweep appends pending-expired and only its event can tell this page.
    await expect(need).toHaveCount(0, { timeout: 60_000 });
    const act = page.locator('[data-testid="dispatch-act"][data-act-id="d-5"]');
    await expect(act.getByTestId("dispatch-state")).toHaveAttribute("data-state", "expired");
  });
});

test.describe("dispatch board", () => {
  test("approve a hand-seeded pending act", async ({ page }) => {
    await page.goto(`${BASE}/dispatch`);
    await expect(page.getByTestId("dispatch-board")).toBeVisible();

    // Needs-you lists the act with its FULL scrubbed text and a claimed sender.
    const need = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-1"]');
    await expect(page.getByTestId("dispatch-needs-row")).toHaveCount(3);
    await expect(need.getByTestId("dispatch-needs-text")).toHaveText(PENDING_TEXT);
    // DISP31: the card counts its five minutes down.
    await expect(need.getByTestId("dispatch-needs-left")).toContainText("expires in");
    await expect(need.getByTestId("dispatch-sender")).toContainText("claimed");
    await expect(need.getByTestId("dispatch-sender")).toContainText("s-demo-aa11");
    await expect(need).toContainText("s-demo-bb22");
    // The act is also in the list, pending.
    const act = page.locator('[data-testid="dispatch-act"][data-act-id="d-1"]');
    await expect(act.getByTestId("dispatch-state")).toHaveAttribute("data-state", "pending-operator");

    const before = ledgerLines().length;
    await need.getByRole("button", { name: /Approve d-1/ }).click();

    // The row leaves Needs-you and reads queued, with no reload (SSE re-read).
    await expect(need).toHaveCount(0, { timeout: 10_000 });
    await expect(act.getByTestId("dispatch-state")).toHaveAttribute("data-state", "queued");

    // Exactly one approve row, written by the operator.
    const lines = ledgerLines();
    expect(lines.length).toBe(before + 1);
    const added = JSON.parse(lines[lines.length - 1]);
    expect(added.kind).toBe("approve");
    expect(added.of).toBe("d-1");
    expect(added.from.kind).toBe("operator");
    expect(added.from.strength).toBe("operator");
  });

  test("DISP33: an interrupt card carries the plain STOP warning and an unchanged Approve", async ({ page }) => {
    await page.goto(`${BASE}/dispatch`);
    const need = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-3"]');
    await expect(need).toHaveCount(1);
    await expect(need.getByTestId("dispatch-needs-interrupt")).toContainText("STOP what the target is doing right now");
    await expect(need.getByTestId("dispatch-needs-interrupt")).toContainText("Anything unsaved in that turn is lost");
    await expect(need.getByTestId("dispatch-needs-text")).toHaveText(INTERRUPT_TEXT);
    await expect(need.getByRole("button", { name: "Approve d-3" })).toBeVisible();
    await expect(need.getByRole("button", { name: "Edit d-3" })).toBeVisible();
    // A send card never shows it.
    const send = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-2"]');
    await expect(send.getByTestId("dispatch-needs-interrupt")).toHaveCount(0);
  });

  test("an act whose text is gone cannot be approved as is; Deny clears it", async ({ page }) => {
    await page.goto(`${BASE}/dispatch`);
    const need = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-2"]');
    await expect(need).toHaveCount(1);
    const before = ledgerLines().length;
    await need.getByRole("button", { name: /^Approve d-2/ }).click();
    await expect(need.getByTestId("dispatch-needs-lost")).toBeVisible();
    await expect(need.getByRole("button", { name: /^Approve d-2/ })).toBeDisabled();
    // The refused approve wrote nothing.
    expect(ledgerLines().length).toBe(before);
    await need.getByRole("button", { name: /^Deny d-2/ }).click();
    await expect(need).toHaveCount(0, { timeout: 10_000 });
    expect(ledgerLines().length).toBe(before + 1);
  });

  test("the Terminals page leads to the board when dispatch is on, and the Worklog does for a caller without terminals", async ({ page }) => {
    await page.goto(`${BASE}/terminals`);
    await page.getByTestId("hub-more").click();
    await page.getByTestId("hub-dispatch").click();
    await expect(page).toHaveURL(/\/dispatch$/);

    await page.route("**/api/identity*", async (route) => {
      const res = await route.fetch();
      await route.fulfill({ response: res, json: { ...((await res.json()) as object), terminal_admitted: false } });
    });
    await page.goto(`${BASE}/sessions`);
    await expect(page.getByTestId("sessions-dispatch-link")).toBeVisible();
  });
});

// DISPRULEUI - "Always allow this for..." on a phone. The ledger above cannot seed a permission row (it needs the
// permission hook), so the list and the rules reads are fulfilled with SYNTHETIC fixtures through `page.route`; the
// SPA, the layout and the daemon identity are real. Two cards: an ordinary Bash call (the button is enabled) and one
// whose argument was cut (the button is disabled, with its reason right under it).
test.describe("DISPRULEUI: always allow on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  const permAct = (id: string, args: string) => ({
    seq: Number(id.slice(2)),
    id,
    at: Math.floor(Date.now() / 1000),
    kind: "answer",
    actor: { label: "claimed", kind: "session", id: "s-perm-1", harness: "claude", strength: "claimed" },
    to: { session_id: "s-perm-1", harness: "claude", cwd_basename: "demo" },
    parent: null,
    depth: 0,
    root: id,
    consent: "operator",
    state: "pending-operator",
    unconfirmed: false,
    text: "",
    expires_at: Math.floor(Date.now() / 1000) + 290,
    answers: { tool: "Bash", args_sha: "cafe01", args_scrubbed: args },
  });

  test("the enabled button looks enabled, a tap brings the form into view, and the card says the rule is for later", async ({ page }) => {
    const posts: string[] = [];
    await page.route(
      (u) => u.pathname === "/api/dispatch" || u.pathname === "/api/dispatch/rules",
      async (route) => {
        const req = route.request();
        const path = new URL(req.url()).pathname;
        if (req.method() === "POST" && path === "/api/dispatch/rules") {
          posts.push(path);
          return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: "d-30", expires_at: 9_999_999_999 }) });
        }
        if (req.method() !== "GET") return route.continue();
        const body =
          path === "/api/dispatch"
            ? { items: [permAct("d-21", "ls -la"), permAct("d-22", "echo xxxx...[truncated]")], next_cursor: null }
            : { rules: [] };
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
      },
    );
    await page.route("**/api/dispatch/*/perm-decision*", (r) => {
      posts.push("perm-decision");
      return r.abort();
    });
    await page.goto(`${BASE}/dispatch`);
    const ok = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-21"]');
    const cut = page.locator('[data-testid="dispatch-needs-row"][data-act-id="d-22"]');
    const always = ok.getByTestId("dispatch-perm-always");
    const cutBtn = cut.getByTestId("dispatch-perm-always");
    await expect(always).toBeEnabled();
    await expect(cutBtn).toBeDisabled();
    // The two never look alike: the enabled one has a solid border, the disabled one a dashed one.
    const style = (l: typeof always) => l.evaluate((e) => ({ s: getComputedStyle(e).borderTopStyle, c: getComputedStyle(e).color }));
    const [on, off] = [await style(always), await style(cutBtn)];
    expect(on.s).toBe("solid");
    expect(off.s).toBe("dashed");
    expect(on.c).not.toBe(off.c);
    // The reason sits right under the disabled button and is tied to it.
    const why = cut.getByTestId("dispatch-perm-always-why");
    await expect(cutBtn).toHaveAttribute("aria-describedby", (await why.getAttribute("id")) ?? "none");
    await expect(async () => {
      const box = await boxesOf(cut, { why: '[data-testid="dispatch-perm-always-why"]', button: '[data-testid="dispatch-perm-always"]' });
      expect(box.why.y).toBeGreaterThanOrEqual(box.button.y + box.button.height - 1);
    }).toPass(SETTLE);

    await always.tap();
    const form = page.getByTestId("dispatch-rule-form");
    await expect(form).toBeVisible();
    await expect(page.getByTestId("dispatch-rule-draft-note")).toBeVisible();
    await expect(page.getByTestId("dispatch-rule-scope-kind")).toBeFocused();
    const tabbar = await page.evaluate(() => parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--tabbar-h")) || 0);
    // The whole form can be taller than a phone: its top (the note and the first field) must be on screen, clear
    // of the tab bar.
    await expect(async () => {
      const h = await page.evaluate(() => window.innerHeight);
      for (const id of ["dispatch-rule-draft-note", "dispatch-rule-scope-kind"]) {
        const box = (await page.getByTestId(id).boundingBox())!;
        expect(box.y).toBeGreaterThanOrEqual(0);
        expect(box.y + box.height).toBeLessThanOrEqual(h - tabbar + 1);
      }
    }).toPass({ timeout: 5_000 });

    await page.getByTestId("dispatch-rule-create").tap();
    await expect(form).toHaveCount(0);
    await expect(ok.getByTestId("dispatch-perm-rule-made")).toContainText("future");
    await expect(ok.getByTestId("dispatch-perm-allow")).toBeEnabled();
    await expect(ok.getByTestId("dispatch-perm-deny")).toBeEnabled();
    expect(posts).toEqual(["/api/dispatch/rules"]);
  });
});

// BOARDCOLS - the Columns layout and the `?act=` address. Self-contained: the list read is fulfilled with SYNTHETIC
// acts through `page.route` (the SPA, the layout and the daemon identity are real), so these do not depend on what
// the serial suites above left in the ledger. An approve POST flips the synthetic act to queued, the way the daemon
// would, and the SPA's own re-read moves the card.
test.describe("BOARDCOLS: columns and act address", () => {
  const nowSecs = () => Math.floor(Date.now() / 1000);
  const mk = (seq: number, state: string, over: Record<string, unknown> = {}) => ({
    seq,
    id: `d-${seq}`,
    at: nowSecs() - 600,
    state_at: nowSecs() - 180,
    kind: "send",
    actor: { label: "claimed", kind: "session", id: `s-col-${seq}`, harness: "claude", strength: "claimed" },
    to: { session_id: "s-col-target", harness: "omp", cwd_basename: "demo" },
    parent: null,
    depth: 0,
    root: `d-${seq}`,
    consent: "operator",
    state,
    unconfirmed: false,
    text: "",
    body: { scrubbed: `synthetic text ${seq}`, sha256: "0".repeat(64), len: 16 },
    ...(state === "pending-operator" ? { expires_at: nowSecs() + 280 } : {}),
    ...over,
  });

  async function seed(page: import("@playwright/test").Page) {
    const acts = [mk(41, "pending-operator"), mk(42, "delivered"), mk(43, "replied"), mk(44, "expired")];
    await page.route(
      (u) => u.pathname === "/api/dispatch" || u.pathname === "/api/dispatch/rules",
      (route) => {
        const req = route.request();
        const path = new URL(req.url()).pathname;
        const body = path === "/api/dispatch" ? { items: acts, next_cursor: null } : { rules: [] };
        return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
      },
    );
    await page.route("**/api/dispatch/d-41/approve", (route) => {
      acts[0] = mk(41, "queued", { state_at: nowSecs() });
      return route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ id: "d-41", state: "queued" }) });
    });
  }

  test("toggle to Columns keeps the choice across a reload; Approve moves the card out of Waiting", async ({ page }) => {
    await seed(page);
    await page.goto(`${BASE}/dispatch`);
    await expect(page.getByTestId("dispatch-needs")).toBeVisible();
    await page.getByTestId("dispatch-view-toggle").getByRole("button", { name: "Columns" }).click();
    await expect(page).toHaveURL(/[?&]view=columns/);
    await page.reload();
    await expect(page.getByTestId("dispatch-columns")).toBeVisible();
    const waiting = page.getByTestId("dispatch-col-waiting");
    const need = waiting.locator('[data-testid="dispatch-needs-row"][data-act-id="d-41"]');
    await expect(need).toHaveCount(1);
    await expect(need.getByTestId("dispatch-needs-left")).toContainText("expires in");
    await expect(page.getByTestId("dispatch-col-delivered").getByTestId("dispatch-card-age")).toContainText("for 3 min");
    await expect(page.getByTestId("dispatch-col-closed").getByTestId("dispatch-card")).toHaveCount(1);
    await need.getByRole("button", { name: /^Approve d-41/ }).click();
    await expect(need).toHaveCount(0, { timeout: 10_000 });
    await expect(page.getByTestId("dispatch-col-queued").locator('[data-act-id="d-41"]')).toHaveCount(1);
    // Back to List forgets the choice.
    await page.getByTestId("dispatch-view-toggle").getByRole("button", { name: "List" }).click();
    await expect(page.getByTestId("dispatch-columns")).toHaveCount(0);
    await page.goto(`${BASE}/dispatch`);
    await expect(page.getByTestId("dispatch-columns")).toHaveCount(0);
  });

  test("?act=d-N highlights the act in the list and in the columns", async ({ page }) => {
    await seed(page);
    await page.goto(`${BASE}/dispatch?act=d-42`);
    await expect(page.locator('[data-testid="dispatch-act"][data-act-id="d-42"]')).toHaveAttribute("data-highlight", "true");
    await expect(page.locator('[data-testid="dispatch-act"][data-act-id="d-43"]')).not.toHaveAttribute("data-highlight", "true");
    await page.getByTestId("dispatch-view-toggle").getByRole("button", { name: "Columns" }).click();
    await expect(page).toHaveURL(/act=d-42/);
    await expect(page.locator('[data-testid="dispatch-card"][data-act-id="d-42"]')).toHaveAttribute("data-highlight", "true");
    await page.goto(`${BASE}/dispatch?act=d-999`);
    await expect(page.getByTestId("dispatch-act-missing")).toContainText("d-999");
  });

  test.describe("on a phone", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });
    test("one column behind a segmented switcher with 44 px targets", async ({ page }) => {
      await seed(page);
      await page.goto(`${BASE}/dispatch?view=columns`);
      const tabs = page.getByRole("tablist", { name: "Act state" });
      await expect(tabs).toBeVisible();
      for (const t of await tabs.getByRole("tab").all()) {
        expect((await t.boundingBox())!.height).toBeGreaterThanOrEqual(43.5);
      }
      await expect(page.getByTestId("dispatch-col-waiting")).toBeVisible();
      await expect(page.getByTestId("dispatch-col-closed")).toBeHidden();
      await page.getByTestId("dispatch-tab-closed").tap();
      await expect(page.getByTestId("dispatch-col-closed")).toBeVisible();
      await expect(page.getByTestId("dispatch-col-waiting")).toBeHidden();
    });

    test("?act=d-N opens the column holding the act and highlights it", async ({ page }) => {
      await seed(page);
      await page.goto(`${BASE}/dispatch?view=columns&act=d-44`);
      await expect(page.getByTestId("dispatch-col-closed")).toBeVisible();
      await expect(page.getByTestId("dispatch-col-waiting")).toBeHidden();
      const card = page.getByTestId("dispatch-col-closed").locator('[data-act-id="d-44"]');
      await expect(card).toBeVisible();
      await expect(card).toHaveAttribute("data-highlight", "true");
    });
  });
});
