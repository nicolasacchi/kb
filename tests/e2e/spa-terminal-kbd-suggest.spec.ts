import { test, expect, devices, type Page } from "@playwright/test";
import { BASE } from "./helpers";
import { installFakeTerminal, SID } from "./fixtures/fake-tap.mjs";

// KBDSUGG - Settings > Terminal "Keyboard suggestions: Off" turns the phone's hidden direct-typing
// proxy into a nameless type=password input on Android (Gboard shows no suggestion strip for it).
// Desktop Chromium cannot show the Gboard strip; this spec pins the element swap and that typed
// bytes, Backspace and Enter still reach the terminal through it. Like the other phone specs that
// are not matched by PHONE_SPEC, it runs in the default `chromium` project with a Pixel 7 identity
// (Android user agent, coarse touch) from test.use.

const { defaultBrowserType: _ignored, ...pixel7 } = devices["Pixel 7"];
void _ignored;
test.use({ ...pixel7, hasTouch: true });

type Stats = { inputs: string[] };

const PREF = "kb.term.phoneSuggest";
const VP = "[data-kb-term-viewport]";
const PROXY = "[data-kb-term-input]";

const typed = (stats: Stats): string =>
  stats.inputs
    .map((f) => JSON.parse(f) as { t: string; data?: string })
    .filter((m) => m.t === "input")
    .map((m) => m.data ?? "")
    .join("");

async function openPhone(page: Page): Promise<Stats> {
  const stats = (await installFakeTerminal(page, { total: 500, seedLines: 500, drive: true, viewer: "ws-e2eviewer01" })) as Stats;
  await page.goto(`${BASE}/sessions/${SID}`);
  await page.locator('[data-testid="session-sec-terminal"] > summary').click();
  await expect(page.locator('[data-testid="kb-terminal-slot"]')).toBeVisible({ timeout: 15_000 });
  await page.locator('[data-testid="kb-term-open"]').click();
  await expect(page.locator(VP)).toBeVisible({ timeout: 15_000 });
  await expect(page.locator(VP)).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  return stats;
}

async function tapGrid(page: Page): Promise<void> {
  const vis = (await page.locator(".kb-term-phone__watch").boundingBox())!;
  await page.touchscreen.tap(vis.x + 60, vis.y + 60);
}

test.describe("KBDSUGG keyboard suggestions Off @phone", () => {
  test("Off: the proxy is a focused password input and typed bytes, Backspace and Enter arrive", async ({ page }) => {
    await page.addInitScript((k) => window.localStorage.setItem(k, "off"), PREF);
    const stats = await openPhone(page);
    await tapGrid(page);
    const proxy = page.locator(PROXY);
    await expect(proxy).toBeFocused();
    await expect(proxy).toHaveJSProperty("tagName", "INPUT");
    await expect(proxy).toHaveAttribute("type", "password");
    await expect(proxy).not.toHaveAttribute("name", /.*/);
    await page.keyboard.insertText("x");
    await expect.poll(() => typed(stats)).toBe("x");
    // the typed text never stays in the field
    await expect(proxy).toHaveValue("");
    await page.keyboard.press("Backspace");
    await expect.poll(() => typed(stats)).toBe("x\x7f");
    await page.keyboard.press("Enter");
    await expect.poll(() => typed(stats)).toBe("x\x7f\r");
  });

  test("default (no stored choice): the proxy stays a textarea", async ({ page }) => {
    await openPhone(page);
    await expect(page.locator(PROXY)).toHaveJSProperty("tagName", "TEXTAREA");
  });
});
