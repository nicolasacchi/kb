import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID, TERM_ID } from "./fixtures/fake-tap.mjs";
import { tapMoreRow } from "./fixtures/phone-more";

// PHIN3: phone direct typing is on by default. This suite's subject is the composer / REST key
// path (and its pixel goldens), so it starts from the stored opt-out; a later init script that
// seeds the pref on (PHIN0 and friends) still wins because it runs after this one.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => window.localStorage.setItem("kb.term.phoneDirect", "0"));
});

// T18 — phone Drive mode: composer, key bar, choice bar, Claude guards,
// explicit "Fit to phone" and the image upload. CHROMIUM project only (the
// firefox project runs `@selection` titles, the phone projects run
// spa-terminal-phone.spec.ts only); a 390x844 touch context gives the phone
// Sheet. Transport is `fixtures/fake-tap.mjs` with `drive: true` (page.route
// fakes for the Drive endpoints and live-status). Every picture is a
// synthetic magic header plus filler generated here.

test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

type DriveCall = {
  op: string;
  headers: Record<string, string>;
  json: Record<string, unknown> | null;
  bytes: number | null;
  contentType: string;
};
type Stats = {
  drive: DriveCall[];
  replyDrive(op: string, status: number, body?: unknown): void;
  setBlocked(on: boolean, tool?: string, request?: Record<string, unknown>): void;
  prompt: { lines: string[]; token: string } | null;
};

const VIEWER = "ws-e2eviewer01";
/** Longer than the time in which an answer that has just appeared or changed takes no press. */
const SETTLED = 1_000;
const VP = "[data-kb-term-viewport]";
const id = (t: string) => `[data-testid="${t}"]`;

async function openDrive(page: Page, opts: Record<string, unknown> = {}): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 200, seedLines: 200, drive: true, viewer: VIEWER, ...opts })) as Stats;
  await page.goto(`${BASE}/sessions/${SID}`);
  await expect(page.locator('[data-testid="continue-in-terminal"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="continue-in-terminal"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator(id("kb-drive"))).toBeVisible();
  return stats;
}

const ops = (s: Stats): string[] => s.drive.map((c) => c.op);

async function typeAndSend(page: Page, text: string): Promise<void> {
  await page.locator(id("kb-drive-input")).fill(text);
  await page.locator(id("kb-drive-send")).click();
}

/** A tiny synthetic PNG: the 8-byte signature plus filler. */
function png(size: number): Buffer {
  const b = Buffer.alloc(size, 0x5a);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(b, 0);
  return b;
}

test.describe("T18 phone Drive: composer", () => {
  test("Send pastes then enters; a leading / pastes only; every request names the viewer and carries the intent header", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: true });
    await typeAndSend(page, "fix the failing test");
    // FUPHONESEND: Send is ONE request (paste with enter:true), not paste then enter.
    await expect.poll(() => ops(stats)).toEqual(["paste"]);
    await expect(page.locator(id("kb-drive-input"))).toHaveValue("");

    await typeAndSend(page, "/help");
    await expect.poll(() => ops(stats)).toEqual(["paste", "paste"]);
    await expect(page.locator(id("kb-drive-caption"))).toContainText("Pasted, not sent");

    expect(stats.drive[0].json).toEqual({ text: "fix the failing test", enter: true, viewer: VIEWER });
    expect(stats.drive[1].json).toEqual({ text: "/help", viewer: VIEWER });
    for (const c of stats.drive) {
      expect(c.headers["x-kb-intent"]).toBe("terminal");
      expect(c.json?.viewer).toBe(VIEWER);
    }
  });

  test("a multi-line message is refused client-side when the pane did not enable bracketed paste", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: false });
    await typeAndSend(page, "line one\nline two");
    await expect(page.locator(id("kb-drive-caption"))).toContainText("did not enable bracketed paste");
    await page.waitForTimeout(400);
    expect(stats.drive).toHaveLength(0);
    await expect(page.locator(id("kb-drive-input"))).toHaveValue("line one\nline two");
  });

  test("focusing the composer and typing never resizes the pty, and a key-bar tap leaves focus on the textarea", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: true });
    const resizes: string[] = [];
    page.on("request", (r) => {
      if (/\/api\/terms\/[^/]+\/(take-size|resize)$/.test(r.url())) resizes.push(r.url());
    });
    const ta = page.locator(id("kb-drive-input"));
    await ta.click();
    await ta.pressSequentially("hello");
    await page.locator(id("kb-drive-key-Tab")).click();
    expect(await page.evaluate(() => document.activeElement?.getAttribute("data-testid"))).toBe("kb-drive-input");
    await page.waitForTimeout(500);
    expect(resizes).toEqual([]);
    expect(ops(stats)).toEqual(["keys"]);
    expect(stats.drive[0].json).toEqual({ keys: ["Tab"], viewer: VIEWER });
  });
});

test.describe("T18 phone Drive: choice bar", () => {
  test("shows only while the session is blocked; Allow once sends the key of that option; it goes away when the block clears", async ({ page }) => {
    // The live-status poll is 10 s: flipping the fake's row is picked up on the next poll.
    test.setTimeout(90_000);
    // OMPKEYS: the digits are the Claude bar's keys (omp's prompts do not take them).
    const stats = (await installFakeTerminal(page, { total: 200, seedLines: 200, drive: true, viewer: VIEWER, harness: "claude" })) as Stats;
    stats.setBlocked(true, "Bash");
    await page.goto(`${BASE}/sessions/${SID}`);
    await page.locator('[data-testid="continue-in-terminal"]').click();
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });

    const bar = page.locator(id("kb-drive-choicebar"));
    await expect(bar).toBeVisible({ timeout: 20_000 });
    await expect(page.locator(id("kb-drive-choice-caption"))).toContainText("Claude wants to run a command");
    await expect(page.locator(id("kb-drive-choice-1"))).toHaveText("Allow once");
    // An answer that has only just appeared takes no press.
    await page.waitForTimeout(SETTLED);
    // The same two answers as everywhere, each with its place; no y and n beside them.
    await expect(page.locator(".kb-perm__answer")).toHaveText(["Allow once", "Deny"]);
    await page.locator(id("kb-drive-choice-1")).click();
    await expect.poll(() => ops(stats)).toEqual(["keys"]);
    // The prompt it is for goes with it; the daemon looks for it on the screen before it writes the key.
    expect(stats.drive[0].json).toEqual({ keys: ["1"], viewer: VIEWER, prompt: stats.prompt!.token });

    stats.setBlocked(false);
    await expect(bar).toBeHidden({ timeout: 30_000 });
  });

  test("omp: Enter says which option it takes, as the screen marks it; when that moved nothing is sent and the bar says so", async ({ page }) => {
    const request = { kind: "permission", tool: "bash", summary: "cargo test" };
    const stats = (await installFakeTerminal(page, {
      total: 200,
      seedLines: 200,
      drive: true,
      viewer: VIEWER,
    })) as Stats;
    const marking = (label: string) => ({
      lines: [" Bash: cargo test", ...["Approve", "Approve bash for this session", "Deny"].map((o) => `${o === label ? " \u276f" : "  "} ${o}`)],
      token: `e2e ${label}`,
    });
    stats.prompt = marking("Approve");
    stats.setBlocked(true, "bash", request);
    await page.goto(`${BASE}/terminals/${TERM_ID}`);
    await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
    const enter = page.locator(id("kb-drive-choice-Enter"));
    await expect(enter).toHaveText("Allow once", { timeout: 20_000 });
    // No key that trusts the selection to be where the prompt put it.
    await expect(page.locator(`${id("kb-drive-choice-approve")}, ${id("kb-drive-choice-session")}`)).toHaveCount(0);
    // The prompt is read twice, and the bar has stood still for a while: the next read is the refusal's.
    await page.waitForTimeout(1_500 + SETTLED);
    stats.replyDrive("keys", 409, { type: "urn:kb:errors:term-prompt-changed", title: "Conflict", detail: "the question changed" });
    stats.prompt = marking("Approve bash for this session");
    await enter.click();
    await expect(page.locator('[data-kb-toast="err"]')).toContainText("The question changed. Nothing was sent. Check it and answer again.");
    await expect(enter).toHaveText("Approve bash for this session");
    // It is another answer: it does not take the place of Allow once.
    await expect(enter).toHaveAttribute("data-place", "other");
    await page.waitForTimeout(SETTLED);
    await enter.click();
    await expect.poll(() => stats.drive.map((c) => c.json)).toEqual(["Approve", "Approve bash for this session"].map((o) => ({ keys: ["Enter"], prompt: `e2e ${o}`, viewer: VIEWER })));
  });

  test("Enter on a blocked row is refused 409 and the reason shows as the caption", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: true });
    stats.replyDrive("enter", 409, {
      type: "urn:kb:errors:term-blocked",
      title: "Conflict",
      status: 409,
      detail: "the bound session is blocked",
    });
    await page.locator(id("kb-drive-key-Enter")).click();
    await expect(page.locator(id("kb-drive-caption"))).toHaveText("Enter not sent: the bound session is blocked");
    expect(ops(stats)).toEqual(["enter"]);
  });
});

test.describe("T18 phone Drive: Claude guards", () => {
  test("Left and a typed /bg each open the confirm; Cancel sends nothing", async ({ page }) => {
    const stats = await openDrive(page, { harness: "claude", bracketPaste: true });

    await page.locator(id("kb-drive-key-Left")).click();
    await expect(page.locator(".confirm__go")).toBeVisible();
    await expect(page.locator(".confirm__title")).toHaveText("Move this conversation to Claude's background?");
    await page.locator(".confirm__cancel").click();
    await expect(page.locator(".confirm__go")).toBeHidden();

    await typeAndSend(page, "/bg");
    await expect(page.locator(".confirm__go")).toBeVisible();
    await page.locator(".confirm__cancel").click();
    await expect(page.locator(".confirm__go")).toBeHidden();

    await page.waitForTimeout(400);
    expect(stats.drive).toHaveLength(0);
    // Declined text stays in the composer.
    await expect(page.locator(id("kb-drive-input"))).toHaveValue("/bg");

    // Confirming Left sends it.
    await page.locator(id("kb-drive-key-Left")).click();
    await page.locator(".confirm__go").click();
    await expect.poll(() => ops(stats)).toEqual(["keys"]);
    expect(stats.drive[0].json).toEqual({ keys: ["Left"], viewer: VIEWER });
  });
});

test.describe("TERMLEFT: Left asks only when needed", () => {
  test("text pasted without Enter lets Left through with no dialog", async ({ page }) => {
    const stats = await openDrive(page, { harness: "claude", bracketPaste: true });
    // A leading / pastes only: the line may now hold text.
    await typeAndSend(page, "/help");
    await expect.poll(() => ops(stats)).toEqual(["paste"]);
    await page.locator(id("kb-drive-key-Left")).click();
    await expect.poll(() => ops(stats)).toEqual(["paste", "keys"]);
    expect(stats.drive[1].json).toEqual({ keys: ["Left"], viewer: VIEWER });
    await expect(page.locator(".confirm__go")).toBeHidden();
  });

  test("a fresh page asks with the do-not-ask box; ticking it stops the asking", async ({ page }) => {
    const stats = await openDrive(page, { harness: "claude", bracketPaste: true });
    await page.locator(id("kb-drive-key-Left")).click();
    await expect(page.locator(".confirm__go")).toBeVisible();
    await expect(page.locator(id("kb-drive-left-noask"))).toBeVisible();
    await page.locator(id("kb-drive-left-noask")).check();
    await page.locator(".confirm__go").click();
    await expect.poll(() => ops(stats)).toEqual(["keys"]);

    await page.locator(id("kb-drive-key-Left")).click();
    await expect.poll(() => ops(stats)).toEqual(["keys", "keys"]);
    await expect(page.locator(".confirm__go")).toBeHidden();
  });
});

test.describe("T18 phone Drive: Fit to phone", () => {
  test("sends exactly one take-size, for the grid that fills the visible Watch area: under one cell is left on each axis", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: true });
    // The view the grid is planned for, and one cell as the screen on show renders it (the phone keeps its own font).
    const view = await page.evaluate(() => {
      const vp = document.querySelector("[data-kb-term-viewport]") as HTMLElement;
      const wrap = vp.parentElement as HTMLElement;
      const watch = wrap.parentElement as HTMLElement;
      const box = (document.querySelector(".xterm-screen") as HTMLElement).getBoundingClientRect();
      return {
        width: wrap.clientWidth,
        height: watch.clientHeight,
        cellW: box.width / Number(vp.getAttribute("data-kb-term-cols")),
        cellH: box.height / Number(vp.getAttribute("data-kb-term-rows")),
      };
    });
    // PHUI-TERM: "Fit to phone" is a row of the More sheet (the dock has no head row any more).
    await tapMoreRow(page, "fit");
    await expect.poll(() => ops(stats)).toEqual(["take-size"]);
    const asked = stats.drive[0].json as { cols: number; rows: number; viewer: string };
    expect(asked.viewer).toBe(VIEWER);
    // The whole grid is inside the view and one more cell would not be. A cell read back from the screen is
    // off by up to half a CSS px over the grid, hence the 1 px of tolerance on a whole axis.
    const left = { w: view.width - asked.cols * view.cellW, h: view.height - asked.rows * view.cellH };
    const note = JSON.stringify({ asked, view, left });
    expect(left.w, note).toBeGreaterThanOrEqual(-1);
    expect(left.w, note).toBeLessThan(view.cellW + 1);
    expect(left.h, note).toBeGreaterThanOrEqual(-1);
    expect(left.h, note).toBeLessThan(view.cellH + 1);
    await page.waitForTimeout(400);
    expect(ops(stats)).toEqual(["take-size"]);
  });
});

test.describe("T18 phone Drive: files", () => {
  test("a picture uploads once, its PATH is written with a space (never entered) and a chip names it", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: true });
    await page.setInputFiles(id("kb-drive-file"), { name: "p.png", mimeType: "image/png", buffer: png(72) });
    await expect.poll(() => ops(stats)).toEqual(["files", "paste"]);
    expect(stats.drive[0].bytes).toBe(72);
    expect(stats.drive[0].contentType).toBe("image/png");
    expect(stats.drive[0].headers["x-kb-intent"]).toBe("terminal");
    expect(String(stats.drive[1].json?.text)).toBe("/run/kb-term/s/synthetic/up/p.png ");
    await expect(page.locator(id("kb-drive-chip"))).toHaveText("p.png");
    await page.waitForTimeout(400);
    expect(ops(stats)).toEqual(["files", "paste"]);
  });

  test("a file over 32 MiB is refused client-side: no request", async ({ page }) => {
    const stats = await openDrive(page, { bracketPaste: true });
    await page.setInputFiles(id("kb-drive-file"), { name: "big.png", mimeType: "image/png", buffer: png(32 * 1024 * 1024 + 1) });
    await page.waitForTimeout(600);
    expect(stats.drive).toHaveLength(0);
    await expect(page.locator(id("kb-drive-chip"))).toHaveCount(0);
  });
});

test.describe("T18 phone Drive: terminal disabled", () => {
  test("the upload route is a bodiless 404 on a daemon with the terminal tier off", async ({ request }) => {
    const resp = await request.post(`${BASE}/api/terms/${TERM_ID}/upload`, {
      headers: { Origin: BASE, "X-Kb-Intent": "terminal", "Content-Type": "image/png" },
      data: png(72),
    });
    expect(resp.status()).toBe(404);
    expect(await resp.text()).toBe("");
  });
});
