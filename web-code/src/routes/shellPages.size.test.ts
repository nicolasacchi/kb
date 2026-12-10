import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// DK-CODE-A - exactly five pages opt into `PageHeader size="title"` and a
// `.kbc-page` width; Home keeps the hero, and a page nobody flipped (Branches)
// renders as it did.
const here = dirname(fileURLToPath(import.meta.url));
const src = (f: string) => readFileSync(join(here, f), "utf8");

describe("page frame opt-ins", () => {
  for (const [file, width] of [
    ["Inbox.tsx", ""],
    ["Collections.tsx", "kbc-page--wide"],
    ["Settings.tsx", "kbc-page--narrow"],
    ["Workspaces.tsx", ""],
    ["Sets.tsx", ""],
  ] as const) {
    it(`${file} is size=title with a .kbc-page width`, () => {
      const s = src(file);
      expect(s).toContain('size="title"');
      expect(s).toMatch(/className="[^"]*\bkbc-page\b/);
      if (width) expect(s).toContain(width);
    });
  }

  it("Home keeps the hero and Branches is not flipped", () => {
    expect(src("Home.tsx")).not.toContain('size="title"');
    expect(src("Branches.tsx")).not.toContain('size="title"');
  });
});
