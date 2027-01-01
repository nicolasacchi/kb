// WINDOWS (#33): a link to a terminal or to the Terminals page is made by the one builder (`buildHubUrl`), which keeps
// what the window is about. An address written by hand would lead out of it.
import { describe, expect, it } from "vitest";

// Node's fs without Node typings (same trick as styles/tokens.palette.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
  readdirSync(url: URL, o: { recursive: true }): string[];
};
const ROOT = new URL("../../", import.meta.url);

/** Where such an address may stand, and why. */
const ALLOWED: Record<string, string> = {
  "app.tsx": "the routes themselves",
  "lib/pageCount.ts": "names of kinds of pages, no links",
  "lib/projectHere.ts": "a pattern that is read",
  "lib/navItems.ts": "which door is lit",
  "lib/sessionsUrl.ts": "an address of old notifications: no window is known",
  "components/TermRedirect.tsx": "an old address, which keeps its own words",
  "components/degraded.tsx": "the page without its styles and scripts",
  "terminal/hub/termHub.ts": "the builder",
  "terminal/review/reviewModel.ts": "a page about all terminals",
  "terminal/ideas/ideas.ts": "a page about all terminals",
  "terminal/compare/compareUrl.ts": "a page about all terminals",
  "terminal/hub/HubMore.tsx": "Before you switch off: a page about all terminals",
  "components/Cmdk.tsx": "Before you switch off: a page about all terminals",
};

const sources = fs
  .readdirSync(ROOT, { recursive: true })
  .filter((f) => /\.tsx?$/.test(f) && !/\.test\.tsx?$|[Tt]est[Kk]it\.tsx?$|^api\/generated\//.test(f))
  .map((f): [string, string] => [f, fs.readFileSync(new URL(f, ROOT), "utf8")]);
// A question about an address is no link.
const code = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "$1").replace(/startsWith\("[^"]*"\)/g, "");

describe("links of the terminals", () => {
  it("are made by the builder", () => {
    const found = sources.filter(([, s]) => /["'`]\/terminals(?:["'`/?#]|\$\{)/.test(code(s))).map(([f]) => f);
    expect(found.filter((f) => !(f in ALLOWED))).toEqual([]);
    // No entry outlives its reason.
    expect(Object.keys(ALLOWED).filter((f) => !found.includes(f))).toEqual([]);
  });
});
