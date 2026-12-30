// @vitest-environment jsdom
// FILEPICS - the Pictures section of the Files tab: every state, the
// admitted/unadmitted media rule, the lightbox and the Download anchor.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { PicturesSection } from "./PicturesSection";

const h = vi.hoisted(() => ({ admitted: true }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  useIdentity: () => ({ terminal_admitted: h.admitted }),
}));

const SID = "sid-1";
const SHA = "c".repeat(64);
const NOW_S = Math.floor(Date.now() / 1000);

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const card = (over: Record<string, unknown> = {}) => ({
  schema: "kb-session-card/1",
  session_id: SID,
  summary: { available: true, ended_at: NOW_S - 300, display_name: "x", harness: "claude", active_secs: 1, started_at: 1 },
  ...over,
});
const imageTurn = (id: string, sha: string | null) => ({
  id,
  ts: "2026-07-01T09:00:00Z",
  items: [{ item: "Image", mime: "image/png", sha256: sha }],
});

let requests: string[];
let routes: (u: string) => Response | Promise<Response>;

function mount(ctx: Partial<TermRailContextValue> = { sid: SID }) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  let n = 0;
  const mediaOptions = {
    createObjectURL: () => `blob:test/${(n += 1)}`,
    revokeObjectURL: () => {},
    decode: () => Promise.resolve(),
    sleep: () => Promise.resolve(),
  };
  return render(
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "claude", ...ctx }}>
        <PicturesSection mediaOptions={mediaOptions} />
      </TermRailContext.Provider>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  h.admitted = true;
  requests = [];
  routes = (u) => {
    if (u.endsWith("/card")) return json(200, card());
    if (u.includes("/view")) return json(200, { turns: [imageTurn("t-000000000001", SHA), imageTurn("t-000000000002", SHA)] });
    if (u.includes("/api/terms/media/")) return new Response(new Uint8Array(8), { status: 200 });
    return json(404, {});
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (u: string) => {
      requests.push(String(u));
      return routes(String(u));
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("PicturesSection states", () => {
  it("no session: designed empty state and no request", async () => {
    mount({});
    expect(screen.getByRole("region", { name: "Pictures in the conversation" })).toBeTruthy();
    expect(screen.getByText("No session linked yet")).toBeTruthy();
    await act(async () => {});
    expect(requests).toEqual([]);
  });

  it("capture pending: Not captured yet and the view is never requested", async () => {
    routes = (u) => (u.endsWith("/card") ? json(200, card({ capture_pending: true })) : json(404, {}));
    mount();
    await waitFor(() => expect(screen.getByText("Not captured yet")).toBeTruthy());
    expect(requests.some((u) => u.includes("/view"))).toBe(false);
  });

  it("loading, then two tiles with the freshness caption", async () => {
    mount();
    expect(screen.getByText("Loading pictures")).toBeTruthy();
    await waitFor(() => expect(screen.getAllByTestId("kb-imgs-tile")).toHaveLength(2));
    expect(screen.getByTestId("pics-fresh").textContent).toBe("As of last capture, 5m ago");
  });

  it("error shows Retry, which refetches the view once", async () => {
    let fail = true;
    routes = (u) => {
      if (u.endsWith("/card")) return json(200, card());
      if (u.includes("/view")) return fail ? json(500, {}) : json(200, { turns: [imageTurn("t-000000000001", null)] });
      return json(404, {});
    };
    mount();
    await waitFor(() => expect(screen.getByText("Could not load the pictures")).toBeTruthy());
    const before = requests.filter((u) => u.includes("/view")).length;
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(screen.getAllByTestId("kb-imgs-tile")).toHaveLength(1));
    expect(requests.filter((u) => u.includes("/view")).length).toBe(before + 1);
  });

  it("zero references: the empty state", async () => {
    routes = (u) => (u.endsWith("/card") ? json(200, card()) : json(200, { turns: [] }));
    mount();
    await waitFor(() => expect(screen.getByText("No pictures in this session")).toBeTruthy());
  });

  it("a presumed session carries the presumed caption", async () => {
    mount({ sid: SID, presumed: true });
    expect(screen.getByTestId("binding-caption")).toBeTruthy();
  });
});

describe("PicturesSection pictures", () => {
  it("unadmitted browser: caption tiles, no media request, no Download", async () => {
    h.admitted = false;
    mount();
    await waitFor(() => expect(screen.getAllByTestId("kb-imgs-caption")).toHaveLength(2));
    expect(requests.some((u) => u.includes("/api/terms/media/"))).toBe(false);
    expect(screen.queryByTestId("kb-imgs-download")).toBeNull();
  });

  it("admitted: a tile opens the lightbox and Escape closes it", async () => {
    mount();
    const open = await screen.findAllByRole("button", { name: "Open transcript picture" });
    fireEvent.click(open[0]);
    expect(screen.getByRole("dialog", { name: "Picture" })).toBeTruthy();
    fireEvent.keyDown(screen.getByTestId("kb-term-lightbox"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("Download anchors carry a sha-named file and a position label, with no extra fetch", async () => {
    mount();
    const links = await screen.findAllByTestId("kb-imgs-download");
    expect(links).toHaveLength(2);
    expect(links[0].getAttribute("download")).toBe(`${SHA.slice(0, 12)}.png`);
    expect(links[0].getAttribute("aria-label")).toBe("Download transcript picture 1 of 2");
    expect(links[1].getAttribute("aria-label")).toBe("Download transcript picture 2 of 2");
    expect(links[0].getAttribute("href")).toMatch(/^blob:/);
    const media = requests.filter((u) => u.includes("/api/terms/media/")).length;
    fireEvent.click(links[0]);
    expect(requests.filter((u) => u.includes("/api/terms/media/")).length).toBe(media);
  });
});
