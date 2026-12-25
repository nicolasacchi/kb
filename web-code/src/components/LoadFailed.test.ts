import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import LoadFailed, { loadFailedReason } from "./LoadFailed";

const noop = () => undefined;

describe("LoadFailed", () => {
  it("says what failed, why, and offers a retry", () => {
    const html = renderToStaticMarkup(
      createElement(LoadFailed, { what: "the boards", error: new Error("store is locked"), onRetry: noop }),
    );
    expect(html).toContain("load the boards.");
    expect(html).toContain("store is locked");
    expect(html).toContain('data-kb-action="retry"');
    expect(html).not.toContain("kb-statecard--inline");
  });

  it("over an earlier answer it is one line that calls the rows old", () => {
    const html = renderToStaticMarkup(
      createElement(LoadFailed, { what: "the boards", error: new Error("x"), onRetry: noop, stale: true }),
    );
    expect(html).toContain("kb-statecard--inline");
    expect(html).toContain("This is what loaded before.");
  });

  it("a request nobody answered names the daemon, not the browser's wording", () => {
    expect(loadFailedReason(new TypeError("Failed to fetch"))).toContain("daemon did not answer");
    expect(loadFailedReason("plain")).toBe("plain");
  });
});
