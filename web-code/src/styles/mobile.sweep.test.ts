import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// PH2 CSHELL-2 - the phone sweep. Touch targets in mobile.css use the shared
// token, and selectors nothing renders any more stay out of the file.
const css = readFileSync(new URL("./mobile.css", import.meta.url), "utf8");
// Declarations only: prose in comments may still mention the number.
const code = css.replace(/\/\*[\s\S]*?\*\//g, "");

describe("mobile.css sweep", () => {
  it("has no literal 44px min-height or min-width", () => {
    expect(code.match(/min-(?:height|width):\s*44px/g) ?? []).toEqual([]);
    expect(code).toContain("min-height: var(--touch-min)");
    expect(code).toContain("min-width: var(--touch-min)");
  });
  it("carries no rule for the classes the sweep removed", () => {
    for (const dead of [
      "kbc-home__section-title",
      "kbc-rdiff__file-row",
      "kbc-searchpage__toolbar-menu-panel",
      "kbc-home-card__file",
      "kbc-navsheet__theme",
      "kbc-reviews__all-prs",
    ]) {
      expect(css, dead).not.toMatch(new RegExp(`\\.${dead}(?![\\w-])`));
    }
  });
});
