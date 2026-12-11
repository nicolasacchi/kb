import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// PH2-CREAD-B - deleting a bookmark asks through the one confirm host (`useConfirm`), never `window.confirm`,
// and the phone actions carry the accessible names the icon-only buttons need.
const src = readFileSync(new URL("./BookmarksPanel.tsx", import.meta.url), "utf8");

describe("BookmarksPanel source", () => {
  it("routes delete through useConfirm before the mutation", () => {
    expect(src).toContain("useConfirm");
    const remove = src.slice(src.indexOf("async function remove"));
    expect(remove.indexOf("await confirm(")).toBeGreaterThan(-1);
    expect(remove.indexOf("await confirm(")).toBeLessThan(remove.indexOf("del.mutateAsync"));
  });
  it("never uses window.confirm", () => {
    expect(src).not.toMatch(/window\.confirm|[^.\w]confirm\(\s*["'`]/);
  });
  it("names the phone icon buttons", () => {
    for (const name of ["Edit note", "Set mnemonic", "Delete bookmark", "Save", "Cancel"]) {
      expect(src).toContain(`"${name}"`);
    }
  });
});
