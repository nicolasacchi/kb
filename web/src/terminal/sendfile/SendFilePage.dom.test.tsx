// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRow } from "../../api/terms";

const m = vi.hoisted(() => ({
  identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null,
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
}));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));

import { until } from "../attach/attach.testkit";
import { FILE_MAX_BYTES, type TransportRequest, type TransportResponse } from "../files/filesApi";
import { resetRecent } from "../files/recentStore";
import { resetUploads, setUploadTransport } from "../files/uploadRunner";
import { DriveError } from "../phone/driveApi";
import { clearHandoff, setHandoff } from "./handoff";
import SendFilePage from "./SendFilePage";
import { UploadEntry } from "./UploadEntry";

const term = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/alpha",
  started_unix: 100,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  ...o,
});
const kb = (over: Record<string, unknown> = {}) => ({ status: "stored", reason: null, id: "id1", stub_rel: "files/a.html", created: true, inlined: false, ...over });
const answer = (name: string, k = kb()) => ({ path: `/run/up/${name}`, name, bytes: 3, kind: "other", sha256: `s-${name}`, mime: null, kb: k });
const ok = (body: unknown): TransportResponse => ({ status: 200, statusText: "OK", text: JSON.stringify(body) });
const fail = (status: number, body: unknown): TransportResponse => ({ status, statusText: "x", text: JSON.stringify(body) });
const file = (name: string, size = 3): File => new File([new Uint8Array(size)], name, { type: "application/pdf" });
const bigFile = (name: string): File => {
  const f = file(name);
  Object.defineProperty(f, "size", { value: FILE_MAX_BYTES + 1 });
  return f;
};
const flush = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 40; i += 1) await Promise.resolve();
  });
};

let fetchMock: ReturnType<typeof vi.fn>;
function mount(search = "") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[`/send-file${search}`]}>
        <Routes>
          <Route path="/send-file" element={<SendFilePage />} />
          <Route path="*" element={<span data-testid="elsewhere" />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
function mountWithEntry() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/send-file"]}>
        <UploadEntry />
        <Routes>
          <Route path="/send-file" element={<SendFilePage />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const setOnline = (v: boolean) => Object.defineProperty(navigator, "onLine", { value: v, configurable: true });

beforeEach(() => {
  m.identity = { terminal_admitted: true };
  m.terms = { terms: [term("t1")], isLoading: false, isError: false };
  fetchMock = vi.fn(async () => new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } }));
  vi.stubGlobal("fetch", fetchMock);
  setOnline(true);
});
afterEach(() => {
  cleanup();
  clearHandoff();
  resetUploads();
  resetRecent();
  setUploadTransport(undefined);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("states", () => {
  it("disabled: explains, no Upload, no picker", () => {
    m.identity = { terminal_admitted: false };
    setHandoff([file("a.pdf")]);
    mount();
    expect(screen.getByTestId("share-state-disabled")).toBeTruthy();
    expect(screen.queryByTestId("send-upload")).toBeNull();
    expect(screen.queryByTestId("send-terminal")).toBeNull();
  });
  it("empty: a reload with no hand-off says so and offers the picker again", () => {
    mount();
    expect(screen.getByTestId("share-state-empty")).toBeTruthy();
    expect(screen.getByTestId("upload-entry-input")).toBeTruthy();
  });
  it("empty: picking from the empty-state input shows the chosen files in place", async () => {
    mount();
    const input = screen.getByTestId("upload-entry-input") as HTMLInputElement;
    Object.defineProperty(input, "files", { value: [new File(["a"], "a.pdf"), new File(["b"], "b.json")], configurable: true });
    await act(async () => {
      fireEvent.change(input);
    });
    expect(screen.queryByTestId("share-state-empty")).toBeNull();
    expect(screen.getAllByTestId("send-row")).toHaveLength(2);
  });
  it("a second hand-off while files are already held replaces them", async () => {
    setHandoff([file("a.pdf")]);
    mountWithEntry();
    expect(screen.getAllByTestId("send-row")).toHaveLength(1);
    const input = screen.getAllByTestId("upload-entry-input")[0] as HTMLInputElement;
    Object.defineProperty(input, "files", { value: [new File(["x"], "x.png"), new File(["y"], "y.png")], configurable: true });
    await act(async () => {
      fireEvent.change(input);
    });
    const names = screen.getAllByTestId("send-row").map((r) => r.textContent ?? "");
    expect(names).toHaveLength(2);
    expect(names[0]).toContain("x.png");
  });
  it("no-terminal: explains and links to /terminals, no Upload button", () => {
    m.terms = { terms: [term("t1", { pane_dead: true }), term("t2", { stale: true })], isLoading: false, isError: false };
    setHandoff([file("a.pdf")]);
    mount();
    expect(screen.getByTestId("share-state-no-terminal")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Open Terminals" }).getAttribute("href")).toBe("/terminals");
    expect(screen.queryByTestId("send-upload")).toBeNull();
  });
  it("too-large: the row is marked, Upload skips it and no request carries it", async () => {
    const seen: TransportRequest[] = [];
    setUploadTransport(async (r) => {
      seen.push(r);
      return ok(answer("a.pdf"));
    });
    setHandoff([file("a.pdf"), bigFile("big.bin")]);
    mount();
    expect(screen.getByTestId("share-state-too-large").textContent).toContain("32 MiB");
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    expect(seen).toHaveLength(1);
    expect(seen[0].url).toContain("name=a.pdf");
    expect(screen.getAllByTestId("send-row").map((r) => r.dataset.status)).toEqual(["done", "too-large"]);
  });
  it("only too-large files: Upload is disabled and nothing is sent", async () => {
    setUploadTransport(async () => {
      throw new Error("must not send");
    });
    setHandoff([bigFile("big.bin")]);
    mount();
    expect((screen.getByTestId("send-upload") as HTMLButtonElement).disabled).toBe(true);
  });
  it("refused: a typed 415 shows its detail and offers no Retry", async () => {
    setUploadTransport(async () => fail(415, { type: "urn:kb:errors:unsupported", detail: "That file type is not accepted." }));
    setHandoff([file("a.exe")]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    expect(screen.getByTestId("share-state-refused").textContent).toContain("That file type is not accepted.");
    expect(screen.queryByTestId("send-retry")).toBeNull();
  });
  it("offline: Upload is disabled with a caption and sends nothing; the online event re-enables it", async () => {
    const seen: TransportRequest[] = [];
    setUploadTransport(async (r) => {
      seen.push(r);
      return ok(answer("a.pdf"));
    });
    setHandoff([file("a.pdf")]);
    mount();
    await act(async () => {
      setOnline(false);
      window.dispatchEvent(new Event("offline"));
    });
    expect(screen.getByTestId("share-state-offline")).toBeTruthy();
    const btn = screen.getByTestId("send-upload") as HTMLButtonElement;
    expect(btn.disabled).toBe(true);
    fireEvent.click(btn);
    expect(seen).toHaveLength(0);
    await act(async () => {
      setOnline(true);
      window.dispatchEvent(new Event("online"));
    });
    expect(screen.queryByTestId("share-state-offline")).toBeNull();
    expect((screen.getByTestId("send-upload") as HTMLButtonElement).disabled).toBe(false);
  });
  it("a transport error mid-upload shows the network line and Retry sends again", async () => {
    let n = 0;
    setUploadTransport(async () => {
      n += 1;
      if (n === 1) throw new DriveError(0, null, "Network error while uploading.");
      return ok(answer("a.pdf"));
    });
    setHandoff([file("a.pdf")]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    expect(screen.getByTestId("send-row-error").textContent).toContain("Network error while uploading.");
    await act(async () => fireEvent.click(screen.getByTestId("send-retry")));
    await flush();
    expect(n).toBe(2);
    expect(screen.getAllByTestId("send-row")[0].dataset.status).toBe("done");
  });
  it("partial: '1 of 2 sent' and Retry only on the failed row", async () => {
    setUploadTransport(async (r) =>
      r.url.includes("name=b.json") ? fail(503, { detail: "x" }) : ok(answer("a.pdf")),
    );
    setHandoff([file("a.pdf"), file("b.json")]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    expect(screen.getByTestId("share-state-partial").textContent).toContain("1 of 2 sent");
    const rows = screen.getAllByTestId("send-row");
    expect(within(rows[0]).queryByTestId("send-retry")).toBeNull();
    expect(within(rows[1]).getByTestId("send-retry")).toBeTruthy();
  });
});

describe("failure kinds", () => {
  it("a typed 500 is retryable (Retry shown), a 400 is refused (no Retry)", async () => {
    setUploadTransport(async (r) =>
      r.url.includes("name=a.pdf") ? fail(500, { type: "urn:kb:errors:boom", detail: "kept store exploded" }) : fail(400, { detail: "bad name" }),
    );
    setHandoff([file("a.pdf"), file("b.pdf")]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    const rows = screen.getAllByTestId("send-row");
    expect(within(rows[0]).getByTestId("send-retry")).toBeTruthy();
    expect(within(rows[1]).queryByTestId("send-retry")).toBeNull();
    expect(rows[1].dataset.status).toBe("refused");
  });
  it("partial wording does not call a non-retryable row retryable, and Retry is disabled offline", async () => {
    setUploadTransport(async (r) =>
      r.url.includes("name=a.pdf") ? ok(answer("a.pdf")) : r.url.includes("name=b.pdf") ? fail(415, { detail: "nope" }) : fail(503, { detail: "x" }),
    );
    setHandoff([file("a.pdf"), file("b.pdf"), file("c.pdf")]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    const txt = screen.getByTestId("share-state-partial").textContent ?? "";
    expect(txt).toContain("1 of 3 sent");
    expect(txt).toContain("1 can be retried");
    expect(txt).toContain("1 cannot be sent");
    await act(async () => {
      setOnline(false);
      window.dispatchEvent(new Event("offline"));
    });
    expect((screen.getByTestId("send-retry") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("upload and result", () => {
  it("posts only to /api/terms/<id>/files with the intent header, then captions the keep", async () => {
    const seen: TransportRequest[] = [];
    setUploadTransport(async (r) => {
      seen.push(r);
      return ok(answer("a b.pdf", kb({ created: false })));
    });
    m.terms = { terms: [term("t1"), term("t2")], isLoading: false, isError: false };
    setHandoff([file("a b.pdf")]);
    mount("?term=t2");
    expect((screen.getByTestId("send-terminal") as HTMLSelectElement).value).toBe("t2");
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    expect(seen).toHaveLength(1);
    expect(seen[0].url).toMatch(/\/api\/terms\/t2\/files\?name=a%20b\.pdf$/);
    expect(seen[0].headers["X-Kb-Intent"]).toBe("terminal");
    // What was sent is kept in kb as before, pictures too: no keep=0 (the address above ends with the name).
    expect(screen.getByTestId("send-row-kept").textContent).toContain("Already stored in kb");
    expect(screen.getByTestId("send-open-files").getAttribute("href")).toBe("/terminals/t2");
    expect(screen.getByTestId("send-all-done")).toBeTruthy();
  });
  it("Upload writes all files on that terminal's prompt in one go, says so and offers to open it", async () => {
    setUploadTransport(async (r) => {
      const name = new URL(r.url, "http://x").searchParams.get("name")!;
      return ok({ ...answer(name), kind: name.endsWith(".png") ? "image" : "pdf" });
    });
    setHandoff([file("a.pdf"), file("b.pdf"), new File(["x"], "p.png", { type: "image/png" })]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    const pastes = (): unknown[] => fetchMock.mock.calls.filter((c) => String(c[0]).endsWith("/api/terms/t1/paste")).map((c) => JSON.parse((c[1] as RequestInit).body as string));
    await until(() => expect(pastes()).toEqual([{ text: "/run/up/p.png " }, { text: "@/run/up/a.pdf @/run/up/b.pdf " }]));
    await until(() => expect(screen.getByTestId("send-written").textContent).toBe("3 files are on the prompt. Type your message, then send. A copy is kept in kb."));
    expect(screen.getByTestId("send-open-files").textContent).toBe("Open the terminal");
  });
  it("a Retry writes the file that is retried, and no other", async () => {
    let n = 0;
    setUploadTransport(async (r) => {
      const name = new URL(r.url, "http://x").searchParams.get("name")!;
      n += 1;
      return n === 2 ? fail(503, { detail: "x" }) : ok({ ...answer(name), kind: "pdf" });
    });
    setHandoff([file("a.pdf"), file("b.pdf")]);
    mount();
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    const texts = (): unknown[] => fetchMock.mock.calls.filter((c) => String(c[0]).endsWith("/paste")).map((c) => (JSON.parse((c[1] as RequestInit).body as string) as { text: string }).text);
    await until(() => expect(texts()).toEqual(["@/run/up/a.pdf "]));
    await act(async () => fireEvent.click(screen.getByTestId("send-retry")));
    await until(() => expect(texts()).toEqual(["@/run/up/a.pdf ", "@/run/up/b.pdf "]));
  });
  it("Send path lists only open terminals and pastes the quoted path with no Enter", async () => {
    setUploadTransport(async () => ok(answer("a b.pdf")));
    m.terms = { terms: [term("t1"), term("t2"), term("t3", { pane_dead: true })], isLoading: false, isError: false };
    setHandoff([file("a b.pdf")]);
    mount("?term=t1");
    await act(async () => fireEvent.click(screen.getByTestId("send-upload")));
    await flush();
    const targets = screen.getAllByTestId("send-path-target");
    expect(targets.map((b) => b.dataset.term)).toEqual(["t1", "t2"]);
    await act(async () => fireEvent.click(targets[1]));
    await flush();
    const call = fetchMock.mock.calls.find((c) => String(c[0]).endsWith("/api/terms/t2/paste"));
    expect(call).toBeTruthy();
    const body = JSON.parse((call?.[1] as RequestInit).body as string) as Record<string, unknown>;
    expect(body.text).toBe("'/run/up/a b.pdf' ");
    expect("enter" in body).toBe(false);
    expect(screen.getByTestId("send-path-note").textContent).toContain("Press Enter there yourself");
  });
  it("a single open terminal is preselected; with several and no ?term the picker starts empty and Upload waits", () => {
    setHandoff([file("a.pdf")]);
    mount();
    expect((screen.getByTestId("send-terminal") as HTMLSelectElement).value).toBe("t1");
    cleanup();
    m.terms = { terms: [term("t1"), term("t2")], isLoading: false, isError: false };
    setHandoff([file("a.pdf")]);
    mount();
    expect((screen.getByTestId("send-terminal") as HTMLSelectElement).value).toBe("");
    expect((screen.getByTestId("send-upload") as HTMLButtonElement).disabled).toBe(true);
  });
  it("the hand-off is consumed: remounting finds it empty", () => {
    setHandoff([file("a.pdf")]);
    mount();
    cleanup();
    mount();
    expect(screen.getByTestId("share-state-empty")).toBeTruthy();
  });
});
