import { describe, expect, it } from "vitest";
import { renderToString } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import VersionsPanel from "./VersionsPanel";

function render(props: Partial<React.ComponentProps<typeof VersionsPanel>>) {
  const qc = new QueryClient();
  return renderToString(
    <QueryClientProvider client={qc}>
      <VersionsPanel kb="k" id="abc123abc123" {...props} />
    </QueryClientProvider>,
  );
}

describe("VersionsPanel — Open as of…", () => {
  it("renders the clock button when the route can act on it (the picker is a popover, closed at first)", () => {
    const html = render({ onOpenAsOf: () => {} });
    expect(html).toContain('aria-label="open as of"');
    expect(html).not.toContain('data-testid="versions-open-as-of"');
  });

  it("is absent without a handler (a pane with no ?at= of its own)", () => {
    const html = render({});
    expect(html).not.toContain("versions-open-as-of");
    expect(html).not.toContain('aria-label="open as of"');
  });
});
