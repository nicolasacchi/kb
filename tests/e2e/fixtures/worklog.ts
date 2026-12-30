import type { Page } from "@playwright/test";

/**
 * A week of made-up work for the Worklog, over the days before `NOW`: what the daemon would answer to
 * `GET /api/changes?detail=day&fold=short`. The page around it is the real one.
 */
export const NOW = new Date(2026, 4, 14, 15, 30, 0);
const at = (day: number, hour: number, min = 0): number => new Date(2026, 4, day, hour, min).getTime() / 1000;

interface Talk {
  id: string;
  name: string;
  closing: string;
  from: number;
  to: number;
  commits?: string[];
  harness?: string;
}

const talk = (t: Talk) => ({
  kb: "sessions",
  session_id: t.id,
  display_name: t.name,
  harness: t.harness ?? "claude",
  started_at: t.from,
  ended_at: t.to,
  started_before_since: false,
  closing: t.closing,
  commits: (t.commits ?? []).map((subject, i) => ({ kind: "commit", sha: `${i + 1}c0ffee${i}`, subject })),
  commits_total: (t.commits ?? []).length,
  active_secs: 1800,
  requests: 4,
});

function project(label: string, talks: Talk[], over: object = {}) {
  return {
    project: `-work-${label}`,
    label,
    source: "derived",
    latest_unix: Math.max(...talks.map((t) => t.to)),
    sessions: talks.map(talk),
    sessions_total: talks.length,
    talks_total: talks.length,
    sessions_truncated: false,
    commit_count: talks.reduce((n, t) => n + (t.commits ?? []).length, 0),
    ...over,
  };
}

const GARDEN: Talk[] = [
  { id: "wl-garden-1", name: "Water the tomatoes by the clock", closing: "**Done.** The valve opens at six and closes after ten minutes.", from: at(14, 9), to: at(14, 11), commits: ["open the valve at six", "close it after ten minutes"] },
  { id: "wl-garden-2", name: "Why the sensor reads zero", closing: "The cable was loose; the reading is back.", from: at(12, 16), to: at(12, 17), harness: "omp" },
];
const RECIPES: Talk[] = [
  { id: "wl-recipes-1", name: "A page for every soup", closing: "Eleven soups have a page. Two have no picture yet.", from: at(13, 10), to: at(13, 12), commits: ["a page for each soup"] },
];
const ATLAS: Talk[] = [
  { id: "wl-atlas-1", name: "Draw the rivers over the hills", closing: "The rivers are on top at every zoom.", from: at(9, 14), to: at(9, 15), commits: ["rivers over hills"] },
];

export function week() {
  const projects = [
    project("garden", GARDEN, {
      written: { memories: 1, documents: 1, items: [{ kb: "memory", id: "m-1", title: "The valve is on pin 4", source_relative: "valve.html", memory: true, at: at(14, 11) }] },
      short_runs: { total: 2, commits: 0, sessions: [talk({ id: "wl-short-1", name: "Read the manual of the valve", closing: "", from: at(14, 9), to: at(14, 9, 2) }), talk({ id: "wl-short-2", name: "List the sensors", closing: "", from: at(12, 16), to: at(12, 16, 1) })] },
    }),
    project("recipes", RECIPES),
    project("atlas", ATLAS),
  ];
  return answer(projects);
}

export const day = () => answer([project("garden", [GARDEN[0]])]);

function answer(projects: ReturnType<typeof project>[]) {
  return {
    since_unix: 1,
    to_unix: 2,
    window_clamped: false,
    projects,
    projects_total: projects.length,
    projects_truncated: false,
    sessions_scan_capped: false,
    trivial_sessions_hidden: 0,
    totals: {
      projects: projects.length,
      conversations: projects.reduce((n, p) => n + p.sessions.length, 0),
      commits: projects.reduce((n, p) => n + p.commit_count, 0),
      checks: { passed: 0, failed: 0, unknown: 0 },
      active_secs: 3600,
      active_is_most: false,
      waiting: 0,
    },
  };
}

/** The asked addresses, in order. One day is asked with a window of a day; the week with seven of them. */
export async function stubWorklog(page: Page, delayMs = 0): Promise<string[]> {
  const asked: string[] = [];
  await page.clock.setFixedTime(NOW);
  await page.route(/\/api\/changes\?/, async (route) => {
    const u = new URL(route.request().url());
    asked.push(u.pathname + u.search);
    const span = Number(u.searchParams.get("until")) - Number(u.searchParams.get("since"));
    if (delayMs > 0) await new Promise((r) => setTimeout(r, delayMs));
    await route.fulfill({ json: span > 2 * 86_400 ? week() : day() });
  });
  // What runs now is another page's matter, and it moves with what earlier specs left.
  await page.route("**/api/sessions/live-status", (route) => route.fulfill({ json: { sessions: [] } }));
  return asked;
}

/** A caller with terminals, none of them open. The page does not wait for the plan's figures. */
export async function admitted(page: Page): Promise<void> {
  await page.route("**/api/identity*", async (route) => {
    const res = await route.fetch();
    await route.fulfill({ response: res, json: { ...((await res.json()) as object), terminal_admitted: true } });
  });
  await page.route("**/api/terms", (route) =>
    route.request().method() === "GET" ? route.fulfill({ json: { terms: [] } }) : route.continue(),
  );
  await page.route("**/api/usage-by-session?*", (route) => route.fulfill({ status: 404, json: {} }));
}
