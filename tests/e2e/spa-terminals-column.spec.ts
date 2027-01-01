import { test, expect, type Page } from "./test";
import { BASE } from "./helpers";
import { installFakeTerminal, TERM_ID } from "./fixtures/fake-tap.mjs";
import { awaitFitSettled } from "./fixtures/term-fit";

// The left column of terminals, in a real browser: what fits at which width with kb's own fonts and words, and the
// edge that is dragged. The widths are the ones of `web/src/terminal/hub/columnLevels.ts`, each step also at the
// narrowest width it is still shown at (8 px under the one where it comes). CHROMIUM desktop only, over the fake tap.

type Stats = { drive: { op: string; json: { cols: number; rows: number } }[] };
const takes = (stats: Stats): number => stats.drive.filter((c) => c.op === "take-size").length;

const COLUMN_KEY = "kb-term-column-px";
const FRAME = '[data-testid="hub-frame"]';
const EDGE = '[data-testid="hub-column-edge"]';
const LONG = "A project with a very long name indeed";

/** The width and the step it is shown with. */
const WIDTHS: readonly (readonly [number, number])[] = [
  [84, 1],
  [104, 2],
  [112, 2],
  [132, 3],
  [140, 3],
  [160, 4],
  [168, 4],
  [176, 4],
  [204, 5],
  [212, 5],
  [228, 6],
  [236, 6],
  [252, 6],
  [420, 6],
];

const MIN = 60;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
/** The states with their longest ages, two groups' names too long for any width, and names whose words are wide. */
const TERMS: readonly { id: string; label: string; cwd: string; state?: string; blocked?: boolean; dead?: boolean; age: number; group?: string }[] = [
  { id: TERM_ID, label: "Migration of the commander", cwd: "/synthetic/alpha", state: "working", age: 58 * MIN },
  { id: "t-c1", label: "Which permission to give", cwd: "/synthetic/alpha", state: "waiting", blocked: true, age: 12 * MIN },
  { id: "t-c2", label: "MMWWMMWWMMWW", cwd: "/synthetic/beta-with-a-long-name", state: "working", age: 23 * HOUR },
  { id: "t-c3", label: "Wide windows and wagons", cwd: "/synthetic/beta-with-a-long-name", state: "waiting", blocked: true, age: 47 * HOUR },
  { id: "t-c4", label: "Summary", cwd: "/synthetic/gamma", state: "waiting", age: 45 * DAY },
  { id: "t-c5", label: "Not started", cwd: "/synthetic/gamma", age: 0 },
  { id: "t-c6", label: "Search", cwd: "/synthetic/gamma", state: "stalled", age: 59 * MIN, group: LONG },
  { id: "t-c7", label: "Search again", cwd: "/synthetic/gamma", state: "working", age: 9 * DAY, group: LONG },
  { id: "t-c8", label: "Notes", cwd: "/synthetic/gamma", dead: true, age: HOUR },
  { id: "t-c9", label: "Older notes", cwd: "/synthetic/gamma", dead: true, age: HOUR },
];

async function mock(page: Page): Promise<void> {
  const now = Math.floor(Date.now() / 1000);
  await page.route("**/api/terms", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      json: {
        terms: TERMS.map((t, i) => ({
          id: t.id,
          harness: i % 2 === 0 ? "claude" : "omp",
          cwd: t.cwd,
          started_unix: now - 50 * DAY + i,
          resume_sid: null,
          pane_pid: 1,
          cols: 120,
          rows: 40,
          bracket_paste_flag: false,
          pane_dead: t.dead === true,
          exit_code: t.dead === true ? 0 : null,
          grid_owner: "local:1",
          conf_version: 1,
          anchor_pid: null,
          stale: false,
          session_id: t.state === undefined ? null : `s-${t.id}`,
          state: t.state ?? null,
          blocked: t.blocked === true,
          label: t.label,
          pinned: i === 0,
          ...(t.group === undefined ? {} : { group: "g1", group_name: t.group, group_by: "you", group_at_unix: now }),
        })),
      },
    });
  });
  await page.route("**/api/sessions/live-status", (route) =>
    route.fulfill({
      json: {
        sessions: TERMS.filter((t) => t.state !== undefined).map((t, i) => ({
          session_id: `s-${t.id}`,
          harness: "claude",
          holder: "agent",
          state: t.state,
          source: "hook",
          confidence: "observed",
          since_unix: now - t.age,
          since_secs: t.age,
          resume: "",
          blocked: t.blocked === true,
          ...(t.blocked === true ? { blocked_since_unix: now - t.age, blocked_tool: "Bash", detail_reason: "Permission needed" } : {}),
          last_tool: "Bash",
          term: t.id,
          status: { model: "synthetic", context_pct: 40 + i },
        })),
      },
    }),
  );
}

interface Found {
  width: number;
  /** What is cut, covered or outside its box. */
  wrong: string[];
  /** The room left on the tightest first line, and in the tightest word, in px. */
  line: number;
  word: number;
}

/** The column at this width and step, as a drag shows it, and what does not fit in it. */
const measure = (page: Page, width: number, level: number): Promise<Found> =>
  page.evaluate(
    ([px, step]) => {
      const frame = document.querySelector<HTMLElement>('[data-testid="hub-frame"]')!;
      const was = [frame.style.getPropertyValue("--hub-col-w"), frame.dataset.level ?? ""];
      frame.style.setProperty("--hub-col-w", `${px}px`);
      frame.dataset.level = String(step);
      const column = frame.querySelector<HTMLElement>(".kb-hubsw")!;
      const wrong: string[] = [];
      // These end in an ellipsis where they have no room: names, and what a terminal is doing.
      const NAMES = ".kb-hubsw__name, .kb-hubsw__line, .kb-hubsw__project, .kb-hubsw__heading, .kb-hubsw__summary, [data-testid='ways-line']";
      const HIDDEN = ".kb-hubsw__count-word, .kb-runbadge__sr";
      const side = frame.querySelector(".kb-hubframe__side")!.getBoundingClientRect();
      const shown = (el: Element): boolean => el.getClientRects().length > 0;
      const said = (el: Element): string => `${el.className.toString().split(" ")[0]} "${(el.textContent ?? "").trim()}"`;
      const walk = document.createTreeWalker(column, NodeFilter.SHOW_TEXT);
      for (let n = walk.nextNode(); n !== null; n = walk.nextNode()) {
        const el = n.parentElement!;
        if ((n.textContent ?? "").trim() === "" || !shown(el) || el.closest(NAMES) !== null || el.closest(HIDDEN) !== null) continue;
        const range = document.createRange();
        range.selectNodeContents(n);
        const text = range.getBoundingClientRect();
        // Its own box and every box around it that cuts, and the row or the button it is in.
        for (let box: Element | null = el; box !== null && column.contains(box); box = box.parentElement) {
          const cuts = getComputedStyle(box).overflowX !== "visible" || box.matches("a, button");
          const b = box.getBoundingClientRect();
          if (cuts && (text.right > b.right + 0.5 || text.left < b.left - 0.5)) wrong.push(`${said(el)} is cut by ${box.className.toString().split(" ")[0]} by ${(text.right - b.right).toFixed(1)} px`);
        }
      }
      for (const el of column.querySelectorAll("a, button, header, [role='separator'], svg, .kb-chart--meter")) {
        const b = el.getBoundingClientRect();
        if (shown(el) && (b.left < side.left - 0.5 || b.right > side.right + 0.5)) wrong.push(`${said(el)} is outside the column`);
      }
      // A name has its whole line, less the controls that are drawn at the end of it.
      for (const name of column.querySelectorAll<HTMLElement>(".kb-hubsw__name")) {
        if (!shown(name)) continue;
        const kept = parseFloat(getComputedStyle(name).paddingRight);
        const controls = [...name.closest("li")!.querySelectorAll(".kb-hubsw__close")].filter(shown);
        if (controls.length === 0 && kept > 0) wrong.push(`${said(name)} leaves ${kept} px for a control that is not there`);
        const end = Math.min(...controls.map((c) => c.getBoundingClientRect().left));
        if (name.getBoundingClientRect().right - kept > end + 0.5) wrong.push(`${said(name)} runs under its control`);
      }
      let line = Infinity;
      for (const first of column.querySelectorAll<HTMLElement>(".kb-hubsw__first")) {
        if (!shown(first)) continue;
        // In the order they stand in, from the left.
        const parts = [...first.children].filter(shown).sort((a, b) => a.getBoundingClientRect().left - b.getBoundingClientRect().left);
        const end = first.getBoundingClientRect().right;
        for (const [i, part] of parts.entries()) {
          const b = part.getBoundingClientRect();
          const next = parts[i + 1]?.getBoundingClientRect().left ?? end;
          if (b.right > next + 0.5) wrong.push(`${said(part)} runs into what is after it by ${(b.right - next).toFixed(1)} px`);
        }
        const inner = parts.filter((p) => !p.matches(".kb-hubsw__project"));
        const used = inner.reduce((sum, p) => sum + p.getBoundingClientRect().width, 0) + (inner.length - 1) * parseFloat(getComputedStyle(first).columnGap);
        line = Math.min(line, first.getBoundingClientRect().width - used);
        const project = parts.find((p) => p.matches(".kb-hubsw__project"));
        if (project !== undefined && project.getBoundingClientRect().width < 24) wrong.push(`${said(project)} has ${project.getBoundingClientRect().width.toFixed(1)} px`);
      }
      let word = Infinity;
      for (const el of column.querySelectorAll<HTMLElement>(".kb-hubsw__word")) {
        if (!shown(el)) continue;
        const range = document.createRange();
        range.selectNodeContents(el);
        word = Math.min(word, el.getBoundingClientRect().width - range.getBoundingClientRect().width);
      }
      for (const box of [column, column.querySelector<HTMLElement>('[data-testid="hub-rail-marks"]')!]) {
        if (box.scrollWidth > box.clientWidth) wrong.push(`${box.className} is ${box.scrollWidth - box.clientWidth} px wider than the column`);
      }
      frame.style.setProperty("--hub-col-w", was[0]);
      frame.dataset.level = was[1];
      return { width: px, wrong: [...new Set(wrong)], line, word };
    },
    [width, level] as const,
  );

async function open(page: Page, stored: number | null, extra: Record<string, unknown> = {}, theme = "dark", list = true): Promise<Stats> {
  await page.addInitScript(
    ([key, px, t]) => {
      localStorage.setItem("kb:prefs", JSON.stringify({ theme: t }));
      if (px !== null && localStorage.getItem(key) === null) localStorage.setItem(key, px);
    },
    [COLUMN_KEY, stored === null ? null : String(stored), theme] as const,
  );
  const stats = (await installFakeTerminal(page, { total: 300, seedLines: 100, ...extra })) as Stats;
  if (list) await mock(page);
  await page.goto(`${BASE}/terminals/${TERM_ID}`);
  await expect(page.locator("[data-kb-term]")).toHaveAttribute("data-kb-term-phase", "live", { timeout: 30_000 });
  await expect(page.locator('[data-testid="switch-row"]')).toHaveCount(list ? TERMS.length : 1);
  return stats;
}

test.describe("The left column of terminals: what fits", () => {
  test.use({ viewport: { width: 1600, height: 1000 } });

  for (const theme of ["dark", "light"]) {
    test(`at every width, only names end in an ellipsis; dense and roomy pages too (${theme})`, async ({ page }) => {
      await open(page, null, {}, theme);
      await page.evaluate(() => document.fonts.ready);
      for (const density of ["1", "0.85", "1.2"]) {
        await page.evaluate((d) => document.documentElement.style.setProperty("--density", d), density);
        const found: Found[] = [];
        for (const [width, level] of WIDTHS) found.push(await measure(page, width, level));
        console.log(`column ${theme} ${density}: ${found.map((f) => `${f.width} line ${f.line.toFixed(1)}${Number.isFinite(f.word) ? ` word ${f.word.toFixed(1)}` : ""}`).join(" | ")}`);
        expect(
          found.filter((f) => f.wrong.length > 0),
          `density ${density}`,
        ).toEqual([]);
      }
    });
  }

  test("each step adds its own part and takes none away but the word; the large size has everything", async ({ page }) => {
    await open(page, 84);
    const row = page.locator('[data-testid="switch-row"][data-term="t-c2"]');
    const asks = page.locator('[data-testid="switch-row"][data-term="t-c1"]');
    const shown = async (): Promise<string[]> => {
      const parts: [string, string][] = [
        ["word", ".kb-hubsw__word"],
        ["name", ".kb-hubsw__name"],
        ["age", ".kb-runbadge__age"],
        ["project", ".kb-hubsw__project"],
        ["state", ".kb-runbadge__word"],
        ["doing", ".kb-hubsw__line"],
        ["context", '[data-testid="switch-context"]'],
        ["program", ".kb-hubsw__meta"],
      ];
      const out: string[] = [];
      for (const [name, sel] of parts) if (await row.locator(sel).first().isVisible()) out.push(name);
      if (await row.locator("xpath=..").locator('[data-testid="switch-beside"]').isVisible()) out.push("beside");
      return out;
    };
    const edge = page.locator(EDGE);
    await edge.focus();
    /** By the arrow keys: 8 px each, on no size of its own accord. */
    const to = async (px: number): Promise<void> => {
      for (let i = 0; i < 60 && Number(await edge.getAttribute("aria-valuenow")) < px; i += 1) await page.keyboard.press("ArrowRight");
    };
    const steps: [number, string[]][] = [
      [84, ["word"]],
      [112, ["name"]],
      [140, ["name", "age"]],
      [168, ["name", "age", "project"]],
      [212, ["name", "age", "project", "state"]],
      [236, ["name", "age", "project", "state", "doing", "context", "program", "beside"]],
    ];
    for (const [px, parts] of steps) {
      await to(px);
      expect(await shown(), `${px} px`).toEqual(parts);
      // One that waits says so as soon as there is room for a time.
      await expect(asks.locator(".kb-runbadge__word"), `${px} px`).toBeVisible({ visible: px >= 140 });
    }
    await expect(page.locator('[data-testid="switch-tally"]')).toBeVisible();
    await expect(page.getByRole("heading", { name: LONG })).toBeVisible();
  });
});

test.describe("The edge of the left column", () => {
  test.use({ viewport: { width: 1600, height: 900 } });

  test("a drag moves the edge with the pointer, and the terminal's grid changes once, when it is let go", async ({ page }) => {
    const stats = await open(page, 84, { drive: true, followTakes: true, gridOwner: null }, "dark", false);
    await awaitFitSettled(page);
    await page.waitForTimeout(1000);
    const before = takes(stats);
    const cols = stats.drive.filter((c) => c.op === "take-size").at(-1)?.json.cols ?? null;
    const side = async (): Promise<number> => (await page.locator(".kb-hubframe__side").boundingBox())!.width;
    const edge = (await page.locator(EDGE).boundingBox())!;
    // Clear of the grip as well as on it: the whole edge can be dragged.
    const y = edge.y + 200;
    await page.mouse.move(edge.x + edge.width / 2, y);
    await page.mouse.down();
    await page.mouse.move(edge.x + edge.width / 2 + 110, y, { steps: 20 });
    await expect.poll(side).toBeGreaterThan(190);
    await expect(page.locator(FRAME)).toHaveAttribute("data-level", "4");
    // Held for longer than any wait between a gesture and its take.
    await page.waitForTimeout(1000);
    expect(takes(stats), "no take while the edge is held").toBe(before);
    expect(await page.evaluate((k) => localStorage.getItem(k), COLUMN_KEY)).toBe("84");
    // Near the large size it takes it.
    await page.mouse.move(edge.x + edge.width / 2 + 164, y, { steps: 10 });
    await expect.poll(side).toBe(252);
    await page.mouse.up();
    await expect.poll(() => takes(stats)).toBe(before + 1);
    await page.waitForTimeout(1000);
    expect(takes(stats), "one take for the whole drag").toBe(before + 1);
    if (cols !== null) expect(stats.drive.filter((c) => c.op === "take-size").at(-1)!.json.cols).toBeLessThan(cols);
    expect(await page.evaluate((k) => localStorage.getItem(k), COLUMN_KEY)).toBe("252");
    await page.reload();
    await expect(page.locator(FRAME)).toHaveAttribute("data-level", "6", { timeout: 20_000 });
    await expect.poll(side).toBe(252);
  });

  test("a double click and Alt+Shift+J go to the next size; the key never reaches the terminal, and the keyboard stays there", async ({ page }) => {
    const stats = (await open(page, null)) as Stats & { inputs: string[] };
    const frame = page.locator(FRAME);
    await expect(frame).toHaveAttribute("data-level", "1");
    await page.locator("[data-kb-term]").click();
    const typing = page.locator("[data-kb-term] .xterm-helper-textarea");
    await expect(typing).toBeFocused();
    const edge = page.locator(EDGE);
    await edge.dblclick({ position: { x: 4, y: 200 } });
    await expect(frame).toHaveAttribute("data-level", "4");
    await expect(typing).toBeFocused();
    await page.keyboard.press("Alt+Shift+J");
    await expect(frame).toHaveAttribute("data-level", "6");
    await page.keyboard.press("Alt+Shift+J");
    await expect(frame).toHaveAttribute("data-level", "1");
    await expect(typing).toBeFocused();
    expect(stats.inputs.filter((f) => /[jJ]"/.test(f)), "nothing was typed into the terminal").toEqual([]);
    // The list of terminals has it as well, by name.
    await page.keyboard.press("Alt+J");
    await page.getByTestId("kb-term-switcher-pop").getByText("Make the left column medium").click();
    await expect(frame).toHaveAttribute("data-level", "4");
  });

  test("the names of the pictures are only in the large size, and a picture chosen for a project stays", async ({ page }) => {
    await open(page, 252);
    const picture = page.getByRole("button", { name: "Picture of alpha" });
    const row = page.locator(`[data-testid="switch-row"][data-term="${TERM_ID}"] .kb-projicon`);
    const was = await row.getAttribute("data-icon");
    await picture.click();
    const other = page.getByRole("menu").locator('[role^="menuitem"]:not([aria-checked="true"]):not([aria-disabled="true"]):not([disabled])').last();
    await other.click();
    await expect.poll(() => row.getAttribute("data-icon")).not.toBe(was);
    const now = await row.getAttribute("data-icon");
    await page.reload();
    await expect(row).toHaveAttribute("data-icon", now!, { timeout: 20_000 });
    await page.locator('[data-testid="hub-switch-toggle"]').click();
    await expect(picture).toBeHidden();
    await expect(row).toBeVisible();
  });
});
