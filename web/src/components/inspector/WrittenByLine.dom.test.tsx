// @vitest-environment jsdom
//
// The one line that says which session wrote a document: the states of the
// daemon's answer, the place in the panel, and the same answer in the colophon.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ReactNode } from "react";
import type { DocSummary } from "../../api/client";
import { compactDate } from "../../lib/time";
import { FolioColophon } from "../FolioChrome";
import PreviewInspector from "../PreviewInspector";
import WrittenByLine from "./WrittenByLine";

const who = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => who.identity,
}));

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
        {node}
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return qc;
}
const settled = (qc: QueryClient, status: string) =>
  waitFor(() => expect(qc.getQueryState(["artifact-sessions", "docs", DOC.id])?.status).toBe(status));
/** The line, once it says something: it is there from the start. */
const said = async () => {
  await waitFor(() => expect(screen.getByTestId("written-by").textContent).not.toBe(""));
  return screen.getByTestId("written-by");
};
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
  who.identity = null;
  cleanup();
  vi.unstubAllGlobals();
});

describe("WrittenByLine", () => {
  it("names the session, the date, and links to its page", async () => {
    answer(200, { sessions: [], written_by: wrote });
    mount(line());
    const el = await said();
    expect(el.textContent).toBe(`Written by Write the plan, ${compactDate(AT)}`);
    expect(el.querySelector("a")!.getAttribute("href")).toBe("/sessions/sess-1");
  });

  it("says edited when no known session created it, and counts the others", async () => {
    answer(200, { sessions: [], written_by: { ...wrote, how: "edited", others: 3 } });
    mount(line());
    const el = await said();
    expect(el.textContent).toBe(`Edited by Write the plan, ${compactDate(AT)} +3 edited`);
  });

  it("says from which session a kept copy is, and when it was kept", async () => {
    answer(200, { sessions: [], written_by: { ...wrote, how: "kept" } });
    mount(line());
    const el = await said();
    expect(el.textContent).toBe(`Kept from Write the plan, ${compactDate(AT)}`);
  });

  it("says so when no session is known", async () => {
    answer(200, { sessions: [] });
    mount(line());
    expect((await said()).textContent).toBe("No session known");
  });

  it("keeps its room, empty, while it waits", () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise(() => undefined)));
    mount(line());
    expect(screen.getByTestId("written-by").textContent).toBe("");
  });

  it("claims nothing when the daemon could not answer", async () => {
    answer(500, {});
    await settled(mount(line()), "error");
    expect(screen.getByTestId("written-by").textContent).toBe("");
  });
});

describe("the line in the panel", () => {
  const panel = (doc: DocSummary) => (
    <PreviewInspector kb="docs" doc={doc} onComments={() => undefined} onVersions={() => undefined} />
  );

  it("comes before the tags on About, from one request", async () => {
    answer(200, { sessions: [], written_by: wrote });
    mount(panel(DOC));
    const el = await said();
    const tags = document.querySelector(".kb-pinsp__tags")!;
    expect(el.compareDocumentPosition(tags) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(calls).toHaveLength(1);
  });

  it("says that a kept copy may be older than its file, and only of a kept copy", async () => {
    who.identity = { terminal: { enabled: true, files: { kb: "docs", federated: false }, exec: false } };
    answer(200, { sessions: [], written_by: { ...wrote, how: "kept" } });
    const words = "This is a copy. The file in the folder may have changed since.";
    mount(panel({ ...DOC, source_relative: "kept/sess-1/plan-ab12.md" }));
    expect(screen.getByText(words)).toBeTruthy();
    cleanup();
    answer(200, { sessions: [], written_by: wrote });
    mount(panel(DOC));
    await said();
    expect(screen.queryByText(words)).toBeNull();
  });

  it("says that it is a copy also when only the answer tells", async () => {
    answer(200, { sessions: [], written_by: { ...wrote, how: "kept" } });
    mount(panel(DOC));
    expect(await screen.findByText("This is a copy. The file in the folder may have changed since.")).toBeTruthy();
  });

  it("is not shown on the record of a session", () => {
    answer(200, { sessions: [] });
    mount(panel({ ...DOC, kb_category: "memory-session" }));
    expect(document.querySelector(".kb-pinsp__tags")).not.toBeNull();
    expect(calls).toHaveLength(0);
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
