import { describe, expect, it } from "vitest";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import PeekCard from "./PeekCard";
import type { DocSummary } from "../api/client";

// DK-LIB-A: Open is the accent primary with the open-in-reader glyph; Open beside is a split-view button titled
// with its chord. Both keep the `data-kb-act` hooks the link-flow e2e reads. (renderToString runs without a
// `document`, so the card is returned without its portal.)
function html(withSplit: boolean) {
  const qc = new QueryClient();
  qc.setQueryData(["doc", "k", "notes/a.html"], {
    id: "abc123def456",
    title: "A Title",
    source_relative: "notes/a.html",
    folder: "notes",
    tags: [],
  } as unknown as DocSummary);
  return renderToString(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <PeekCard
          target={{ kind: "artifact", kb: "k", sourceRelative: "notes/a.html" }}
          rect={{ top: 0, left: 0, bottom: 10, right: 10 }}
          onClose={() => {}}
          onSplit={withSplit ? () => {} : undefined}
        />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

describe("PeekCard actions (DK-LIB-A)", () => {
  it("Open is the primary and carries the open-in-reader glyph", () => {
    const h = html(false);
    const open = h.slice(h.indexOf('data-kb-act="peek-open"'));
    expect(open.slice(0, open.indexOf("</button>"))).toContain("kb-peek__act--primary");
    expect(open.slice(0, open.indexOf("</button>"))).toContain("<svg");
    expect(open.slice(0, open.indexOf("</button>"))).toContain("Open");
  });

  it("Open beside is a split-view button titled with its chord, and only when a split can open", () => {
    const h = html(true);
    const split = h.slice(h.indexOf('data-kb-act="peek-split"'));
    const btn = split.slice(0, split.indexOf("</button>"));
    expect(btn).toContain('title="Open beside (w v)"');
    expect(btn).toContain("<svg");
    expect(btn).not.toContain("kb-peek__act--primary");
    expect(html(false)).not.toContain("peek-split");
  });
});
