// T14 — the lazy boundary: no static `@xterm/*` import outside
// `web/src/terminal/`, and within `terminal/` only `TerminalPanel.lazy.ts`
// references `./TerminalPanel` (via `import(`). Walks `web/src/**` with
// the getBuiltinModule fs pattern.

import { describe, expect, it } from "vitest";

// Node's fs without Node typings (same trick as lib/codeDoors.runtime.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const nodeFs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(dir: string, opts?: { withFileTypes: boolean }): Array<{ name: string; isDirectory(): boolean }>;
};
const here = (rel: string): string =>
  decodeURIComponent(new URL(rel, import.meta.url).pathname);
const SRC = here("../../src/");

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of nodeFs.readdirSync(dir, { withFileTypes: true })) {
    const full = dir + entry.name;
    if (entry.isDirectory()) out.push(...walk(full + "/"));
    else if (/\.(ts|tsx)$/.test(entry.name)) out.push(full);
  }
  return out;
}

function findXtermImports(text: string): string[] {
  const found: string[] = [];
  const re = /(?:from\s+|import\s+|import\s*\(\s*)["'](@xterm\/[^"']+)["']/g;
  for (const m of text.matchAll(re)) found.push(m[1]);
  return found;
}

describe("no static xterm imports", () => {
  it("no file outside web/src/terminal/ statically imports @xterm/*", () => {
    const offenders: string[] = [];
    for (const file of walk(SRC)) {
      if (file.includes("/terminal/")) continue;
      const text = nodeFs.readFileSync(file, "utf8");
      for (const spec of findXtermImports(text)) offenders.push(`${file}: ${spec}`);
    }
    expect(offenders).toEqual([]);
  });

  it("ContinueInTerminal.tsx is a door: no @xterm import, no panel seam; the page's pane holds the lazy( seam", () => {
    const door = nodeFs.readFileSync(here("../components/ContinueInTerminal.tsx"), "utf8");
    expect(findXtermImports(door)).toEqual([]);
    expect(door).not.toContain("TerminalPanel");
    const pane = nodeFs.readFileSync(here("split/TermPane.tsx"), "utf8");
    expect(pane).toContain("lazy(termPanelCode.forLazy)");
    const code = nodeFs.readFileSync(here("termCode.ts"), "utf8");
    expect(code).toMatch(/\(\) => import\("\.\/TerminalPanel\.lazy"\)/);
    expect(code).not.toMatch(/^import\s+(?!type\b)/m);
    expect(findXtermImports(pane)).toEqual([]);
    expect(nodeFs.readFileSync(here("../routes/termPage.tsx"), "utf8")).not.toContain("TerminalPanel.lazy");
  });

  it("within terminal/, only TerminalPanel.lazy.ts references ./TerminalPanel, and never wraps it in another lazy(", () => {
    const dir = here("../../src/terminal/");
    const files = walk(dir).filter((f) => !f.endsWith(".test.ts") && !f.endsWith(".test.tsx"));
    const refs: string[] = [];
    for (const file of files) {
      const text = nodeFs.readFileSync(file, "utf8");
      if (text.includes('./TerminalPanel"') || text.includes("./TerminalPanel'")) {
        refs.push(file);
      }
    }
    expect(refs).toEqual([dir + "TerminalPanel.lazy.ts"]);
    const lazyText = nodeFs.readFileSync(dir + "TerminalPanel.lazy.ts", "utf8");
    // A plain re-export into the async chunk. Wrapping ./TerminalPanel in
    // a second React.lazy makes the slot's lazy() resolve to a lazy object
    // and React throws error 306 (e2e: the panel never mounted).
    expect(lazyText).toMatch(/export\s+\{[^}]*\}\s+from\s+"\.\/TerminalPanel"/);
    const codeOnly = lazyText
      .split("\n")
      .filter((l) => !l.trimStart().startsWith("//"))
      .join("\n");
    expect(codeOnly).not.toContain("lazy(");
  });

  it("what the hub, its lists, the terminal page and a conversation shown alone import statically pulls in neither @xterm nor the engine", () => {
    const dir = here("../../src/terminal/");
    /** The static imports of `file` that survive the build (no `import type`), relative ones as paths. */
    const importsOf = (file: string): string[] => {
      const text = nodeFs.readFileSync(file, "utf8");
      const re = /^(?:import|export)\s+(?!type\b)(?:[^"';]*?from\s+)?"([^"]+)"/gm;
      return [...text.matchAll(re)].map((m) => (m[1].startsWith(".") ? new URL(m[1], `file://${file}`).pathname : m[1]));
    };
    const all = new Set(walk(SRC));
    const seen = new Set<string>();
    const outside = new Set<string>();
    const routes = here("../../src/routes/");
    const queue = [
      ...["termPage.tsx", "terminalsPage.tsx", "terminalsReview.tsx", "terminalsCompare.tsx"].map((f) => routes + f),
      ...["notify/NotifyHost.tsx", "peek/PeekHost.tsx", "convfirst/ConvPanel.tsx"].map((f) => dir + f),
    ];
    for (let file = queue.pop(); file !== undefined; file = queue.pop()) {
      if (seen.has(file)) continue;
      seen.add(file);
      for (const spec of importsOf(file)) {
        const target = [`${spec}.ts`, `${spec}.tsx`, `${spec}/index.ts`].find((p) => all.has(p));
        if (target) queue.push(target);
        else outside.add(spec);
      }
    }
    // The walk really follows imports.
    for (const file of ["ticketStash.ts", "enginePool.ts", "useOpenTerminals.ts", "split/TermPane.tsx", "split/splitPage.ts", "review/ReviewCard.tsx"]) expect([...seen]).toContain(dir + file);
    expect([...outside].filter((s) => s.startsWith("@xterm/"))).toEqual([]);
    expect([...seen]).not.toContain(dir + "engine.ts");
  });
});
