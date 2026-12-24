import { test, expect, type Page } from "@playwright/test";
import { spawn, execFileSync, type ChildProcess } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { request } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { e2ePort } from "./helpers";

// GSPA2 - the drops on the Guests board, end to end. A daemon of its own (port 4744) with `[guest] drops = true`, a
// REAL key minted by `kb guest issue --drop` (the config and KB_HOME are the daemon's), and a REAL drop filed through
// `/g/v1/drops` on the guest Host. The page, the daemon's read of the drop and the promote are all real: the drop
// appears in Waiting, is opened, promoted into the corpus and its link leads to the document. A second test is the
// phone: every control 44 px, nothing scrolls sideways.
//
// A daemon of its own, not the shared one, and not the board spec's (4743): a second daemon on that port would fight
// it. Named `zzz-` like the other specs that add state the rest never expect.

const REPO_ROOT = resolve(__dirname, "..", "..");
const KB_SERVER_BIN = resolve(REPO_ROOT, "target", "fast", "kb-server");
const KB_BIN = resolve(REPO_ROOT, "target", "fast", "kb");
const SPA_DIST = resolve(REPO_ROOT, "web", "dist");
const PORT = e2ePort(4744);
const BASE = `http://127.0.0.1:${PORT}`;
const DAEMON = "guests-drops-e2e";
const GUEST_HOST = "guest.example.com";

let proc: ChildProcess | null = null;
let token = "";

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

/** A call to the guest surface: the Host header picks the surface, so it goes through node's http, not fetch. */
function guestCall(method: string, path: string, body: string): Promise<{ status: number; text: string }> {
  return new Promise((resolveCall, reject) => {
    const req = request(
      {
        host: "127.0.0.1",
        port: PORT,
        method,
        path,
        headers: { Host: GUEST_HOST, Authorization: `Bearer ${token}`, "Content-Type": "text/markdown", "Content-Length": Buffer.byteLength(body) },
      },
      (res) => {
        let text = "";
        res.on("data", (c) => (text += c));
        res.on("end", () => resolveCall({ status: res.statusCode ?? 0, text }));
      },
    );
    req.on("error", reject);
    req.write(body);
    req.end();
  });
}

test.beforeAll(async () => {
  const tmp = mkdtempSync(join(tmpdir(), "kb-guests-drops-e2e-"));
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

[guest]
enabled = true
hostname = "${GUEST_HOST}"
corpora = ["demo"]
acknowledge_capture_corpora = ["demo"]
drops = true

[kb.demo]
path = "${source}"
`,
    "utf-8",
  );
  mkdirSync(join(tmp, "state", DAEMON), { recursive: true });
  mkdirSync(join(tmp, "config"), { recursive: true });
  mkdirSync(join(tmp, "cache"), { recursive: true });
  const env = { ...process.env, KB_HOME: tmp, KB_SPA_DIST: SPA_DIST, RUST_LOG: "warn" };
  // The key is minted BEFORE the daemon starts: the daemon re-lists the token directory, so it sees it either way.
  const issued = JSON.parse(
    execFileSync(KB_BIN, ["--config", cfg, "guest", "issue", "--label", "e2e", "--kb", "demo", "--drop", "--json"], { env }).toString("utf-8"),
  ) as { token: string };
  token = issued.token;
  proc = spawn(KB_SERVER_BIN, ["--config", cfg], { env, stdio: "ignore" });
  const ok = await waitForDaemon(30_000);
  if (!ok) {
    proc.kill("SIGTERM");
    throw new Error(`guests drops daemon on :${PORT} never came up`);
  }
});

test.afterAll(() => {
  proc?.kill("SIGTERM");
  proc = null;
});

async function file(title: string, body: string): Promise<void> {
  const r = await guestCall("POST", `/g/v1/drops?title=${encodeURIComponent(title)}`, body);
  expect(r.status, r.text).toBeLessThan(300);
}

async function waitingRow(page: Page, title: string) {
  await page.goto(`${BASE}/guests`);
  const row = page.getByTestId("guests-drop").filter({ hasText: title });
  await expect(row).toBeVisible({ timeout: 20_000 });
  return row;
}

test("a filed drop is read on the board, promoted into the corpus, and its link opens the document", async ({ page }) => {
  const title = "e2e drop one";
  await file(title, "# Hello from a guest\n\nThe body of the drop.\n");
  const row = await waitingRow(page, title);
  await expect(page.getByRole("heading", { name: /Waiting for you \(\d+\)/ })).toBeVisible();
  await row.getByTestId("guests-drop-head").click();
  await expect(page).toHaveURL(/[?&]drop=d-[0-9a-f]{8}/);
  await expect(page.getByTestId("guests-drop-source")).toContainText("The body of the drop.");
  const promote = page.getByTestId("guests-promote");
  // No corpus is preselected, so Promote cannot be sent yet.
  await expect(page.getByTestId("guests-promote-target")).toHaveValue("");
  await expect(promote).toBeDisabled();
  await page.getByTestId("guests-promote-target").selectOption("demo");
  await expect(promote).toBeEnabled();
  await promote.click();
  await page.locator(".confirm__go").click();
  const link = page.getByTestId("guests-drop-done").getByRole("link").first();
  await expect(link).toBeVisible({ timeout: 20_000 });
  await link.click();
  await expect(page).toHaveURL(/\/a\/demo\//);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("an open drop has every control at least 44 px and nothing scrolls sideways", async ({ page }) => {
    const title = "e2e drop phone";
    await file(title, "# Phone\n\nline\n");
    const row = await waitingRow(page, title);
    await row.getByTestId("guests-drop-head").click();
    await expect(page.getByTestId("guests-drop-source")).toBeVisible();
    // A checkbox is pressed through its label, so the label is what must be tall.
    const heights = await page
      .locator('.kb-guests button, .kb-guests select, .kb-guests input:not([type="checkbox"]), .kb-guests label, .kb-guests a')
      .evaluateAll((els) => els.map((e) => ({ name: (e.textContent ?? "").trim().slice(0, 24) || e.tagName, h: e.getBoundingClientRect().height })));
    expect(heights.length).toBeGreaterThan(5);
    for (const t of heights) expect(t.h, t.name).toBeGreaterThanOrEqual(43.5);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(overflow).toBeLessThanOrEqual(1);
  });
});
