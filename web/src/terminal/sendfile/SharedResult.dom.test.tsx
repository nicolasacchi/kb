// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRow } from "../../api/terms";

const m = vi.hoisted(() => ({
  identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null,
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
  send: vi.fn(),
}));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../files/keptSend", () => ({ sendKeptToTerminal: m.send }));

import { resetRecent } from "../files/recentStore";
import { resetUploads } from "../files/uploadRunner";
import { clearHandoff } from "./handoff";
import SendFilePage from "./SendFilePage";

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
const kept = (id: string, name: string, size = 1234) => ({
  id,
  name,
  size,
  kept_at: 1_700_000_000,
  term_id: "share",
  mime: "application/pdf",
  sha256: `sha-${id}`,
  stub_rel: `2026/12/share/${name}.html`,
  indexed: false,
});
const flush = async (): Promise<void> => {
  await act(async () => {
    // Response.json() settles on a macrotask in Node, so microtasks alone are racy.
    for (let i = 0; i < 6; i += 1) {
      await new Promise<void>((r) => setTimeout(r, 5));
      for (let j = 0; j < 20; j += 1) await Promise.resolve();
    }
  });
};
let fetchMock: ReturnType<typeof vi.fn>;
let listItems: unknown[];

function mount(search: string) {
  window.history.replaceState(null, "", `/send-file${search}`);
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

beforeEach(() => {
  m.identity = { terminal_admitted: true };
  m.terms = { terms: [term("t1")], isLoading: false, isError: false };
  listItems = [kept("aa11", "paper.pdf"), kept("bb22", "photo.jpg", 2048)];
  m.send.mockReset();
  m.send.mockImplementation(async (_t: string, item: { name: string }) => ({
    path: `/run/up/${item.name}`,
    name: item.name,
    bytes: 1,
    kind: item.name.endsWith(".pdf") ? "pdf" : "image",
    sha256: "s",
    mime: null,
    kb: { status: "stored", reason: null, id: "x", stub_rel: "x", created: false, inlined: false },
  }));
  fetchMock = vi.fn(async (input: unknown) => {
    const u = String(input);
    if (u.includes("/api/terms/files/kept")) {
      return new Response(JSON.stringify({ items: listItems, next_cursor: null, kb: "files" }), { status: 200, headers: { "Content-Type": "application/json" } });
    }
    return new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } });
  });
  vi.stubGlobal("fetch", fetchMock);
});
afterEach(() => {
  cleanup();
  clearHandoff();
  resetUploads();
  resetRecent();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  window.history.replaceState(null, "", "/");
});

describe("share-state-shared", () => {
  it("lists one 'Kept in kb' row per id from the kept list, with a terminal picker", async () => {
    m.terms = { terms: [term("t1"), term("t2", { cwd: "/w/beta" })], isLoading: false, isError: false };
    mount("?shared=ok&n=2&k=aa11&k=bb22");
    await flush();
    expect(screen.getByTestId("share-state-shared")).toBeTruthy();
    const rows = screen.getAllByTestId("shared-row");
    expect(rows.map((r) => r.dataset.id)).toEqual(["aa11", "bb22"]);
    expect(rows[0].textContent).toContain("paper.pdf");
    expect(rows[1].textContent).toContain("photo.jpg");
    for (const c of screen.getAllByTestId("shared-caption")) expect(c.textContent).toContain("Kept in kb");
    const picker = screen.getByTestId("shared-terminal") as HTMLSelectElement;
    expect(Array.from(picker.options).map((o) => o.value)).toEqual(["", "t1", "t2"]);
    // Two are open: the reader says which.
    expect(picker.value).toBe("");
    expect((screen.getAllByTestId("shared-send")[0] as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(picker, { target: { value: "t2" } });
    expect((screen.getAllByTestId("shared-send")[0] as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByTestId("share-state-not-kept")).toBeNull();
  });

  it("Send calls sendKeptToTerminal once for that row, then writes it on the prompt with no Enter, and offers the terminal", async () => {
    mount("?shared=ok&n=1&k=aa11");
    await flush();
    await act(async () => fireEvent.click(screen.getByTestId("shared-send")));
    await flush();
    expect(m.send).toHaveBeenCalledTimes(1);
    expect(m.send.mock.calls[0][0]).toBe("t1");
    expect(m.send.mock.calls[0][1]).toMatchObject({ id: "aa11", name: "paper.pdf" });
    const call = fetchMock.mock.calls.find((c) => String(c[0]).endsWith("/api/terms/t1/paste"));
    expect(call).toBeTruthy();
    const body = JSON.parse((call?.[1] as RequestInit).body as string) as Record<string, unknown>;
    expect(body.text).toBe("@/run/up/paper.pdf ");
    expect("enter" in body).toBe(false);
    expect(screen.getByTestId("shared-note").textContent).toBe("paper.pdf is on the prompt. Type your message, then send. A copy is kept in kb.");
    expect(screen.getByTestId("shared-open-terminal").getAttribute("href")).toBe("/terminals/t1");
  });

  it("an id the list does not carry yet is still 'Kept in kb', says it is being indexed and cannot send", async () => {
    listItems = [];
    mount("?shared=ok&n=1&k=aa11");
    await flush();
    expect(screen.getByTestId("shared-caption").textContent).toContain("Kept in kb");
    expect(screen.getByTestId("shared-caption").textContent).toContain("indexed");
    expect((screen.getByTestId("shared-send") as HTMLButtonElement).disabled).toBe(true);
  });

  it("says how many of the shared files were kept when only some landed", async () => {
    mount("?shared=ok&n=1&k=aa11&of=3");
    await flush();
    expect(screen.getByTestId("shared-partial").textContent).toContain("Kept 1 of 3");
  });

  it("names the oversize skip and does not blame a full corpus", async () => {
    mount("?shared=ok&n=1&k=aa11&of=2&skipped=too-large");
    await flush();
    expect(screen.getByTestId("shared-partial").textContent).toContain("Kept 1 of 2");
    expect(screen.getByTestId("shared-partial").textContent).not.toContain("corpus may be full");
    expect(screen.getByTestId("shared-skipped").textContent).toContain("32 MiB");
  });

  it("words the skip without a false count and keeps the other-cause caveat", async () => {
    mount("?shared=ok&n=1&k=aa11&of=4&skipped=too-large");
    await flush();
    const t = screen.getByTestId("shared-skipped").textContent ?? "";
    expect(t).toContain("Files over the 32 MiB limit were skipped.");
    expect(t).not.toMatch(/\b3 files\b/);
    expect(t).toContain("corpus may be full");
  });

  it("names the oversize skip with no count line when the total is unknown", async () => {
    mount("?shared=ok&n=1&k=aa11&skipped=too-large");
    await flush();
    expect(screen.queryByTestId("shared-partial")).toBeNull();
    const t = screen.getByTestId("shared-skipped").textContent ?? "";
    expect(t).toContain("32 MiB");
    expect(t).not.toContain("corpus may be full");
  });

  it("shows no partial note when every file landed", async () => {
    mount("?shared=ok&n=1&k=aa11");
    await flush();
    expect(screen.queryByTestId("shared-partial")).toBeNull();
  });

  it("a failed send shows the error and does not paste", async () => {
    m.send.mockRejectedValueOnce(new Error("boom"));
    mount("?shared=ok&n=1&k=aa11");
    await flush();
    await act(async () => fireEvent.click(screen.getByTestId("shared-send")));
    await flush();
    expect(screen.getByTestId("shared-error")).toBeTruthy();
    expect(fetchMock.mock.calls.some((c) => String(c[0]).endsWith("/paste"))).toBe(false);
  });

  it("with no open terminal the files are listed and nothing can be sent", async () => {
    m.terms = { terms: [term("t1", { pane_dead: true })], isLoading: false, isError: false };
    mount("?shared=ok&n=1&k=aa11");
    await flush();
    expect(screen.getByTestId("shared-no-terminal")).toBeTruthy();
    expect((screen.getByTestId("shared-send") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("share-state-not-kept", () => {
  it.each([
    ["not-admitted", "not available"],
    ["not-configured", "no files corpus"],
    ["too-large", "32 MiB"],
    ["quota", "full"],
    ["failed", "failed"],
  ])("%s: one sentence and no Send button", async (reason, needle) => {
    mount(`?shared=refused&reason=${reason}`);
    await flush();
    const card = screen.getByTestId("share-state-not-kept");
    expect(card.dataset.reason).toBe(reason);
    expect(screen.getByTestId("share-not-kept-text").textContent).toContain(needle);
    expect(screen.queryByTestId("shared-send")).toBeNull();
    expect(screen.queryByTestId("share-state-shared")).toBeNull();
    // Nothing was fetched: a refusal needs no list.
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("a caller not admitted still reads the refusal (no disabled card)", async () => {
    m.identity = { terminal_admitted: false };
    mount("?shared=refused&reason=not-admitted");
    await flush();
    expect(screen.getByTestId("share-state-not-kept")).toBeTruthy();
    expect(screen.queryByTestId("share-state-disabled")).toBeNull();
  });
});

describe("params and the ordinary page", () => {
  it("the share params are stripped from the URL after reading, the state stays, a reload is empty", async () => {
    mount("?shared=ok&n=1&k=aa11&term=t1");
    await flush();
    expect(window.location.search).toBe("?term=t1");
    expect(screen.getByTestId("share-state-shared")).toBeTruthy();
    cleanup();
    mount("");
    await flush();
    expect(screen.getByTestId("share-state-empty")).toBeTruthy();
    expect(screen.queryByTestId("share-state-shared")).toBeNull();
  });

  it("malformed share params fall through to the ordinary empty state", async () => {
    mount("?shared=ok&k=%20bad");
    await flush();
    expect(screen.getByTestId("share-state-empty")).toBeTruthy();
  });

  it("no params: the page is the ordinary empty state and never reads the kept list", async () => {
    mount("");
    await flush();
    expect(screen.getByTestId("share-state-empty")).toBeTruthy();
    expect(fetchMock.mock.calls.some((c) => String(c[0]).includes("/kept"))).toBe(false);
  });
});
