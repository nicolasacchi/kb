// ROOTBOUND: a source pin on main.tsx (no jsdom needed; same fs trick as
// dkfix.source.test). The root boundary must be the OUTERMOST element under
// StrictMode, around the providers too, and must render the default Reload
// view: no `fallback` (null would be a blank page again) and no `resetKey`
// (there is no location outside the router).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

describe("ROOTBOUND: main.tsx mounts the app under a root ErrorBoundary", () => {
  const src = read("../main.tsx");
  const render = src.slice(src.indexOf(".render("));

  it("imports the shared ErrorBoundary", () => {
    expect(src).toContain('import ErrorBoundary from "./components/ErrorBoundary";');
  });

  it("the boundary is the first and last element inside StrictMode", () => {
    expect(render).toMatch(/<React\.StrictMode>\s*<ErrorBoundary label="app">\s*<LiveTailPortalProvider>/);
    expect(render).toMatch(/<\/LiveTailPortalProvider>\s*<\/ErrorBoundary>\s*<\/React\.StrictMode>/);
  });

  it("the root boundary renders the default Reload view (no fallback, no resetKey)", () => {
    const open = render.match(/<ErrorBoundary[^>]*>/)?.[0] ?? "";
    expect(open).toBe('<ErrorBoundary label="app">');
  });
});
