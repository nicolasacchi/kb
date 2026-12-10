import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { InboxRefreshIcon } from "./Inbox";

// DK-CODE-A - desktop Refresh is an icon button named "Refresh"; the phone cell
// keeps its longer name (pinned by the phone e2e), so this label is desktop's own.
describe("InboxRefreshIcon", () => {
  const render = (fetching: boolean) =>
    renderToStaticMarkup(createElement(InboxRefreshIcon, { fetching, onClick: () => undefined }));

  it("is an icon button named Refresh with the inbox hook", () => {
    const out = render(false);
    expect(out).toContain('aria-label="Refresh"');
    expect(out).toContain('title="Refresh"');
    expect(out).toContain("data-kbc-inbox-refresh");
    expect(out).not.toContain("disabled");
    expect(out.replace(/<svg[\s\S]*?<\/svg>/g, "").replace(/<[^>]+>/g, "")).toBe("");
  });

  it("is busy and disabled while it fetches", () => {
    const out = render(true);
    expect(out).toContain('aria-busy="true"');
    expect(out).toContain("disabled");
    expect(out).toContain("is-spinning");
  });
});
