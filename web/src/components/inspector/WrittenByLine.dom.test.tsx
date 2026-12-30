// @vitest-environment jsdom
//
// The one line that says which session wrote a document: the states of the
// daemon's answer, the place in the rail, and the same answer in the colophon.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ReactNode } from "react";
import type { DocSummary } from "../../api/client";
import { LiveTailPortalProvider } from "../../context/LiveTailPortalContext";
import { compactDate } from "../../lib/time";
import { FolioColophon } from "../FolioChrome";
import PreviewInspector from "../PreviewInspector";
import WrittenByLine from "./WrittenByLine";

const AT = 1_700_000_000;
const DOC: DocSummary = {
  id: "abc123def456",
  title: "Doc",
  path: "doc.html",
  folder: "",
  source_relative: "doc.html",
  word_count: 500,
  tags: ["plans"],
};

const wrote = {
  session_id: "sess-1",
  kb: "sessions",
  display_name: "Write the plan",
  harness: "omp",
  at: AT,
  how: "wrote",
  others: 0,
};

let calls: string[] = [];
function answer(status: number, body: unknown) {
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown) => {
      const u = String(url);
      if (!/\/api\/artifacts\/[^/]+\/[^/]+\/sessions$/.test(u)) throw new Error("offline");
      calls.push(u);
      return new Response(JSON.stringify(body), {
        status,
        headers: { "Content-Type": "application/json" },
      });
    }),
  );
}

function client() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}
function mount(node: ReactNode, qc = client()) {
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <LiveTailPortalProvider>{node}</LiveTailPortalProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return qc;
}
const settled = (qc: QueryClient, status: string) =>
  waitFor(() => expect(qc.getQueryState(["artifact-sessions", "docs", DOC.id])?.status).toBe(status));
const line = () => <WrittenByLine kb="docs" artifactId={DOC.id} />;

beforeEach(() => {
  localStorage.clear();
  window.matchMedia = ((q: string) => ({
    matches: false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("WrittenByLine", () => {
  it("names the session, the date, and links to its page", async () => {
    answer(200, { sessions: [], written_by: wrote });
    mount(line());
    const el = await screen.findByTestId("written-by");
    expect(el.textContent).toBe(`Written by Write the plan, ${compactDate(AT)}`);
    expect(el.querySelector("a")!.getAttribute("href")).toBe("/sessions/sess-1");
  });

  it("says edited when no known session created it, and counts the others", async () => {
    answer(200, { sessions: [], written_by: { ...wrote, how: "edited", others: 3 } });
    mount(line());
    const el = await screen.findByTestId("written-by");
    expect(el.textContent).toBe(`Edited by Write the plan, ${compactDate(AT)} +3 edited`);
  });

  it("says so when no session is known", async () => {
    answer(200, { sessions: [] });
    mount(line());
    expect((await screen.findByTestId("written-by")).textContent).toBe("No session known");
  });

  it("draws nothing while it waits", () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise(() => undefined)));
    mount(line());
    expect(screen.queryByTestId("written-by")).toBeNull();
  });

  it("draws nothing when the daemon could not answer", async () => {
    answer(500, {});
    await settled(mount(line()), "error");
    expect(screen.queryByTestId("written-by")).toBeNull();
  });
});

describe("the line in the rail", () => {
  const rail = (doc: DocSummary) => (
    <PreviewInspector kb="docs" doc={doc} docked onComments={() => undefined} onVersions={() => undefined} />
  );

  it("comes before the tags in the About tab, from the one request the rail makes", async () => {
    answer(200, { sessions: [], written_by: wrote });
    mount(rail(DOC));
    const el = await screen.findByTestId("written-by");
    const tags = document.querySelector(".kb-pinsp__tags")!;
    expect(el.compareDocumentPosition(tags) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(calls).toHaveLength(1);
  });

  it("is not shown on a session capture", async () => {
    answer(200, { sessions: [] });
    await settled(mount(rail({ ...DOC, kb_category: "memory-session" })), "success");
    expect(screen.queryByTestId("written-by")).toBeNull();
  });
});

describe("the colophon", () => {
  it("links to the same session", async () => {
    answer(200, { sessions: [], written_by: wrote });
    mount(<FolioColophon kb="docs" doc={DOC} />);
    const a = await screen.findByText("from session →");
    expect(a.getAttribute("href")).toBe("/sessions/sess-1");
  });

  it("does not claim the document came from a session that only edited it", async () => {
    answer(200, { sessions: [], written_by: { ...wrote, how: "edited" } });
    mount(<FolioColophon kb="docs" doc={DOC} />);
    expect(await screen.findByText("edited in session →")).toBeTruthy();
    expect(screen.queryByText("from session →")).toBeNull();
  });
});
