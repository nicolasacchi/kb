import { test, expect } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { e2ePort } from "./helpers";

// DISP24 - the control surfaces of the Dispatch board end to end. A daemon of its own (port 4741) with
// `[dispatch]` and `[terminal]` both on and a hand-seeded SYNTHETIC ledger: a pending send to one session and a
// two-act chain. A live beat makes the target session known to the daemon, so its session page (the same banner
// the terminal view mounts) and the Worklog Now band both render. The spec toggles Hands-off from the banner and
// counts the policy rows the ledger gained, then stops the chain from the board through its confirm dialog.
//
// A daemon of its own, not the shared one: the shared daemon runs with both tiers off. Named `zzz-` like the
// other specs that add state the rest never expect.

const REPO_ROOT = resolve(__dirname, "..", "..");
const KB_SERVER_BIN = resolve(REPO_ROOT, "target", "fast", "kb-server");
const SPA_DIST = resolve(REPO_ROOT, "web", "dist");
const PORT = e2ePort(4741);
const BASE = `http://127.0.0.1:${PORT}`;
const DAEMON = "dispatch-control-e2e";
const TARGET = "s-demo-bb22";
const ROOT_TEXT = "please run the migration for the demo project, then report the row count";

let proc: ChildProcess | null = null;
let ledgerPath = "";

function row(o: Record<string, unknown>): string {
  return JSON.stringify(o);
}

function ledgerRows(): { kind: string; of?: string }[] {
  return readFileSync(ledgerPath, "utf-8")
    .split("\n")
    .filter((l) => l.trim() !== "")
    .map((l) => JSON.parse(l));
}

const count = (kind: string) => ledgerRows().filter((r) => r.kind === kind).length;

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
  const tmp = mkdtempSync(join(tmpdir(), "kb-dispatch-control-e2e-"));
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
  const dispatchDir = join(tmp, "state", DAEMON, "dispatch");
  mkdirSync(dispatchDir, { recursive: true });
  mkdirSync(join(tmp, "config"), { recursive: true });
  mkdirSync(join(tmp, "cache"), { recursive: true });
  ledgerPath = join(dispatchDir, "ledger.jsonl");
  const zeros = "0".repeat(64);
  const body = (t: string) => ({ scrubbed: t, sha256: zeros, len: t.length });
  writeFileSync(
    ledgerPath,
    [
      row({
        seq: 1,
        id: "d-1",
        at: 1_700_000_000,
        kind: "send",
        from: { kind: "session", id: "s-demo-aa11", harness: "claude", strength: "claimed" },
        to: { session_id: TARGET, harness: "omp", cwd_basename: "demo" },
        depth: 0,
        body: body(ROOT_TEXT),
        consent: "operator",
      }),
      row({
        seq: 2,
        id: "d-2",
        at: 1_700_000_001,
        kind: "send",
        from: { kind: "session", id: TARGET, harness: "omp", strength: "claimed" },
        to: { session_id: "s-demo-cc33", harness: "claude", cwd_basename: "demo" },
        parent: "d-1",
        root: "d-1",
        depth: 1,
        body: body("forward the row count to the reviewer"),
        consent: "operator",
      }),
      "",
    ].join("\n"),
    "utf-8",
  );

  proc = spawn(KB_SERVER_BIN, ["--config", cfg], {
    env: { ...process.env, KB_HOME: tmp, KB_SPA_DIST: SPA_DIST, RUST_LOG: "warn" },
    stdio: "ignore",
  });
  const ok = await waitForDaemon(30_000);
  if (!ok) {
    proc.kill("SIGTERM");
    throw new Error(`dispatch daemon on :${PORT} never came up`);
  }
  // The target session is known to the daemon (a live beat), so its page and the Now band render.
  const r = await fetch(`${BASE}/api/sessions/beat`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      v: 1,
      session_id: TARGET,
      harness: "omp",
      event: "start",
      at: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      cwd: "/work/demo",
    }),
  });
  if (r.status !== 200) throw new Error(`beat answered ${r.status}`);
});

test.afterAll(() => {
  proc?.kill("SIGTERM");
  proc = null;
});

test.describe("dispatch control", () => {
  test("the banner on the session page toggles Hands-off, one policy row each", async ({ page }) => {
    await page.goto(`${BASE}/sessions/${TARGET}`);
    const banner = page.getByTestId("control-banner");
    await expect(banner).toBeVisible();
    // Only the act addressed to THIS session, as the daemon's own text; the child act targets another session.
    const lines = banner.getByTestId("control-act");
    await expect(lines).toHaveCount(1);
    await expect(lines.first()).toHaveAttribute("data-act-id", "d-1");
    await expect(lines.first()).toContainText("s-demo-aa11");
    await expect(banner.getByTestId("control-more")).toHaveCount(0);

    const before = count("policy");
    await banner.getByRole("button", { name: "Hands-off", exact: true }).click();
    await expect(page.getByTestId("control-handsoff")).toContainText("Hands-off: agents cannot send to this session");
    expect(count("policy")).toBe(before + 1);

    await page.getByRole("button", { name: "Allow again" }).click();
    await expect(page.getByTestId("control-handsoff")).toHaveCount(0);
    await expect(banner.getByRole("button", { name: "Hands-off", exact: true })).toBeVisible();
    expect(count("policy")).toBe(before + 2);
  });

  test("the Now band marks the controlled session and links to the filtered board", async ({ page }) => {
    await page.goto(`${BASE}/sessions`);
    const chip = page.locator(`[data-testid="nowf-controlled"][href="/dispatch?session=${TARGET}"]`);
    await expect(chip).toBeVisible();
    await chip.click();
    await expect(page).toHaveURL(new RegExp(`/dispatch\\?session=${TARGET}$`));
    await expect(page.getByTestId("dispatch-filter")).toContainText(`Session ${TARGET}`);
    // The chain this session is part of is listed (it is the sender of d-2 and the target of d-1).
    await expect(page.locator('[data-testid="dispatch-act"][data-act-id="d-2"]')).toBeVisible();
  });

  test("the board filters to one chain and Stop chain cancels the undelivered acts after the confirm", async ({ page }) => {
    await page.goto(`${BASE}/dispatch?root=d-1`);
    await expect(page.getByTestId("dispatch-filter")).toContainText("Chain d-1");
    const chain = page.locator('[data-testid="dispatch-chain"][data-root="d-1"]');
    await expect(chain.getByTestId("dispatch-chain-stats")).toHaveText("1 child · 2 open · depth 1");

    const stopsBefore = count("stop");
    await chain.getByRole("button", { name: "Stop chain d-1" }).click();
    const dialog = page.locator("dialog.confirm");
    await expect(dialog).toContainText("2 undelivered acts");
    await expect(dialog).toContainText("running terminals are NOT killed");
    // Nothing moved before the confirm.
    expect(count("stop")).toBe(stopsBefore);
    await dialog.locator(".confirm__go").click();

    // The rows read their new state from the refetch; one stop row per undelivered act.
    for (const id of ["d-1", "d-2"]) {
      await expect(
        page.locator(`[data-testid="dispatch-act"][data-act-id="${id}"]`).getByTestId("dispatch-state"),
      ).toHaveAttribute("data-state", "cancelled", { timeout: 10_000 });
    }
    expect(count("stop")).toBe(stopsBefore + 2);
    await expect(chain.getByRole("button", { name: /Stop chain/ })).toHaveCount(0);

    await page.getByRole("button", { name: "Clear filter" }).click();
    await expect(page).toHaveURL(`${BASE}/dispatch`);
    await expect(page.getByTestId("dispatch-filter")).toHaveCount(0);
  });
});
