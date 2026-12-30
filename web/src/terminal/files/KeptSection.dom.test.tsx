// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const daemon = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
}));
import { toast } from "../../lib/toast";
import { until } from "../attach/attach.testkit";
import { FILE_CAP_MESSAGE, FILE_MAX_BYTES, type TransportRequest, type TransportResponse } from "./filesApi";
import { KEPT_KEY } from "./keptApi";
import { KeptSection, type KeptSectionProps } from "./KeptSection";
import { TermRailContext, type TermRailContextValue } from "../rail/context";
import { termRow } from "./filesTab.testkit";
import { resetRecent } from "./recentStore";
import { resetUploads, setUploadTransport } from "./uploadRunner";
import { clearDrafts } from "../drafts";

const TID = "t1";
const item = (n: number, over: Record<string, unknown> = {}) => ({
  id: `id${n}`,
  name: `file${n}.txt`,
  size: 1000 + n,
  kept_at: 1_700_000_000 - n * 60,
  term_id: "abcd1234",
  mime: "text/plain",
  sha256: "a".repeat(64),
  stub_rel: `u/f${n}.html`,
  indexed: n % 2 === 0,
  ...over,
});
const page = (items: unknown[], next: string | null = null, truncated?: boolean) => ({ items, next_cursor: next, kb: "files", ...(truncated ? { truncated } : {}) });
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const readBytes = (b: Blob): Promise<number[]> =>
  new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => resolve(Array.from(new Uint8Array(r.result as ArrayBuffer)));
    r.onerror = () => reject(r.error);
    r.readAsArrayBuffer(b);
  });
const flush = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 40; i += 1) await Promise.resolve();
  });
};

let fetchMock: ReturnType<typeof vi.fn>;
let routes: (url: string, init?: RequestInit) => Response | Promise<Response>;

function mount(qc = new QueryClient({ defaultOptions: { queries: { retry: false } } })) {
  return { qc, ...render(<QueryClientProvider client={qc}><KeptSection termId={TID} /></QueryClientProvider>) };
}
/** With what the tab knows around it. */
function mountWith(props: Partial<KeptSectionProps> = {}, ctx: Partial<TermRailContextValue> = {}) {
  const tree = (p: Partial<KeptSectionProps>) => (
    <TermRailContext.Provider value={{ termId: TID, harness: "claude", ...ctx }}>
      <KeptSection termId={TID} {...p} />
    </TermRailContext.Provider>
  );
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrap = (p: Partial<KeptSectionProps>) => <QueryClientProvider client={qc}>{tree(p)}</QueryClientProvider>;
  const r = render(wrap(props));
  return { ...r, again: (p: Partial<KeptSectionProps>) => r.rerender(wrap(p)) };
}
/** What the tab's Refresh does for this list. */
const refresh = (qc: QueryClient) => act(async () => qc.refetchQueries({ queryKey: KEPT_KEY, type: "active" }));
const listCalls = (): string[] => fetchMock.mock.calls.map((c) => String(c[0])).filter((u) => u.includes("/api/terms/files/kept"));

beforeEach(() => {
  daemon.identity = null;
  routes = () => json(200, page([]));
  fetchMock = vi.fn(async (u: string, init?: RequestInit) => routes(u, init));
  vi.stubGlobal("fetch", fetchMock);
});
afterEach(() => {
  cleanup();
  clearDrafts();
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("states", () => {
  it("empty, with the intent header on the list request", async () => {
    mount();
    await waitFor(() => screen.getByText("Nothing kept in kb yet"));
    const call = fetchMock.mock.calls[0];
    expect(String(call[0])).toBe("/api/terms/files/kept?limit=50");
    expect((call[1].headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
  });

  it("the typed not-configured refusal reads as not configured, with no retry", async () => {
    routes = () => json(409, { type: "urn:kb:errors:terminal-files-not-configured", detail: "no files corpus is configured ([terminal.files] kb)" });
    mount();
    await waitFor(() => screen.getByText("This kb has no place for files yet"));
    expect(screen.queryByText(/Use Refresh/)).toBeNull();
  });

  it("a daemon that said it has no files corpus is not asked, and there is nothing to filter", async () => {
    daemon.identity = { terminal: { files: null } };
    mount();
    expect(screen.getByText("This kb has no place for files yet")).toBeTruthy();
    expect(screen.queryByTestId("kept-filter")).toBeNull();
    await flush();
    expect(listCalls()).toEqual([]);
  });

  it("one that has a files corpus is asked", async () => {
    daemon.identity = { terminal: { files: { kb: "files" } } };
    mount();
    await waitFor(() => screen.getByText("Nothing kept in kb yet"));
    expect(listCalls()).toHaveLength(1);
  });

  it("any other failure is an honest error, and Refresh recovers", async () => {
    let fail = true;
    routes = () => (fail ? json(500, { detail: "boom" }) : json(200, page([item(1)])));
    const m = mount();
    await waitFor(() => screen.getByText("Could not list the kept files"));
    expect(screen.getByText("The server answered 500. Use Refresh to try again.")).toBeTruthy();
    fail = false;
    await refresh(m.qc);
    await waitFor(() => screen.getByText("file1.txt"));
  });
});

describe("rows", () => {
  it("lists rows in the server's order with size, time and the indexed mark", async () => {
    routes = () => json(200, page([item(1), item(2)]));
    mount();
    await waitFor(() => screen.getAllByTestId("kept-row"));
    const rows = screen.getAllByTestId("kept-row");
    expect(rows.map((r) => r.dataset.id)).toEqual(["id1", "id2"]);
    expect(rows[0].textContent).toContain("file1.txt");
    expect(rows[0].textContent).toContain("1001 B");
    expect(rows[0].textContent).not.toContain("content indexed");
    expect(rows[1].textContent).toContain("content indexed");
  });

  it("filters by name over the loaded rows, case-insensitively, and says when nothing matches", async () => {
    routes = () => json(200, page([item(1, { name: "Report.PDF" }), item(2, { name: "notes.txt" })]));
    mount();
    await waitFor(() => screen.getAllByTestId("kept-row"));
    fireEvent.change(screen.getByTestId("kept-filter"), { target: { value: "rePO" } });
    expect(screen.getAllByTestId("kept-row").map((r) => r.dataset.id)).toEqual(["id1"]);
    fireEvent.change(screen.getByTestId("kept-filter"), { target: { value: "zzz" } });
    expect(screen.queryAllByTestId("kept-row")).toHaveLength(0);
    screen.getByText("No kept file matches that name");
    fireEvent.change(screen.getByTestId("kept-filter"), { target: { value: "" } });
    expect(screen.getAllByTestId("kept-row")).toHaveLength(2);
  });

  it("Load more follows the cursor and appends; the button goes away at the end", async () => {
    routes = (u) => (u.includes("cursor=c1") ? json(200, page([item(3)])) : json(200, page([item(1), item(2)], "c1")));
    mount();
    await waitFor(() => screen.getAllByTestId("kept-row"));
    await act(async () => fireEvent.click(screen.getByTestId("kept-more")));
    await waitFor(() => expect(screen.getAllByTestId("kept-row")).toHaveLength(3));
    expect(listCalls()[1]).toBe("/api/terms/files/kept?limit=50&cursor=c1");
    expect(screen.queryByTestId("kept-more")).toBeNull();
  });

  it("Refresh refetches once and nothing polls", async () => {
    routes = () => json(200, page([item(1)]));
    const m = mount();
    await waitFor(() => screen.getByText("file1.txt"));
    expect(listCalls()).toHaveLength(1);
    await refresh(m.qc);
    await waitFor(() => expect(listCalls()).toHaveLength(2));
    await flush();
    expect(listCalls()).toHaveLength(2);
  });

  it("uses the one global query key and refetches when it is invalidated", async () => {
    routes = () => json(200, page([item(1)]));
    const m = mount();
    await waitFor(() => screen.getByText("file1.txt"));
    expect(m.qc.getQueryData(KEPT_KEY)).toBeTruthy();
    await act(async () => {
      await m.qc.invalidateQueries({ queryKey: KEPT_KEY });
    });
    await waitFor(() => expect(listCalls()).toHaveLength(2));
  });

  it("a hostile name stays a text node", async () => {
    routes = () => json(200, page([item(1, { name: "<img src=x onerror=alert(1)>‮.txt" })]));
    const { container } = mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("kept-row").textContent).toContain("<img src=x onerror=alert(1)>\\u{202e}.txt");
  });
});

describe("where a file came from", () => {
  const origins = (): Array<string | null> => screen.getAllByTestId("kept-origin").map((n) => n.textContent);

  it("says it on each row, and another session can be opened", async () => {
    routes = () =>
      json(200, page([item(1, { term_id: "t2", session_id: "s2" }), item(2, { term_id: TID, session_id: "s1" }), item(3, { term_id: "share" }), item(4)]));
    mountWith({ terms: [termRow(TID), termRow("t2", { harness: "omp", cwd: "/w/beta" })] }, { sid: "s1" });
    await waitFor(() => expect(origins()).toEqual(["From: omp · beta (t2) Session", "From: This session", "From: Shared from the phone", "From: An ended terminal"]));
    const link = screen.getByRole("link", { name: "Session" });
    expect(link.getAttribute("href")).toBe("/sessions/s2");
    expect((link as HTMLAnchorElement).target).toBe("_blank");
  });

  it("a session that is only guessed is not said to be this one", async () => {
    routes = () => json(200, page([item(1, { term_id: TID, session_id: "s1" })]));
    mountWith({ terms: [termRow(TID)] }, { sid: "s1", presumed: true });
    await waitFor(() => expect(origins()).toEqual(["From: This terminal Session"]));
  });
});

describe("beside the attached files", () => {
  const entry = (sha: string, name: string) => ({ name: `${sha.slice(0, 12)}-${name}`, kind: "file" as const, bytes: 1, mtime_unix: 1, hidden: false });
  const own = item(1, { term_id: TID, sha256: "1".repeat(64) });
  const other = item(2, { term_id: "t2", sha256: "1".repeat(64) });
  const heading = (): string | null => screen.getByRole("heading").textContent;
  const ids = (): Array<string | undefined> => screen.queryAllByTestId("kept-row").map((r) => r.dataset.id);

  it("a file that is attached here is not listed twice, and the heading says whose files these are", async () => {
    routes = () => json(200, page([own, other]));
    const m = mountWith({ attached: "wait" });
    await waitFor(() => expect(ids()).toEqual(["id2"]));
    m.again({ attached: [entry("1".repeat(64), "file1.txt")] });
    expect(ids()).toEqual(["id2"]);
    expect(heading()).toBe("Kept in kb, other sessions");
    // The attached files cannot be read: nothing may be missing.
    m.again({ attached: null });
    expect(ids()).toEqual(["id1", "id2"]);
    expect(heading()).toBe("Kept in kb, all sessions");
  });

  it("one that was kept from this terminal's folder is not among the attached: it stays, under the general heading", async () => {
    routes = () => json(200, page([own, other]));
    mountWith({ attached: [entry("2".repeat(64), "else.txt")] });
    await waitFor(() => expect(ids()).toEqual(["id1", "id2"]));
    expect(heading()).toBe("Kept in kb, all sessions");
  });

  it("when all there is stands above, it says that there is nothing from other sessions", async () => {
    routes = () => json(200, page([own]));
    mountWith({ attached: [entry("1".repeat(64), "file1.txt")] });
    await screen.findByText("No files from other sessions yet");
  });

  it("while there are older ones to load it does not say that there are none", async () => {
    routes = (u) => json(200, u.includes("cursor=") ? page([other]) : page([own], "c1"));
    mountWith({ attached: [entry("1".repeat(64), "file1.txt")] });
    await screen.findByText("The newest kept files are all from this terminal");
    expect(screen.queryByText("No files from other sessions yet")).toBeNull();
    fireEvent.click(screen.getByTestId("kept-more"));
    await waitFor(() => expect(ids()).toEqual(["id2"]));
  });

  it("five rows, then the rest; Load more comes after them", async () => {
    routes = () => json(200, page(Array.from({ length: 8 }, (_, i) => item(i)), "c1"));
    mountWith();
    await waitFor(() => expect(ids()).toHaveLength(5));
    expect(screen.queryByTestId("kept-more")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show 3 more kept files" }));
    expect(ids()).toHaveLength(8);
    expect(screen.getByTestId("kept-more")).toBeTruthy();
  });

  it("where nothing can be sent the button is off and says why; the download stays", async () => {
    routes = () => json(200, page([other]));
    mountWith({ blocked: "Not running." });
    const row = await screen.findByTestId("kept-row");
    const send = within(row).getByText("Send to this terminal") as HTMLButtonElement;
    expect([send.disabled, send.title]).toEqual([true, "Not running."]);
    expect((within(row).getByText("Download") as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("truncated list", () => {
  it("says the list shows the newest 1000 only when the first page is truncated", async () => {
    routes = () => json(200, page([item(1)], null, true));
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    expect(screen.getByTestId("kept-truncated").textContent).toBe("Showing the newest 1000 kept files");
  });

  it("has no caption on a small corpus", async () => {
    routes = () => json(200, page([item(1)]));
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    expect(screen.queryByTestId("kept-truncated")).toBeNull();
  });

  it("keeps the caption while Load more appends a page that omits the flag", async () => {
    routes = (u) => (u.includes("cursor=c1") ? json(200, page([item(3)])) : json(200, page([item(1), item(2)], "c1", true)));
    mount();
    await waitFor(() => screen.getAllByTestId("kept-row"));
    await act(async () => fireEvent.click(screen.getByTestId("kept-more")));
    await waitFor(() => expect(screen.getAllByTestId("kept-row")).toHaveLength(3));
    expect(screen.getByTestId("kept-truncated")).toBeTruthy();
  });
});

describe("actions", () => {
  it("Page in kb is the artifact permalink in a new tab with noreferrer", async () => {
    routes = () => json(200, page([item(1, { stub_rel: "u/my file.html" })]));
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    const a = within(screen.getByTestId("kept-row")).getByText("Page in kb") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe("/a/files/u/my%20file.html");
    expect(a.target).toBe("_blank");
    expect(a.rel).toContain("noreferrer");
  });

  it("Download fetches kept/{id} with the intent header and saves through a blob anchor", async () => {
    routes = (u) => (u.includes("/kept/") ? new Response(new Uint8Array([1, 2]), { status: 200, headers: { "Content-Length": "2" } }) : json(200, page([item(1)])));
    Object.assign(URL, { createObjectURL: vi.fn(() => "blob:k"), revokeObjectURL: vi.fn() });
    const aclick = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await act(async () => fireEvent.click(within(screen.getByTestId("kept-row")).getByText("Download")));
    await flush();
    const call = fetchMock.mock.calls.find((c) => String(c[0]).includes("/kept/"))!;
    expect(call[0]).toBe("/api/terms/t1/kept/id1");
    expect((call[1].headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
    expect(aclick).toHaveBeenCalledTimes(1);
    delete (URL as unknown as Record<string, unknown>).createObjectURL;
    delete (URL as unknown as Record<string, unknown>).revokeObjectURL;
  });
});

describe("send to this terminal", () => {
  const BYTES = new Uint8Array([104, 105, 33]);
  const stored = (name: string, path: string) => ({
    path,
    name,
    bytes: 3,
    kind: "other",
    sha256: "b".repeat(64),
    mime: null,
    kb: { status: "stored", reason: null, id: "id1", stub_rel: "u/f1.html", created: false, inlined: null },
  });
  const okRes = (body: unknown): TransportResponse => ({ status: 200, statusText: "OK", text: JSON.stringify(body) });
  const sendBtn = (): HTMLElement => within(screen.getByTestId("kept-row")).getByText("Send to this terminal");
  const click = async (el: HTMLElement): Promise<void> => {
    await act(async () => fireEvent.click(el));
    await flush();
  };
  const withBlob = (over: Record<string, unknown> = {}) => {
    routes = (u) => (u.includes("/kept/") ? new Response(BYTES, { status: 200 }) : json(200, page([item(1, over)])));
  };

  it("fetches the original, uploads it into this terminal with index off, then writes it on the prompt", async () => {
    withBlob({ name: "my file.txt", mime: "text/plain" });
    const seen: TransportRequest[] = [];
    setUploadTransport(async (req) => {
      seen.push(req);
      return okRes(stored("my file.txt", "/run/up/my file.txt"));
    });
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    const kept = fetchMock.mock.calls.find((c) => String(c[0]).includes("/kept/"))!;
    expect(kept[0]).toBe("/api/terms/t1/kept/id1");
    expect((kept[1].headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
    expect(seen).toHaveLength(1);
    expect(seen[0].url).toBe("/api/terms/t1/files?name=my%20file.txt");
    expect(seen[0].url).not.toContain("index=1");
    expect(seen[0].headers["X-Kb-Intent"]).toBe("terminal");
    expect(await readBytes(seen[0].body)).toEqual(Array.from(BYTES));
    // Re-sending never hits the keep route.
    expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith("/files/keep"))).toBe(false);
    expect(screen.getByTestId("kept-runner-path").textContent).toBe("/run/up/my file.txt");
    // Written without a press, one line, no Enter; here for a program that is not known, so as a shell reads it.
    const pastes = (): unknown[] => fetchMock.mock.calls.filter((c) => String(c[0]).endsWith("/paste")).map((c) => JSON.parse((c[1] as RequestInit).body as string));
    await until(() => expect(pastes()).toEqual([{ text: "'/run/up/my file.txt' " }]));
    await until(() => expect((sendBtn() as HTMLButtonElement).disabled).toBe(false));
    await click(within(screen.getByTestId("kept-sent")).getByText("Put on the prompt"));
    await until(() => expect(pastes()).toHaveLength(2));
  });

  it("a kept file over the cap says so and sends no request", async () => {
    withBlob({ size: FILE_MAX_BYTES + 1 });
    const transport = vi.fn();
    setUploadTransport(transport);
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    expect(screen.getByTestId("kept-send-error").textContent).toBe(FILE_CAP_MESSAGE);
    expect(fetchMock.mock.calls.some((c) => String(c[0]).includes("/kept/"))).toBe(false);
    expect(transport).not.toHaveBeenCalled();
  });

  it("a typed upload refusal is shown on the row and toasted", async () => {
    withBlob();
    setUploadTransport(async () => ({
      status: 413,
      statusText: "Too Large",
      text: JSON.stringify({ type: "urn:kb:errors:terminal-upload-quota", detail: "x" }),
    }));
    const err = vi.spyOn(toast, "err");
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    expect(screen.getByTestId("kept-send-error").textContent).toMatch(/Upload area is full/);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/file1\.txt: Upload area is full/));
    expect(screen.queryByTestId("kept-sent")).toBeNull();
  });

  it("a missing original (404) is reported and nothing is uploaded", async () => {
    routes = (u) => (u.includes("/kept/") ? json(404, { type: "urn:kb:errors:terminal-not-found", detail: "no such kept file" }) : json(200, page([item(1)])));
    const transport = vi.fn();
    setUploadTransport(transport);
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    expect(screen.getByTestId("kept-send-error").textContent).toBe("no such kept file");
    expect(transport).not.toHaveBeenCalled();
  });

  it("the bytes are not kept in the query cache", async () => {
    withBlob();
    setUploadTransport(async () => okRes(stored("file1.txt", "/run/up/file1.txt")));
    const m = mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    const cached = JSON.stringify(m.qc.getQueryCache().getAll().map((q) => q.state.data));
    expect(cached).not.toContain("104,105,33");
    expect(m.qc.getQueryCache().getAll().every((q) => JSON.stringify(q.queryKey) === JSON.stringify(KEPT_KEY))).toBe(true);
  });

  const upKey = ["term", "files", TID, "up"];
  const spyInvalidate = (qc: QueryClient) => vi.spyOn(qc, "invalidateQueries");
  const invalidatedUp = (spy: ReturnType<typeof spyInvalidate>): boolean => spy.mock.calls.some((c) => JSON.stringify((c[0] as { queryKey: unknown }).queryKey) === JSON.stringify(upKey));

  it("a successful send refreshes the up/ listing", async () => {
    withBlob();
    setUploadTransport(async () => okRes(stored("file1.txt", "/run/up/file1.txt")));
    const m = mount();
    const spy = spyInvalidate(m.qc);
    await waitFor(() => screen.getByTestId("kept-row"));
    expect(invalidatedUp(spy)).toBe(false);
    await click(sendBtn());
    screen.getByTestId("kept-sent");
    expect(invalidatedUp(spy)).toBe(true);
  });

  it("a failed send does not refresh the up/ listing, and toasts plus alerts", async () => {
    routes = (u) => (u.includes("/kept/") ? json(500, { detail: "boom" }) : json(200, page([item(1)])));
    const transport = vi.fn();
    setUploadTransport(transport);
    const err = vi.spyOn(toast, "err");
    const m = mount();
    const spy = spyInvalidate(m.qc);
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    expect(screen.getByTestId("kept-send-error").getAttribute("role")).toBe("alert");
    expect(err).toHaveBeenCalledTimes(1);
    expect(invalidatedUp(spy)).toBe(false);
    expect(screen.queryByText("Cancel")).toBeNull();
  });

  it("Cancel aborts the in-flight upload, clears busy, says so quietly and refreshes up/", async () => {
    withBlob();
    let signal: AbortSignal | undefined;
    setUploadTransport(
      (req) =>
        new Promise((_resolve, reject) => {
          signal = req.signal;
          req.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")), { once: true });
        }),
    );
    const err = vi.spyOn(toast, "err");
    const m = mount();
    const spy = spyInvalidate(m.qc);
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    expect((sendBtn() as HTMLButtonElement).disabled).toBe(true);
    const cancel = within(screen.getByTestId("kept-row")).getByText("Cancel");
    expect(cancel.getAttribute("data-act")).toBe("kept-send-cancel");
    await click(cancel);
    expect(signal?.aborted).toBe(true);
    expect(screen.getByTestId("kept-send-cancelled").textContent).toBe("Send cancelled. The file may already be in up/.");
    expect((sendBtn() as HTMLButtonElement).disabled).toBe(false);
    expect(within(screen.getByTestId("kept-row")).queryByText("Cancel")).toBeNull();
    expect(err).not.toHaveBeenCalled();
    expect(screen.queryByTestId("kept-send-error")).toBeNull();
    expect(invalidatedUp(spy)).toBe(true);
  });

  it("a Cancel that lost the race: the stored file is shown, and nothing is written on the prompt", async () => {
    withBlob();
    let land: () => void = () => {};
    setUploadTransport(() => new Promise((resolve) => (land = () => resolve(okRes(stored("file1.txt", "/run/up/file1.txt"))))));
    mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    await click(within(screen.getByTestId("kept-row")).getByText("Cancel"));
    land();
    await until(() => expect(screen.getByTestId("kept-sent")).toBeTruthy());
    await until(() => expect((sendBtn() as HTMLButtonElement).disabled).toBe(false));
    expect(fetchMock.mock.calls.map((c) => String(c[0])).filter((u) => u.endsWith("/paste"))).toEqual([]);
  });

  it("unmounting aborts the in-flight send", async () => {
    withBlob();
    let signal: AbortSignal | undefined;
    setUploadTransport(
      (req) =>
        new Promise((_resolve, reject) => {
          signal = req.signal;
          req.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")), { once: true });
        }),
    );
    const err = vi.spyOn(toast, "err");
    const m = mount();
    await waitFor(() => screen.getByTestId("kept-row"));
    await click(sendBtn());
    expect(signal?.aborted).toBe(false);
    m.unmount();
    await flush();
    expect(signal?.aborted).toBe(true);
    expect(err).not.toHaveBeenCalled();
  });
});
