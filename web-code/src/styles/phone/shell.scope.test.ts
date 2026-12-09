import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// PH2-CSHELL - the Sets page shares `.kbc-sets__row` with Workspaces but keeps
// its in-row Rename/Delete actions; the phone grid (name column + 44 px More
// cell) must stay scoped to the Workspaces rows.
const css = readFileSync(new URL("./shell.css", import.meta.url), "utf8");

describe("phone shell.css scoping", () => {
  it("never styles a bare .kbc-sets__row or its children", () => {
    const bare = css.match(/\.kbc-sets__row(?![\w-]|\[)[^{,]*[{,]/g) ?? [];
    expect(bare).toEqual([]);
    const bareForm = css.match(/\.kbc-sets__rename-form/g)?.length ?? 0;
    const scoped = css.match(/\[data-kbc-workspace-row\][^{,]*\.kbc-sets__rename-form/g)?.length ?? 0;
    expect(scoped).toBe(bareForm);
  });
  it("carries no dead Keyboard-section rules", () => {
    expect(css).not.toContain("kbc-settings__segbtn");
  });
});
