// THEMES - what every page of kb-code loads knows which themes there are (`themes/index.gen.ts`) and nothing about
// them: the catalogue with its names and samples, and the colours of the imported themes, come when they are asked for.
import { describe, expect, it } from "vitest";
import { readFileSync, existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = fileURLToPath(new URL("..", import.meta.url));
const UI = fileURLToPath(new URL("../../../ui/src", import.meta.url));

function fileOf(spec: string, from: string): string | null {
  const base = spec.startsWith("@kb/ui/") ? resolve(UI, spec.slice("@kb/ui/".length)) : spec.startsWith(".") ? resolve(dirname(from), spec) : null;
  if (base === null) return null;
  return [`${base}.ts`, `${base}.tsx`, `${base}/index.ts`, `${base}/index.tsx`].find((f) => existsSync(f)) ?? null;
}

/// The static imports, all the way down: `import()` and `import type` load nothing at the start.
function loadedAtStart(entry: string): Set<string> {
  const seen = new Set<string>();
  const queue = [entry];
  for (let f = queue.pop(); f !== undefined; f = queue.pop()) {
    if (seen.has(f)) continue;
    seen.add(f);
    for (const m of readFileSync(f, "utf8").matchAll(/^(?:import|export)\s+(?!type\b)(?:[^"';]*?\sfrom\s+)?"([^"]+)"/gm)) {
      const next = fileOf(m[1], f);
      if (next) queue.push(next);
    }
  }
  return seen;
}

describe("the themes and the first page", () => {
  it("loads the index, not the catalogue nor the colours of a look", () => {
    const names = [...loadedAtStart(resolve(SRC, "main.tsx"))].map((f) => f.slice(f.indexOf("/src/") + 5));
    expect(names).toContain("themes/index.gen.ts");
    expect(names).toContain("themes/looks.ts");
    expect(names).not.toContain("themes/registry.gen.ts");
    expect(names).not.toContain("themes/looksLoad.ts");
    expect(names.filter((n) => n.startsWith("themes/looks/"))).toEqual([]);
  });
});
