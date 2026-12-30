// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
const focus = vi.hoisted(() => ({ askFocus: vi.fn() }));
vi.mock("../focusIntent", async (orig) => ({ ...(await orig<typeof import("../focusIntent")>()), askFocus: focus.askFocus }));
const daemon = vi.hoisted(() => ({ identity: null as unknown }));
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof import("../../hooks/useArtifactHost")>()),
  knownIdentity: () => daemon.identity,
}));
import { toast } from "../../lib/toast";
import { idle, until } from "../attach/attach.testkit";
import { TermRailContext } from "../rail/context";
import { FilesRail } from "./FilesRail";
import { FILE_MAX_BYTES, type TransportRequest, type TransportResponse } from "./filesApi";
import { noteAttached, useJustAttached } from "./justAttachedStore";
import { resetRecent } from "./recentStore";
import { resetUploads, setUploadTransport } from "./uploadRunner";
import { clearDrafts, useDraft } from "../drafts";
import { fakeDt } from "../upload.testkit";
import { termRow } from "./filesTab.testkit";

const TID = "t1";
const kbOf = (over: Record<string, unknown> = {}) => ({ status: "stored", reason: null, id: "id1", stub_rel: "files/a.html", created: true, inlined: false, ...over });
const answer = (name: string, kb = kbOf()) => ({ path: `/run/up/${name}`, name, bytes: 3, kind: "other", sha256: `sha-${name}`, mime: null, kb });
const ok = (body: unknown): TransportResponse => ({ status: 200, statusText: "OK", text: JSON.stringify(body) });
const file = (name: string, size = 3): File => new File([new Uint8Array(size)], name, { type: "application/pdf" });
const ls = (dir: string, entries: unknown[], over: Record<string, unknown> = {}) => ({ root: "cwd", dir, entries, truncated: false, skipped: 0, ...over });
const ent = (name: string, kind = "file", over: Record<string, unknown> = {}) => ({ name, kind, bytes: 12, mtime_unix: 1_700_000_000, hidden: false, ...over });
const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

let fetchMock: ReturnType<typeof vi.fn>;
let routes: (url: string, init?: RequestInit) => Response | Promise<Response>;
/** The folder of what is attached to the terminal; there is none before the first file. */
let up: (url: string) => Response;
/** The rows of `GET /api/terms`. */
let terms: unknown[];
const noFolder = (): Response => json(404, { type: "urn:kb:errors:terminal-not-found", detail: "no such file or directory" });
/** What the runner calls a file. */
const PRE = "0123456789ab-";
const lsCalls = (root = "cwd"): string[] => fetchMock.mock.calls.map((c) => String(c[0])).filter((u) => u.includes(`/ls?root=${root}`));

/** The texts of every paste so far. */
const texts = (): string[] =>
  fetchMock.mock.calls.filter((c) => String(c[0]).endsWith("/paste")).map((c) => (JSON.parse((c[1] as RequestInit).body as string) as { text: string }).text);

function mount(qc = new QueryClient({ defaultOptions: { queries: { retry: false } } }), harness = "claude") {
  const ui = (
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: TID, harness }}>
        <FilesRail />
      </TermRailContext.Provider>
    </QueryClientProvider>
  );
  const r = render(ui);
  return { ...r, qc, remount: () => { r.unmount(); return render(ui); } };
}

const openFold = (name: "browse" | "addtext"): void => {
  const fold = screen.getByTestId(`files-fold-${name}`);
  if (!fold.hasAttribute("open")) fireEvent.click(fold.querySelector("summary")!);
};
/** The tab with Browse folders open. */
const mountBrowse: typeof mount = (...args) => {
  const m = mount(...args);
  openFold("browse");
  return m;
};

const flush = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 40; i += 1) await Promise.resolve();
  });
};
const pick = async (...files: File[]): Promise<void> => {
  const input = screen.getByTestId("files-input") as HTMLInputElement;
  Object.defineProperty(input, "files", { value: files, configurable: true });
  await act(async () => {
    fireEvent.change(input);
  });
  await flush();
};

beforeEach(() => {
  focus.askFocus.mockClear();
  routes = (u) => (u.includes("/ls?") ? json(200, ls("/w", [])) : json(200, {}));
  fetchMock = vi.fn(async (u: string, init?: RequestInit) => routes(u, init));
  up = noFolder;
  terms = [];
  daemon.identity = null;
  // FILERECENT: "Changed in this folder" reads `ls?recent=1` (covered in
  // AgentRecentSection.dom.test.tsx); here it answers an empty list and stays
  // out of `fetchMock`, and so does the list of terminals.
  vi.stubGlobal("fetch", async (u: string, init?: RequestInit) => {
    if (String(u).includes("/ls?recent=1")) return json(200, { since_unix: 0, entries: [], truncated: false, skipped: 0 });
    if (String(u).endsWith("/api/terms")) return json(200, { terms });
    if (String(u).includes("/ls?root=up")) {
      void (fetchMock as unknown as (u: string) => unknown)(u);
      return up(String(u));
    }
    return (fetchMock as unknown as (u: string, init?: RequestInit) => Promise<Response>)(u, init);
  });
});
afterEach(() => {
  cleanup();
  clearDrafts();
  globalThis.localStorage.clear();
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the picture that was just attached", () => {
  it.each(["claude", "omp"])("with %s opening the tab ends its card; one that comes while the tab is open has a card", async (harness) => {
    const { result } = renderHook(() => useJustAttached(TID));
    act(() => noteAttached(TID, [{ path: `/up/${PRE}a.png`, bytes: 3 }]));
    expect(result.current?.name).toBe("a.png");
    mount(undefined, harness);
    expect(result.current).toBeNull();
    act(() => noteAttached(TID, [{ path: `/up/${PRE}b.png`, bytes: 3 }]));
    await flush();
    expect(result.current?.name).toBe("b.png");
  });
});

describe("the tab", () => {
  const TERM_LINE = "This terminal is not running. Its folder and uploads can be read again after it is resumed. Files kept in kb are below.";
  /** The sections in their order, by what heads them. */
  const parts = (): Array<string | null> => [...screen.getByTestId("files-rail").querySelectorAll("h3, summary")].map((n) => n.textContent);
  const keptItem = (id: string, term_id: string, sha: string) => ({ id, name: `${id}.txt`, size: 1, kept_at: 1_700_000_000, term_id, mime: null, sha256: sha, stub_rel: `u/${id}.html`, indexed: false });

  it.each([
    ["claude", []],
    ["bash", []],
    ["omp", ["Pictures in the conversation"]],
  ])("with %s its parts are in this order, the last two closed", async (harness, pictures) => {
    mount(undefined, harness);
    await screen.findByText("Nothing kept in kb yet");
    expect(parts()).toEqual([
      "Upload files",
      "Shown by this session",
      "Changed in this folder",
      "Attached to this terminal",
      ...pictures,
      "Kept in kb, other sessions",
      "Browse folders",
      "Add link or text",
    ]);
    expect(screen.queryByTestId("files-entry")).toBeNull();
    expect(screen.queryByTestId("files-addtext")).toBeNull();
  });

  it("a closed Browse folders reads no folder; it does once it is opened", async () => {
    mount();
    await screen.findByText("Nothing kept in kb yet");
    await idle();
    expect(lsCalls()).toEqual([]);
    openFold("browse");
    await waitFor(() => expect(lsCalls()).toHaveLength(1));
    fireEvent.click(screen.getByText("Browse folders"));
    expect(screen.queryByTestId("files-crumbs")).toBeNull();
  });

  it("Browse folders is where it was left after the tab was away", async () => {
    routes = (u) => {
      const q = new URL(u, "http://x").searchParams;
      if (!u.includes("/ls?")) return json(200, {});
      return json(200, ls("/x", q.get("path") === "sub" ? [ent("deep.txt")] : [ent("sub", "dir")], { browse_roots: [{ index: 0, label: "reports" }] }));
    };
    const m = mountBrowse();
    fireEvent.click(await screen.findByTestId("files-root-browse-0"));
    await waitFor(() => expect(lsCalls("browse:0")).toHaveLength(1));
    fireEvent.click(await screen.findByText("sub/"));
    await screen.findByText("deep.txt");
    m.unmount();
    mount();
    await screen.findByText("deep.txt");
    expect(lsCalls("browse:0").at(-1)).toBe("/api/terms/t1/ls?root=browse:0&path=sub");
    expect(screen.getByTestId("files-root-browse-0").getAttribute("aria-pressed")).toBe("true");
    // Up one level, one step at a time.
    fireEvent.click(screen.getByText("Up one level"));
    await screen.findByText("sub/");
    expect(screen.queryByText("Up one level")).toBeNull();
  });

  it("a remembered place that is none is the project folder", async () => {
    const { result } = renderHook(() => useDraft(TID, "files-browse-root"));
    act(() => result.current[1]("browse:x"));
    mountBrowse();
    await waitFor(() => expect(lsCalls()).toEqual(["/api/terms/t1/ls?root=cwd&path="]));
    expect(screen.getByTestId("files-root-cwd").getAttribute("aria-pressed")).toBe("true");
  });

  it.each([{ pane_dead: true }, { stale: true }])("a terminal that does not run (%j) is asked nothing: one line, and what kb keeps", async (over) => {
    terms = [termRow(TID, over)];
    routes = (u) => (u.includes("/files/kept") ? json(200, { items: [keptItem("own", TID, "a".repeat(64))], next_cursor: null, kb: "files" }) : json(200, {}));
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    // As the page has it: the terminals are known before the tab is opened.
    qc.setQueryData(["terms"], terms);
    mount(qc);
    expect((await screen.findByTestId("files-not-running")).textContent).toBe(TERM_LINE);
    await screen.findByTestId("kept-row");
    expect(parts()).toEqual(["Shown by this session", "Kept in kb, all sessions"]);
    expect((screen.getByText("Send to this terminal") as HTMLButtonElement).disabled).toBe(true);
    await idle();
    expect(fetchMock.mock.calls.map((c) => String(c[0])).filter((u) => u.includes(`/api/terms/${TID}/`))).toEqual([]);
    const transport = vi.fn();
    setUploadTransport(transport);
    const err = vi.spyOn(toast, "err");
    await act(async () => {
      fireEvent.drop(screen.getByTestId("files-rail"), { dataTransfer: { types: ["Files"], files: [file("d.pdf")] } });
    });
    expect(err).toHaveBeenCalledWith(TERM_LINE);
    expect(transport).not.toHaveBeenCalled();
  });

  it("a file that is attached here is not listed again among the kept; with no listing it is", async () => {
    const sha = "0123456789ab".padEnd(64, "0");
    routes = (u) => (u.includes("/files/kept") ? json(200, { items: [keptItem("own", TID, sha), keptItem("else", "t2", sha)], next_cursor: null, kb: "files" }) : json(200, ls("/w", [])));
    up = () => json(200, ls("/run/up", [ent(`${PRE}own.txt`)]));
    const ids = (): Array<string | undefined> => screen.queryAllByTestId("kept-row").map((r) => r.dataset.id);
    mount();
    await screen.findByTestId("attached-row");
    await waitFor(() => expect(ids()).toEqual(["else"]));
    expect(screen.getByRole("heading", { name: "Kept in kb, other sessions" })).toBeTruthy();
    cleanup();
    up = () => json(503, { detail: "away" });
    mount();
    await waitFor(() => expect(ids()).toEqual(["own", "else"]));
    expect(screen.getByRole("heading", { name: "Kept in kb, all sessions" })).toBeTruthy();
  });

  it("Refresh asks once more for each list that is shown, and for no other", async () => {
    mount();
    await screen.findByText("Nothing kept in kb yet");
    await screen.findByText("Nothing attached yet.");
    const kept = (): number => fetchMock.mock.calls.filter((c) => String(c[0]).includes("/files/kept")).length;
    expect([kept(), lsCalls("up").length]).toEqual([1, 1]);
    await act(async () => fireEvent.click(screen.getByTestId("files-refresh-all")));
    await waitFor(() => expect([kept(), lsCalls("up").length]).toEqual([2, 2]));
    await idle();
    expect([kept(), lsCalls("up").length, lsCalls().length]).toEqual([2, 2, 0]);
  });

  it("without a place for files in kb nothing is said to be kept or made searchable", () => {
    daemon.identity = { terminal: { files: null } };
    mount();
    expect(screen.queryByTestId("files-index")).toBeNull();
    expect(screen.getByText("Goes on the prompt, never with Enter. Up to 32 MiB each.")).toBeTruthy();
    expect(screen.getByText("This kb has no place for files yet")).toBeTruthy();
  });
});

describe("upload", () => {
  it("queues files one at a time with per-file progress, then shows each result", async () => {
    const gates: Array<(r: TransportResponse) => void> = [];
    const seen: TransportRequest[] = [];
    setUploadTransport((req) => {
      seen.push(req);
      req.onProgress?.(1, 3);
      return new Promise((res) => gates.push(res));
    });
    mount();
    await pick(file("a.pdf"), file("b.json"));
    expect(seen).toHaveLength(1);
    const rows = screen.getAllByTestId("files-upload-row");
    expect(rows[0].dataset.status).toBe("uploading");
    expect(rows[1].dataset.status).toBe("queued");
    expect(within(rows[0]).getByTestId("files-progress")).toHaveProperty("value", 33);
    await act(async () => gates[0](ok(answer("a.pdf"))));
    await flush();
    expect(seen).toHaveLength(2);
    expect(seen[0].url).toContain("name=a.pdf");
    expect(seen[1].url).toContain("name=b.json");
    await act(async () => gates[1](ok(answer("b.json"))));
    await flush();
    expect(screen.getAllByTestId("files-upload-row").map((r) => r.textContent)).toEqual(["a.pdfuploaded", "b.jsonuploaded"]);
  });

  it("uploads start with the index box ticked (index=1) and unticking drops it", async () => {
    const urls: string[] = [];
    setUploadTransport(async (req) => (urls.push(req.url), ok(answer("a.pdf"))));
    mount();
    expect((screen.getByTestId("files-index") as HTMLInputElement).checked).toBe(true);
    expect(screen.getByLabelText("Make the text searchable in kb")).toBe(screen.getByTestId("files-index"));
    expect(screen.getByText("Goes on the prompt, never with Enter. Up to 32 MiB each. A copy is kept in kb.")).toBeTruthy();
    await pick(file("a.pdf"));
    fireEvent.click(screen.getByTestId("files-index"));
    await pick(file("b.pdf"));
    expect(urls[0]).toContain("index=1");
    expect(urls[1]).not.toContain("index=1");
  });

  it("a drop on the rail follows the index box, ticked or not", async () => {
    const urls: string[] = [];
    setUploadTransport(async (req) => (urls.push(req.url), ok(answer("a.pdf"))));
    mount();
    const drop = async (): Promise<void> => {
      await act(async () => {
        fireEvent.drop(screen.getByTestId("files-rail"), { dataTransfer: { types: ["Files"], files: [file("d.pdf")] } });
      });
      await flush();
    };
    await drop();
    fireEvent.click(screen.getByTestId("files-index"));
    await drop();
    expect(urls[0]).toContain("index=1");
    expect(urls[1]).not.toContain("index=1");
  });

  it("the Keep index box still starts unchecked on an empty localStorage", async () => {
    mountBrowse();
    expect((screen.getByTestId("files-keep-index") as HTMLInputElement).checked).toBe(false);
  });

  it("cancelling the in-flight file aborts it, shows cancelled, and the next file still goes", async () => {
    const signals: AbortSignal[] = [];
    setUploadTransport((req) => {
      signals.push(req.signal!);
      if (signals.length === 2) return Promise.resolve(ok(answer("b.json")));
      return new Promise((_, rej) => req.signal!.addEventListener("abort", () => rej(new DOMException("aborted", "AbortError"))));
    });
    const err = vi.spyOn(toast, "err");
    mount();
    await pick(file("a.pdf"), file("b.json"));
    await act(async () => fireEvent.click(within(screen.getAllByTestId("files-upload-row")[0]).getByText("Cancel")));
    await flush();
    expect(signals[0].aborted).toBe(true);
    expect(screen.getByTestId("files-cancelled").textContent).toBe("cancelled");
    expect(screen.getAllByTestId("files-upload-row")[1].dataset.status).toBe("done");
    expect(err).not.toHaveBeenCalled();
  });

  it("cancel then the request still resolves: the row is done + late", async () => {
    let gate!: (r: TransportResponse) => void;
    setUploadTransport(() => new Promise((res) => (gate = res)));
    mount();
    await pick(file("a.pdf"));
    await act(async () => fireEvent.click(within(screen.getAllByTestId("files-upload-row")[0]).getByText("Cancel")));
    expect(screen.getAllByTestId("files-upload-row")[0].dataset.status).toBe("cancelled");
    await act(async () => gate(ok(answer("a.pdf"))));
    await flush();
    const row = screen.getAllByTestId("files-upload-row")[0];
    expect(row.dataset.status).toBe("done");
    expect(screen.queryByTestId("files-cancelled")).toBeNull();
    expect(within(row).getByTestId("files-late").textContent).toBe("Cancelled too late: the file was stored.");
  });

  it("cancel then a real abort: cancelled; once every byte was sent it may be stored, and is not offered again", async () => {
    const sig: AbortSignal[] = [];
    const prog: Array<(l: number, t: number) => void> = [];
    setUploadTransport((req) => {
      sig.push(req.signal!);
      prog.push(req.onProgress!);
      return new Promise((_, rej) => req.signal!.addEventListener("abort", () => rej(new DOMException("aborted", "AbortError"))));
    });
    mount();
    await pick(file("a.pdf", 10), file("b.pdf", 10));
    await act(async () => prog[0](4, 10));
    await act(async () => fireEvent.click(within(screen.getAllByTestId("files-upload-row")[0]).getByText("Cancel")));
    await flush();
    await act(async () => prog[1](10, 10));
    await act(async () => fireEvent.click(within(screen.getAllByTestId("files-upload-row")[1]).getByText("Cancel")));
    await flush();
    const rows = screen.getAllByTestId("files-upload-row");
    expect(rows.map((r) => r.dataset.status)).toEqual(["cancelled", "cancelled"]);
    expect(within(rows[0]).queryByTestId("files-cancelled-maybe")).toBeNull();
    expect(within(rows[1]).getByTestId("files-cancelled-maybe").textContent).toMatch(/may still have been stored; check the attached files/);
    expect(within(rows[0]).getByText("Try again")).toBeTruthy();
    expect(within(rows[1]).queryByText("Try again")).toBeNull();
  });

  it("a server error shows on the row AND as a toast, and later files still go", async () => {
    let n = 0;
    setUploadTransport(async () =>
      ++n === 1
        ? { status: 413, statusText: "x", text: JSON.stringify({ type: "urn:kb:errors:terminal-upload-quota", detail: "q" }) }
        : ok(answer("b.json")),
    );
    const err = vi.spyOn(toast, "err");
    mount();
    await pick(file("a.pdf"), file("b.json"));
    expect(screen.getByTestId("files-row-error").textContent).toMatch(/Upload area is full/);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/a\.pdf: Upload area is full/));
    expect(screen.getAllByTestId("files-upload-row")[1].dataset.status).toBe("done");
  });

  it("refuses an oversize or empty file with a toast and no request", async () => {
    const transport = vi.fn();
    setUploadTransport(transport);
    const err = vi.spyOn(toast, "err");
    mount();
    await pick({ name: "big.bin", size: FILE_MAX_BYTES + 1, type: "" } as File, file("empty.txt", 0));
    expect(transport).not.toHaveBeenCalled();
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/big\.bin: Over the 32 MiB/));
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/empty\.txt: That file is empty/));
    expect(screen.queryAllByTestId("files-upload-row")).toHaveLength(0);
  });

  it("a drop on the tab queues the files", async () => {
    const urls: string[] = [];
    setUploadTransport(async (req) => (urls.push(req.url), ok(answer("d.txt"))));
    mount();
    const rail = screen.getByTestId("files-rail");
    const dt = { types: ["Files"], files: [file("d.txt")] };
    await act(async () => {
      fireEvent.dragOver(rail, { dataTransfer: dt });
    });
    expect(rail.dataset.dragover).toBe("1");
    await act(async () => {
      fireEvent.drop(rail, { dataTransfer: dt });
    });
    await flush();
    expect(urls).toHaveLength(1);
    expect(rail.dataset.dragover).toBe("0");
  });

  it("Put on the prompt posts {text} only, single line, no Enter; a refusal is toast.err with the server's detail", async () => {
    up = () => json(200, ls("/run/up", [ent(`${PRE}a.pdf`)]));
    mount();
    const row = await screen.findByTestId("attached-row");
    await act(async () => fireEvent.click(within(row).getByText("Put on the prompt")));
    await until(() => expect(texts()).toEqual([`@/run/up/${PRE}a.pdf `]));
    for (const c of fetchMock.mock.calls.filter((x) => String(x[0]).endsWith("/paste"))) expect(Object.keys(JSON.parse(c[1].body as string))).toEqual(["text"]);
    await idle();
    routes = (u) => (u.endsWith("/paste") ? json(409, { detail: "session is blocked" }) : json(200, ls("/w", [])));
    const err = vi.spyOn(toast, "err");
    await act(async () => fireEvent.click(within(row).getByText("Put on the prompt")));
    await flush();
    await until(() => expect(err).toHaveBeenCalledWith("Uploaded, but not written on the prompt: session is blocked", expect.objectContaining({ label: "Try again" })));
  });

  it("Try again sends the same file with the same choice and writes it on the prompt", async () => {
    const urls: string[] = [];
    const bodies: Blob[] = [];
    setUploadTransport(async (req) => {
      urls.push(req.url);
      bodies.push(req.body);
      return urls.length === 1 ? { status: 503, statusText: "x", text: "{}" } : ok(answer("a.pdf"));
    });
    mount();
    fireEvent.click(screen.getByTestId("files-index"));
    await pick(file("a.pdf"));
    expect(screen.getByTestId("files-row-error")).toBeTruthy();
    expect(texts()).toEqual([]);
    await act(async () => fireEvent.click(screen.getByText("Try again")));
    await until(() => expect(texts()).toEqual(["/run/up/a.pdf "]));
    expect(urls[1]).toBe(urls[0]);
    expect(urls[1]).not.toContain("index=1");
    expect(bodies[1]).toBe(bodies[0]);
    expect(screen.getAllByTestId("files-upload-row").map((r) => r.dataset.status)).toEqual(["done"]);
    expect(screen.queryByText("Try again")).toBeNull();
  });

  it("an upload is written on the prompt in the agent's form, keeps its copy in kb, and gives the terminal the keyboard", async () => {
    const urls: string[] = [];
    setUploadTransport(async (req) => {
      urls.push(req.url);
      const name = new URL(req.url, "http://x").searchParams.get("name")!;
      return ok({ ...answer(name), kind: name.endsWith(".png") ? "image" : "text" });
    });
    const said = vi.spyOn(toast, "ok");
    mount();
    await pick(new File(["x"], "n.txt", { type: "text/plain" }), new File(["x"], "p.png", { type: "image/png" }));
    await until(() => expect(texts()).toEqual(["/run/up/p.png ", "@/run/up/n.txt "]));
    // Unlike a picture that is pasted: here kb keeps it.
    expect(urls.some((u) => u.includes("keep=0"))).toBe(false);
    await until(() => expect(said).toHaveBeenCalledWith("2 files are on the prompt. Type your message, then send. A copy is kept in kb."));
    expect(focus.askFocus).toHaveBeenCalledWith(TID);
  });

  it("on the phone the sheet closes once the file is written, and nothing asks for the keyboard", async () => {
    const onPasted = vi.fn();
    let release!: (r: TransportResponse) => void;
    setUploadTransport(() => new Promise((res) => (release = res)));
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <TermRailContext.Provider value={{ termId: TID, harness: "claude", onPasted }}>
          <FilesRail />
        </TermRailContext.Provider>
      </QueryClientProvider>,
    );
    await pick(file("a.pdf"));
    expect(onPasted).not.toHaveBeenCalled();
    release(ok(answer("a.pdf")));
    await until(() => expect(onPasted).toHaveBeenCalledTimes(1));
    expect(texts()).toHaveLength(1);
    expect(focus.askFocus).not.toHaveBeenCalled();
  });

  it("a folder dropped on the tab is named; nothing is sent for it", async () => {
    const transport = vi.fn();
    setUploadTransport(transport);
    const err = vi.spyOn(toast, "err");
    mount();
    await act(async () => {
      fireEvent.drop(screen.getByTestId("files-rail"), { dataTransfer: fakeDt({ types: ["Files"], folders: ["src"] }) });
    });
    expect(err).toHaveBeenCalledWith("src is a folder. Choose its files, or send a zip.");
    expect(transport).not.toHaveBeenCalled();
  });

  it("refuses to paste a path with a line break (no request)", async () => {
    setUploadTransport(async () => ok({ ...answer("a.pdf"), path: "/run/up/a\nb" }));
    const err = vi.spyOn(toast, "err");
    mount();
    await pick(file("a.pdf"));
    await until(() => expect(err).toHaveBeenCalled());
    expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith("/paste"))).toBe(false);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/line break/));
  });

  it("a row says one line, and more only when kb did not keep the file", async () => {
    const no = (reason: string, status = "skipped") => kbOf({ status, reason, stub_rel: null, id: null });
    const kbs = [kbOf(), no("quota"), no("not-configured"), no("disk", "failed"), no("not-asked")];
    let i = 0;
    setUploadTransport(async () => ok(answer(`f${i}.txt`, kbs[i++])));
    mount();
    await pick(...kbs.map((_, n) => file(`f${n}.txt`)));
    expect(screen.getAllByTestId("files-upload-row").map((r) => r.textContent)).toEqual([
      "f0.txtuploaded",
      "f1.txtuploadedOnly in this terminal: kb has no room for more files",
      "f2.txtuploadedOnly in this terminal: this kb has no place for files yet",
      "f3.txtuploadedOnly in this terminal: kb could not keep it",
      "f4.txtuploaded",
    ]);
  });

  it("an upload stays listed after a remount, read from the terminal, with no web storage", async () => {
    const ls1 = vi.spyOn(Storage.prototype, "setItem");
    setUploadTransport(async () => {
      up = () => json(200, ls("/run/up", [ent(`${PRE}a.pdf`)]));
      return ok(answer("a.pdf"));
    });
    const m = mount();
    await screen.findByText("Nothing attached yet.");
    await pick(file("a.pdf"));
    await screen.findByTestId("attached-row");
    m.unmount();
    resetUploads();
    mount();
    expect((await screen.findByTestId("attached-row")).textContent).toContain("a.pdf");
    expect(ls1).not.toHaveBeenCalled();
    expect(localStorage.length + sessionStorage.length).toBe(0);
  });
});

describe("paste quoting", () => {
  it("single-quotes a path with a space, a quote or $(...) and never sends Enter", async () => {
    const r = { ...answer("a.pdf"), path: "/run/up/it's $(touch x).pdf" };
    setUploadTransport(async () => ok(r));
    // A shell; an agent gets the path as it is.
    mount(undefined, "bash");
    await pick(file("a.pdf"));
    await until(() => expect(texts()).toHaveLength(1));
    const call = fetchMock.mock.calls.find((c) => String(c[0]).endsWith("/paste"))!;
    const body = JSON.parse(call[1].body as string);
    expect(body).toEqual({ text: "'/run/up/it'\\''s $(touch x).pdf' " });
    expect(JSON.stringify(body)).not.toMatch(/enter/i);
  });
});

describe("browse", () => {
  const tree = (u: string): Response => {
    const q = new URL(u, "http://x").searchParams;
    const path = q.get("path");
    if (path === "sub") return json(200, ls("/w/sub", [ent("inner.txt")]));
    if (path === "secret") return json(403, { type: "urn:kb:errors:terminal-outside-root", detail: "outside" });
    if (path === "link") return json(422, { type: "urn:kb:errors:terminal-not-a-file", detail: "not a file" });
    return json(200, ls("/w", [ent("sub", "dir"), ent("a.txt"), ent(".env", "file", { hidden: true })]));
  };

  it("lists in server order, hides dotfiles until toggled, navigates and returns by breadcrumb", async () => {
    routes = tree;
    mountBrowse();
    await waitFor(() => expect(screen.getAllByTestId("files-entry")).toHaveLength(2));
    expect(screen.getAllByTestId("files-entry").map((e) => e.dataset.kind)).toEqual(["dir", "file"]);
    fireEvent.click(screen.getByTestId("files-hidden"));
    expect(screen.getAllByTestId("files-entry")).toHaveLength(3);
    fireEvent.click(screen.getByText("sub/"));
    await waitFor(() => expect(screen.getByText("inner.txt")).toBeTruthy());
    expect(within(screen.getByTestId("files-crumbs")).getByText("sub")).toBeTruthy();
    fireEvent.click(within(screen.getByTestId("files-crumbs")).getByText("Project folder"));
    await waitFor(() => expect(screen.getByText("a.txt")).toBeTruthy());
    expect(lsCalls()[1]).toBe("/api/terms/t1/ls?root=cwd&path=sub");
  });

  it("Attached here queries root=up", async () => {
    routes = tree;
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    up = () => json(200, ls("/run/up", [ent("in-up.txt")]));
    fireEvent.click(screen.getByTestId("files-root-up"));
    await waitFor(() => expect(screen.getByTestId("files-entry").textContent).toContain("in-up.txt"));
    expect(lsCalls("up")[0]).toBe("/api/terms/t1/ls?root=up&path=");
  });

  it("shows truncated and skipped captions only when set", async () => {
    routes = () => json(200, ls("/w", [ent("a.txt")], { truncated: true, skipped: 2 }));
    mountBrowse();
    await waitFor(() => screen.getByTestId("files-truncated"));
    expect(screen.getByTestId("files-skipped").textContent).toMatch(/2 items/);
    cleanup();
    routes = () => json(200, ls("/w", [ent("a.txt")]));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    expect(screen.queryByTestId("files-truncated")).toBeNull();
    expect(screen.queryByTestId("files-skipped")).toBeNull();
  });

  it("empty, loading, and a retryable error each read honestly", async () => {
    routes = () => json(200, ls("/w", []));
    const m = mountBrowse();
    expect(screen.getByText("Loading the directory")).toBeTruthy();
    await waitFor(() => screen.getByText("This folder is empty"));
    m.unmount();
    let fail = true;
    routes = () => (fail ? json(500, { detail: "boom" }) : json(200, ls("/w", [ent("a.txt")])));
    mountBrowse();
    await waitFor(() => screen.getByText("Could not list the directory"));
    expect(screen.getByText("boom")).toBeTruthy();
    fail = false;
    fireEvent.click(document.querySelector('[data-kb-action="retry"]')!);
    await waitFor(() => screen.getByText("a.txt"));
  });

  it("distinguishes outside-root (403), not-a-file (422) and runner down (503)", async () => {
    for (const [status, title] of [[403, "Outside the allowed folder"], [422, "Not a regular file or folder"], [503, "The terminal's runner is not reachable"]] as const) {
      routes = () => json(status, { detail: "d" });
      mountBrowse();
      await waitFor(() => screen.getByText(title));
      cleanup();
    }
  });

  it("refresh refetches once and nothing polls", async () => {
    routes = tree;
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    const count = () => lsCalls().length;
    expect(count()).toBe(1);
    await act(async () => fireEvent.click(screen.getByTestId("files-refresh")));
    await waitFor(() => expect(count()).toBe(2));
    await flush();
    expect(count()).toBe(2);
  });

  it("downloads with the intent header, blob + anchor, and revokes the URL after a delay; paste uses the absolute path", async () => {
    routes = (u) => (u.includes("/file?") ? new Response(new Uint8Array([1, 2, 3]), { status: 200, headers: { "Content-Length": "3" } }) : tree(u));
    const create = vi.fn(() => "blob:z");
    const revoke = vi.fn();
    Object.assign(URL, { createObjectURL: create, revokeObjectURL: revoke });
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    const row = screen.getAllByTestId("files-entry")[1];
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    await act(async () => fireEvent.click(within(row).getByText("Download")));
    await flush();
    const call = fetchMock.mock.calls.find((c) => String(c[0]).includes("/file?"))!;
    expect(call[0]).toBe("/api/terms/t1/file?root=cwd&path=a.txt");
    expect((call[1].headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
    expect(click).toHaveBeenCalledTimes(1);
    expect(revoke).not.toHaveBeenCalled();
    vi.advanceTimersByTime(60_000);
    expect(revoke).toHaveBeenCalledWith("blob:z");
    vi.useRealTimers();
    await act(async () => fireEvent.click(within(row).getByText("Put on the prompt")));
    await flush();
    const p = fetchMock.mock.calls.find((c) => String(c[0]).endsWith("/paste"))!;
    expect(JSON.parse(p[1].body as string)).toEqual({ text: "/w/a.txt " });
    delete (URL as unknown as Record<string, unknown>).createObjectURL;
    delete (URL as unknown as Record<string, unknown>).revokeObjectURL;
  });

  it("a download that fails is a toast.err", async () => {
    routes = (u) => (u.includes("/file?") ? json(404, { detail: "gone" }) : tree(u));
    const err = vi.spyOn(toast, "err");
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await act(async () => fireEvent.click(within(screen.getAllByTestId("files-entry")[1]).getByText("Download")));
    await flush();
    expect(err).toHaveBeenCalledWith("a.txt: gone");
  });

  it("a hostile name renders as text: no element is created and controls are escaped", async () => {
    const hostile = "<img src=x onerror=alert(1)>\u202e\n.txt";
    routes = () => json(200, ls("/w", [ent(hostile)]));
    const { container } = mountBrowse();
    await waitFor(() => screen.getByTestId("files-entry"));
    expect(container.querySelector("img")).toBeNull();
    const text = screen.getByTestId("files-entry").textContent ?? "";
    expect(text).toContain("<img src=x onerror=alert(1)>");
    expect(text).toContain("\\u{202e}\\u{a}.txt");
    expect(text).not.toContain("\u202e");
    expect(container.querySelector("a[href]")).toBeNull();
  });
});

describe("keep in kb", () => {
  const KEPT = { name: "a.txt", bytes: 12, sha256: "abc", kb: kbOf({ id: "kid1", stub_rel: "files/a.txt.html" }) };
  const listing = (u: string): Response | null => {
    if (!u.includes("/ls?")) return null;
    return json(200, ls("/w", [ent("sub", "dir"), ent("a.txt"), ent("big.bin", "file", { bytes: FILE_MAX_BYTES + 1 })]));
  };
  let keepBodies: Array<Record<string, unknown>>;
  let keepInits: RequestInit[];
  const keepRoute = (res: () => Response) => (u: string, init?: RequestInit) => {
    if (u.endsWith("/files/keep")) {
      keepBodies.push(JSON.parse(init!.body as string));
      keepInits.push(init!);
      return res();
    }
    return listing(u) ?? json(200, {});
  };
  beforeEach(() => {
    keepBodies = [];
    keepInits = [];
  });
  const keepBtn = (): HTMLElement => within(screen.getAllByTestId("files-entry")[1]).getByText("Keep in kb");
  const click = async (el: HTMLElement): Promise<void> => {
    await act(async () => fireEvent.click(el));
    await flush();
  };

  it("offers Keep on file rows only, in both roots; the index box starts off with the scrub caption", async () => {
    routes = keepRoute(() => json(200, KEPT));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    const rows = screen.getAllByTestId("files-entry");
    expect(within(rows[0]).queryByText("Keep in kb")).toBeNull();
    expect(within(rows[1]).getByText("Keep in kb")).toBeTruthy();
    expect((screen.getByTestId("files-keep-index") as HTMLInputElement).checked).toBe(false);
    expect(screen.getByLabelText("Make the text searchable when keeping (secrets are taken out, check before you rely on it)")).toBe(screen.getByTestId("files-keep-index"));
    up = (u) => listing(u)!;
    fireEvent.click(screen.getByTestId("files-root-up"));
    await waitFor(() => expect(screen.getAllByTestId("files-entry")).toHaveLength(3));
    expect(screen.getAllByText("Keep in kb")).toHaveLength(2);
  });

  it("keeps with index:false by default, index:true when ticked, and the up root", async () => {
    routes = keepRoute(() => json(200, KEPT));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    fireEvent.click(screen.getByTestId("files-keep-index"));
    await click(keepBtn());
    up = (u) => listing(u)!;
    fireEvent.click(screen.getByTestId("files-root-up"));
    await waitFor(() => expect(screen.getAllByTestId("files-entry")).toHaveLength(3));
    await click(keepBtn());
    expect(keepBodies).toEqual([
      { path: "a.txt", root: "cwd", index: false },
      { path: "a.txt", root: "cwd", index: true },
      { path: "a.txt", root: "up", index: true },
    ]);
    expect((keepInits[0].headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
  });

  it("success shows name, size, stub path with Copy, and Download original through kept/{id}", async () => {
    routes = (u, init) =>
      u.includes("/kept/") ? new Response(new Uint8Array([1, 2]), { status: 200, headers: { "Content-Length": "2" } }) : keepRoute(() => json(200, KEPT))(u, init) as Response;
    Object.assign(URL, { createObjectURL: vi.fn(() => "blob:k"), revokeObjectURL: vi.fn() });
    const aclick = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    const res = screen.getByTestId("files-keep-result");
    expect(res.textContent).toMatch(/a\.txt · 12\.0? ?B|a\.txt · 12 B/);
    expect(res.textContent).toContain("Kept in kb");
    expect(res.textContent).toContain("files/a.txt.html");
    expect(within(res).getByText("Copy")).toBeTruthy();
    await click(within(res).getByText("Download original"));
    const call = fetchMock.mock.calls.find((c) => String(c[0]).includes("/kept/"))!;
    expect(call[0]).toBe("/api/terms/t1/kept/kid1");
    expect((call[1].headers as Record<string, string>)["X-Kb-Intent"]).toBe("terminal");
    expect(aclick).toHaveBeenCalledTimes(1);
    delete (URL as unknown as Record<string, unknown>).createObjectURL;
    delete (URL as unknown as Record<string, unknown>).revokeObjectURL;
  });

  it("created:false reads as Already kept, inlined says so", async () => {
    routes = keepRoute(() => json(200, { ...KEPT, kb: kbOf({ created: false, inlined: true }) }));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    expect(screen.getByTestId("files-keep-result").textContent).toMatch(/Already kept in kb \(content indexed\)/);
  });

  it("a skipped or failed 200 answer is shown honestly and toasted", async () => {
    const err = vi.spyOn(toast, "err");
    routes = keepRoute(() => json(200, { ...KEPT, kb: kbOf({ status: "skipped", reason: "not-configured", id: null, stub_rel: null }) }));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    expect(screen.getByTestId("files-keep-result").textContent).toMatch(/Only in this terminal: this kb has no place for files yet/);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/a\.txt: Only in this terminal: this kb has no place for files yet/));
    cleanup();
    routes = keepRoute(() => json(200, { ...KEPT, kb: kbOf({ status: "failed", reason: "disk", id: null, stub_rel: null }) }));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    expect(screen.getByTestId("files-keep-result").textContent).toMatch(/Only in this terminal: kb could not keep it/);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/a\.txt: Only in this terminal: kb could not keep it/));
  });

  it.each([
    [409, "urn:kb:errors:terminal-files-not-configured", /not configured on this server/],
    [409, "urn:kb:errors:terminal-file-changed", /changed while it was being read/],
    [413, "urn:kb:errors:terminal-upload-quota", /kb has no room for more files/],
    [413, "urn:kb:errors:payload-too-large", /32 MiB/],
    [503, "urn:kb:errors:terminal-runner-unavailable", /runner is not reachable/],
    [403, "urn:kb:errors:terminal-outside-root", /outside the root/],
    [422, "urn:kb:errors:terminal-not-a-file", /not a file/],
    [404, "urn:kb:errors:not-found", /no such file/],
    [400, "urn:kb:errors:bad-request", /empty path/],
  ])("refusal %i %s shows on the row and as a toast", async (status, type, text) => {
    const err = vi.spyOn(toast, "err");
    const detail = ({ 403: "outside the root", 422: "not a file", 404: "no such file", 400: "empty path" } as Record<number, string>)[status] ?? "x";
    routes = keepRoute(() => json(status, { type, detail }));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    expect(screen.getByTestId("files-keep-error").textContent).toMatch(text);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(text));
  });

  it("a file over 32 MiB is refused with no request", async () => {
    routes = keepRoute(() => json(200, KEPT));
    const err = vi.spyOn(toast, "err");
    mountBrowse();
    await waitFor(() => screen.getByText("big.bin"));
    await click(within(screen.getAllByTestId("files-entry")[2]).getByText("Keep in kb"));
    expect(keepBodies).toHaveLength(0);
    expect(err).toHaveBeenCalledWith(expect.stringMatching(/big\.bin: Over the 32 MiB/));
  });

  it("the button is disabled while a keep is in flight", async () => {
    let release!: (r: Response) => void;
    routes = (u) => (u.endsWith("/files/keep") ? (new Promise((r) => (release = r)) as unknown as Response) : (listing(u) ?? json(200, {})));
    mountBrowse();
    await waitFor(() => screen.getByText("a.txt"));
    await click(keepBtn());
    expect((keepBtn() as HTMLButtonElement).disabled).toBe(true);
    await act(async () => release(json(200, KEPT)));
    await flush();
    expect((keepBtn() as HTMLButtonElement).disabled).toBe(false);
  });

  it("a hostile name stays plain text in the keep result and touches no web storage", async () => {
    const hostile = "<b>x</b>‮.txt";
    routes = (u) =>
      u.endsWith("/files/keep") ? json(200, { ...KEPT, name: hostile, kb: kbOf({ stub_rel: "<i>s</i>" }) }) : json(200, ls("/w", [ent(hostile)]));
    const set = vi.spyOn(Storage.prototype, "setItem");
    const { container } = mountBrowse();
    await waitFor(() => screen.getByTestId("files-entry"));
    await click(screen.getByText("Keep in kb"));
    const res = screen.getByTestId("files-keep-result");
    expect(container.querySelector("b, i")).toBeNull();
    expect(res.textContent).toContain("<b>x</b>\\u{202e}.txt");
    expect(res.textContent).toContain("<i>s</i>");
    expect(set).not.toHaveBeenCalled();
  });
});

// BPHONE (f): the breadcrumb follows a rotation without a remount.
describe("breadcrumb follows the viewport", () => {
  type Listener = () => void;
  function stubMedia(initial: boolean) {
    const listeners = new Set<Listener>();
    const mql = {
      matches: initial,
      media: "(max-width: 480px)",
      addEventListener: vi.fn((_t: string, f: Listener) => listeners.add(f)),
      removeEventListener: vi.fn((_t: string, f: Listener) => listeners.delete(f)),
    };
    vi.stubGlobal("matchMedia", vi.fn(() => mql));
    return {
      mql,
      listeners,
      set: (matches: boolean) => {
        mql.matches = matches;
        act(() => listeners.forEach((f) => f()));
      },
    };
  }
  const deep = (u: string): Response => {
    const path = new URL(u, "http://x").searchParams.get("path") ?? "";
    const next: Record<string, string> = { "": "a", a: "b", "a/b": "c", "a/b/c": "d" };
    return json(200, ls(`/w/${path}`, path in next ? [ent(next[path], "dir")] : []));
  };
  async function descend(): Promise<void> {
    for (const seg of ["a", "b", "c"]) {
      await waitFor(() => screen.getByText(`${seg}/`));
      fireEvent.click(screen.getByText(`${seg}/`));
    }
    await waitFor(() => screen.getByText("d/"));
  }
  const labels = (): string[] => [...screen.getByTestId("files-crumbs").querySelectorAll(".kb-filesrail__crumb")].map((b) => b.textContent ?? "");

  it("folds when narrow, unfolds on a change event without a remount, folds again, and the listener goes on unmount", async () => {
    routes = deep;
    const media = stubMedia(true);
    const view = mountBrowse();
    await descend();
    expect(labels()).toEqual(["Project folder", "…", "b", "c"]);
    media.set(false);
    expect(labels()).toEqual(["Project folder", "a", "b", "c"]);
    media.set(true);
    expect(labels()).toEqual(["Project folder", "…", "b", "c"]);
    expect(media.listeners.size).toBe(1);
    view.unmount();
    expect(media.listeners.size).toBe(0);
    expect(media.mql.removeEventListener).toHaveBeenCalled();
  });

  it("is safe without matchMedia (unfolded)", async () => {
    routes = deep;
    vi.stubGlobal("matchMedia", undefined);
    mountBrowse();
    await descend();
    expect(labels()).toEqual(["Project folder", "a", "b", "c"]);
  });
});

// FXKEPT: the "Kept in kb" section sits in the Files tab; a successful Keep or
// stored upload refreshes it; the Keep dialog's index choice persists.
describe("kept in kb (FXKEPT)", () => {
  const KEPT_ANSWER = { name: "a.txt", bytes: 12, sha256: "abc", kb: kbOf({ id: "kid1", stub_rel: "files/a.txt.html" }) };
  const keptItem = { id: "kid1", name: "a.txt", size: 12, kept_at: 1_700_000_000, term_id: "t1", mime: null, sha256: "a".repeat(64), stub_rel: "files/a.txt.html", indexed: false };
  const route = (keepRes: () => Response) => (u: string, init?: RequestInit): Response => {
    if (u.includes("/api/terms/files/kept")) return json(200, { items: [keptItem], next_cursor: null, kb: "files" });
    if (u.endsWith("/files/keep")) return keepRes();
    if (u.includes("/ls?")) return json(200, ls("/w", [ent("a.txt")]));
    void init;
    return json(200, {});
  };
  const listCalls = (): number => fetchMock.mock.calls.filter((c) => String(c[0]).includes("/api/terms/files/kept")).length;
  const keepBtn = (): HTMLElement => within(screen.getByTestId("files-entry")).getByText("Keep in kb");

  it("shows the section above Browse and refetches it after a successful Keep", async () => {
    routes = route(() => json(200, KEPT_ANSWER));
    mountBrowse();
    await waitFor(() => screen.getByTestId("kept-row"));
    expect(screen.getByTestId("kept-section").compareDocumentPosition(screen.getByTestId("files-fold-browse")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    await waitFor(() => screen.getByTestId("files-entry"));
    expect(listCalls()).toBe(1);
    await act(async () => fireEvent.click(keepBtn()));
    await waitFor(() => expect(listCalls()).toBe(2));
  });

  it("does not refetch the list after a Keep that stored nothing", async () => {
    routes = route(() => json(200, { ...KEPT_ANSWER, kb: kbOf({ status: "skipped", reason: "not-configured", id: null, stub_rel: null }) }));
    mountBrowse();
    await waitFor(() => screen.getByTestId("kept-row"));
    await waitFor(() => screen.getByTestId("files-entry"));
    await act(async () => fireEvent.click(keepBtn()));
    await flush();
    expect(listCalls()).toBe(1);
  });

  it("refetches the list after an upload the server stored in kb", async () => {
    routes = route(() => json(200, KEPT_ANSWER));
    setUploadTransport(async () => ok(answer("a.pdf")));
    mountBrowse();
    await waitFor(() => screen.getByTestId("kept-row"));
    expect(listCalls()).toBe(1);
    await pick(file("a.pdf"));
    await waitFor(() => expect(listCalls()).toBe(2));
  });

  it("persists the Keep index choice per browser and restores it", async () => {
    routes = route(() => json(200, KEPT_ANSWER));
    const m = mountBrowse();
    await waitFor(() => screen.getByTestId("files-entry"));
    const box = (): HTMLInputElement => screen.getByTestId("files-keep-index") as HTMLInputElement;
    expect(box().checked).toBe(false);
    fireEvent.click(box());
    expect(localStorage.getItem("kb.term.files.keepIndex")).toBe("1");
    m.unmount();
    mountBrowse();
    await waitFor(() => screen.getByTestId("files-entry"));
    expect(box().checked).toBe(true);
    fireEvent.click(box());
    expect(localStorage.getItem("kb.term.files.keepIndex")).toBe("0");
  });

  it("a corrupt stored value reads as off", async () => {
    localStorage.setItem("kb.term.files.keepIndex", "{not json");
    routes = route(() => json(200, KEPT_ANSWER));
    mountBrowse();
    await waitFor(() => screen.getByTestId("files-entry"));
    expect((screen.getByTestId("files-keep-index") as HTMLInputElement).checked).toBe(false);
  });

  it("storage that throws neither crashes the tab nor changes the default", async () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("denied");
    });
    routes = route(() => json(200, KEPT_ANSWER));
    mountBrowse();
    await waitFor(() => screen.getByTestId("files-entry"));
    const box = screen.getByTestId("files-keep-index") as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    expect(box.checked).toBe(true);
  });
});
