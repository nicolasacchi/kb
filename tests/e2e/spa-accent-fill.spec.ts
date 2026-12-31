import { test, expect } from "./test";
import { PORT } from "./helpers";

// OL P6 — the solid accent fill (`--accent-fill`, behind the side panel's
// count badges and every other AA-repaired fill) must paint. The values are
// logged so a failure names the computed state it saw.
const BASE = `http://127.0.0.1:${PORT}`;

// The filled badge is only drawn for open comments, which this page may not
// have: measure one of its own beside a tab's icon.
async function addBadge(page: import("@playwright/test").Page): Promise<void> {
  await expect(page.locator(".kb-pinsp__icons .kb-panel__tab-icon").first()).toBeVisible();
  await page.evaluate(() => {
    const el = document.createElement("span");
    el.id = "badge-probe";
    el.className = "kb-panel__badge";
    el.textContent = "3";
    document.querySelector(".kb-pinsp__icons .kb-panel__tab-icon")!.appendChild(el);
  });
}

for (const theme of ["dark", "light"] as const) {
  test(`the tab count badge has a solid fill (${theme})`, async ({ page }) => {
    await page.addInitScript((t) => {
      localStorage.setItem("kb:prefs", JSON.stringify({ theme: t }));
    }, theme);
    await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
    await expect(page.locator("iframe").first()).toBeVisible();
    await addBadge(page);
    const seen = await page.evaluate(() => {
      const root = getComputedStyle(document.documentElement);
      const b = getComputedStyle(document.querySelector("#badge-probe")!);
      return {
        accentFill: root.getPropertyValue("--accent-fill"),
        accent: root.getPropertyValue("--accent"),
        colorScheme: root.colorScheme,
        dataTheme: document.documentElement.getAttribute("data-theme"),
        kbcTheme: document.documentElement.getAttribute("data-kbc-theme"),
        badgeBg: b.backgroundColor,
        badgeBgImage: b.backgroundImage,
        badgeColor: b.color,
      };
    });
    console.log(`accent-fill ${theme}: ${JSON.stringify(seen)}`);
    expect(seen.badgeBg, JSON.stringify(seen)).not.toBe("rgba(0, 0, 0, 0)");
    expect(seen.badgeBg, JSON.stringify(seen)).not.toBe("transparent");

    // Every other role that used to be written as `light-dark()` in a custom
    // property, and the mobile reader-tools count (`.kb-ctxbar__cnt`, which
    // only renders with open comments) probed through a throwaway element.
    const probes = await page.evaluate(() => {
      const out: Record<string, string> = {};
      const probe = (name: string, css: string, cls = "") => {
        const el = document.createElement("div");
        el.className = cls;
        el.style.cssText = css;
        document.body.appendChild(el);
        out[name] = getComputedStyle(el).backgroundColor;
        el.remove();
      };
      for (const t of ["accent-fill", "paper", "paper-ink", "paper-rule", "card-bg-end", "card-ring", "term-bg"]) {
        probe(`--${t}`, `background-color: var(--${t})`);
      }
      probe(".kb-ctxbar__cnt", "", "kb-ctxbar__cnt");
      probe(".kb-hints__chip", "", "kb-hints__chip");
      return out;
    });
    console.log(`probes ${theme}: ${JSON.stringify(probes)}`);
    for (const [name, bg] of Object.entries(probes)) {
      expect(bg, `${name} (${theme}): ${JSON.stringify(probes)}`).not.toBe("rgba(0, 0, 0, 0)");
    }
  });
}

// The converted roles, probed through throwaway elements.
async function probeRoles(page: import("@playwright/test").Page) {
  return page.evaluate(() => {
    const out: Record<string, string> = {};
    for (const t of ["accent-fill", "paper", "paper-ink", "paper-rule", "card-bg-end", "card-ring", "term-bg"]) {
      const el = document.createElement("div");
      el.style.backgroundColor = `var(--${t})`;
      document.body.appendChild(el);
      out[`--${t}`] = getComputedStyle(el).backgroundColor;
      el.remove();
    }
    const b = document.querySelector("#badge-probe");
    out.badge = b ? getComputedStyle(b).backgroundColor : "missing";
    out.dataTheme = document.documentElement.getAttribute("data-theme") ?? "";
    out.kbcTheme = document.documentElement.getAttribute("data-kbc-theme") ?? "";
    return out;
  });
}

async function openReader(
  page: import("@playwright/test").Page,
  prefs: Record<string, string>,
  scheme: "light" | "dark",
) {
  await page.emulateMedia({ colorScheme: scheme });
  await page.addInitScript((p) => {
    localStorage.setItem("kb:prefs", JSON.stringify(p));
  }, prefs);
  await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
  await addBadge(page);
  return probeRoles(page);
}

test("theme system on a light OS resolves the LIGHT roles", async ({ page, browser }) => {
  const sys = await openReader(page, { theme: "system" }, "light");
  const ctx = await browser.newContext();
  const lightPage = await ctx.newPage();
  const light = await openReader(lightPage, { theme: "light" }, "light");
  await ctx.close();
  console.log(`system+light OS: ${JSON.stringify(sys)}`);
  console.log(`explicit light: ${JSON.stringify(light)}`);
  expect(sys.dataTheme).toBe("system");
  expect(sys.kbcTheme).toBe("kb-classic-light");
  for (const k of Object.keys(light)) {
    if (k === "dataTheme") continue;
    expect(sys[k], `${k}: ${JSON.stringify(sys)}`).toBe(light[k]);
  }
});

test("a non-kb-classic light family still paints the fills", async ({ page }) => {
  const seen = await openReader(page, { theme: "light", themeFamily: "flexoki" }, "light");
  console.log(`flexoki-light: ${JSON.stringify(seen)}`);
  expect(seen.kbcTheme).toBe("flexoki-light");
  for (const [k, v] of Object.entries(seen)) {
    if (k === "dataTheme" || k === "kbcTheme") continue;
    expect(v, `${k}: ${JSON.stringify(seen)}`).not.toBe("rgba(0, 0, 0, 0)");
    expect(v, `${k}: ${JSON.stringify(seen)}`).not.toBe("missing");
  }
});

// THEMES - the colours of an imported theme are not in the stylesheet: they are loaded once, and the next start has
// them from this browser, here with the file refused as it would be offline.
test("a theme that is loaded when chosen paints the page, and the next start needs no request for it", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("kb:prefs", JSON.stringify({ theme: "dark", themeFamily: "dracula" }));
  });
  const html = page.locator("html");
  await page.goto(`${BASE}/a/canon/kitchen-sink.html`);
  await expect(html).toHaveAttribute("data-kbc-theme", "dracula-dark");
  await expect(page.locator("body")).toHaveCSS("background-color", "rgb(40, 42, 54)");

  let asked = 0;
  await page.route(/\/assets\/dracula[^/]*\.js/, (route) => {
    asked += 1;
    return route.abort();
  });
  await page.reload();
  await expect(html).toHaveAttribute("data-kbc-theme", "dracula-dark");
  await expect(page.locator("body")).toHaveCSS("background-color", "rgb(40, 42, 54)");
  expect(asked).toBe(0);
});
