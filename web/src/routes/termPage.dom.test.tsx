// @vitest-environment jsdom
//
// BSHELL — /terminals/:id: admission, unknown id, list error, the found mount and
// the close navigation.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";

let admitted: boolean | null = true;
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return {
    ...real,
    useIdentity: () => (admitted === null ? null : ({ terminal_admitted: admitted } as never)),
  };
});
vi.mock("../components/ConfirmProvider", () => ({
  useConfirm: () => async () => true,
  useConfirmOptional: () => async () => true,
}));
const shownEnded = vi.hoisted(() => ({ on: false }));
vi.mock("../terminal/TerminalPanel.lazy", async () => {
  const { TermStateOverlay } = await import("../terminal/TermStateOverlay");
  return {
  __esModule: true,
  default: (p: {
    termId: string;
    sid: string;
    harness: string;
    onClose?: () => void;
    headerActions?: React.ReactNode;
    switcher?: React.ReactNode;
    binding?: React.ReactNode;
    onRequestEnd?: () => void;
    initialInput?: string;
  }) => (
    <div data-testid="mock-panel" data-initial={p.initialInput ?? "<none>"} data-term={p.termId} data-sid={p.sid} data-harness={p.harness}>
      <div data-testid="mock-panel-switcher">{p.switcher}</div>
      <div data-testid="mock-panel-binding">{p.binding}</div>
      <button type="button" data-testid="mock-panel-request-end" disabled={p.onRequestEnd === undefined} onClick={() => p.onRequestEnd?.()}>
        end
      </button>
      <div data-testid="mock-panel-actions">{p.headerActions}</div>
      <button type="button" data-testid="mock-panel-close" onClick={() => p.onClose?.()}>
        Close
      </button>
      {shownEnded.on ? (
        <TermStateOverlay phase="ended" caption="" exitCode={3} blockedReason={null} firstConnect={false} onBack={p.onClose} compact={false} />
      ) : null}
    </div>
  ),
  };
});

// BINDFIX: the header actions render here so the presumed chip can be asserted; the two
// neighbours are not under test and need their own providers.
vi.mock("../terminal/switcher/TermSwitcher", () => ({
  __esModule: true,
  default: (p: { iconOnly?: boolean; sheet?: boolean }) => (
    <i data-testid="mock-switcher" data-icon-only={String(p.iconOnly === true)} data-sheet={String(p.sheet === true)} />
  ),
}));
vi.mock("../terminal/commands/palette/CommandsButton", () => ({ CommandsButton: () => null }));

import TermPageRoute from "./termPage";
import { resetAttentionForTest, setAttentionCount } from "../hooks/useDocumentTitle";
import { FROM_HUB_STATE, switchNavOptions } from "../terminal/hub/termHub";
import { resetFirstPromptStash, stashFirstPrompt } from "../terminal/hub/firstPromptStash";

const ROW = {
  id: "t1",
  harness: "omp",
  cwd: "/srv/work/alpha",
  started_unix: 1,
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
};

let listStatus = 200;
let listRows: object[] = [ROW];

function Where() {
  const l = useLocation();
  return <div data-testid="where">{l.pathname}</div>;
}

function StateProbe() {
  const l = useLocation();
  return <div data-testid="state-probe">{JSON.stringify(l.state)}</div>;
}

function mountAt(path: string) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[path]}>
        <Routes>
          <Route path="/terminals/:id" element={<TermPageRoute />} />
          <Route path="*" element={<Where />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  resetAttentionForTest();
  document.title = "kb";
  admitted = true;
  resetFirstPromptStash();
  listStatus = 200;
  listRows = [ROW];
  vi.stubGlobal("matchMedia", (q: string) =>
    ({ matches: false, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
  );
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown) =>
      // BINDFIX: the shell's rail tabs now read the board/queue of the terminal's folder; only
      // the terminal list is answered, everything else is a plain 404.
      !/\/api\/terms(\?|$)/.test(String(input))
        ? new Response("{}", { status: 404, headers: { "Content-Type": "application/json" } })
        : listStatus === 200
        ? new Response(JSON.stringify({ terms: listRows }), { status: 200, headers: { "Content-Type": "application/json" } })
        : new Response(JSON.stringify({ title: "Bad Gateway", detail: "down" }), {
            status: listStatus,
            headers: { "Content-Type": "application/json" },
          }),
    ),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("/terminals/:id", () => {
  it("not admitted: a card, no panel", async () => {
    admitted = false;
    mountAt("/terminals/t1");
    expect(await screen.findByText("Terminals are not enabled")).toBeTruthy();
    expect(screen.queryByTestId("mock-panel")).toBeNull();
  });

  it("an invalid id: not-found with a link to /sessions", async () => {
    mountAt("/terminals/BAD..");
    const nf = await screen.findByTestId("term-not-found");
    expect(nf.querySelector("a")?.getAttribute("href")).toBe("/sessions");
  });

  it("a loaded list without the id: not-found", async () => {
    mountAt("/terminals/zzz");
    const nf = await screen.findByTestId("term-not-found");
    expect(nf.querySelector("a")?.getAttribute("href")).toBe("/sessions");
    expect(screen.queryByTestId("mock-panel")).toBeNull();
  });

  it("a list error keeps the id, shows retry, and does not say not found", async () => {
    listStatus = 502;
    mountAt("/terminals/t1");
    const err = await screen.findByTestId("term-list-error");
    expect(err.textContent).toContain("t1");
    expect(screen.queryByTestId("term-not-found")).toBeNull();
    listStatus = 200;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByTestId("mock-panel");
    expect(screen.queryByTestId("term-list-error")).toBeNull();
  });

  it("found: the shell wraps the panel, and the title names harness and directory", async () => {
    const { unmount } = mountAt("/terminals/t1");
    const p = await screen.findByTestId("mock-panel");
    expect(p.getAttribute("data-harness")).toBe("omp");
    expect(screen.getByTestId("term-shell").contains(p)).toBe(true);
    expect(document.title).toBe("omp \u00b7 alpha \u2014 terminal");
    unmount();
    expect(document.title).toBe("kb");
  });

  it("TITLEHUB: the attention prefix composes with the terminal title and survives unmount", async () => {
    const { unmount } = mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    act(() => setAttentionCount(1));
    expect(document.title).toBe("(1) omp \u00b7 alpha \u2014 terminal");
    act(() => setAttentionCount(0));
    expect(document.title).toBe("omp \u00b7 alpha \u2014 terminal");
    act(() => setAttentionCount(2));
    unmount();
    expect(document.title).toBe("(2) kb");
  });

  it("desktop: exactly one End, in the shell header; the panel gets no End control of its own", async () => {
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    const ends = screen.getAllByTestId("kb-term-end");
    expect(ends).toHaveLength(1);
    expect(ends[0].closest(".kb-termshell__head")).toBeTruthy();
    expect(screen.getByTestId("mock-panel").querySelector('[data-testid="kb-term-end"]')).toBeNull();
  });

  // PHUI-TERM: the phone panel has no host row any more. It gets an icon-only switcher that opens a sheet and an
  // `onRequestEnd` (the More sheet's last row); the host keeps the confirm and the kill, and no End button is
  // rendered anywhere on the phone page.
  it("phone: no End button anywhere, an icon-only sheet switcher, and onRequestEnd runs the host's confirm then the kill", async () => {
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({ matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
    );
    mountAt("/terminals/t1");
    await screen.findByTestId("mock-panel");
    expect(screen.queryAllByTestId("kb-term-end")).toHaveLength(0);
    const sw = within(screen.getByTestId("mock-panel-switcher")).getByTestId("mock-switcher");
    expect(sw.getAttribute("data-icon-only")).toBe("true");
    expect(sw.getAttribute("data-sheet")).toBe("true");
    const end = screen.getByTestId("mock-panel-request-end") as HTMLButtonElement;
    expect(end.disabled).toBe(false);
    fireEvent.click(end);
    await waitFor(() =>
      expect((globalThis.fetch as unknown as ReturnType<typeof vi.fn>).mock.calls.some((c) => /\/api\/terms\/t1\/kill$/.test(String(c[0])))).toBe(true),
    );
  });

  it("a launch hint is consumed: it mounts the panel once, then history.state is cleared", async () => {
    listRows = [];
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={[{ pathname: "/terminals/t9", state: { launched: { id: "t9", harness: "omp" } } }]}>
          <Routes>
            <Route path="/terminals/:id" element={<><TermPageRoute /><StateProbe /></>} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(await screen.findByTestId("mock-panel")).toBeTruthy();
    await waitFor(() => expect(screen.getByTestId("state-probe").textContent).toBe("null"));
    expect(screen.getByTestId("mock-panel")).toBeTruthy();
  });

  it("HUBPROMPT: a stashed first prompt reaches the panel once; a second mount of the id gets none", async () => {
    stashFirstPrompt("t1", "echo hi");
    const first = mountAt("/terminals/t1");
    await waitFor(() => expect(screen.getByTestId("mock-panel").getAttribute("data-initial")).toBe("echo hi"));
    first.unmount();
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).getAttribute("data-initial")).toBe("<none>");
  });

  it("HUBPROMPT: another terminal's stash is not handed to this one", async () => {
    stashFirstPrompt("other", "secret");
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).getAttribute("data-initial")).toBe("<none>");
  });

  it("Close goes to the bound session, else to /sessions", async () => {
    listRows = [{ ...ROW, session_id: "s-9" }];
    mountAt("/terminals/t1");
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/sessions/s-9"));
    cleanup();
    listRows = [ROW];
    mountAt("/terminals/t1");
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/sessions"));
  });
});

describe("/terminals/:id presumed binding (BINDFIX)", () => {
  const HINT = { session_id: "s-guess", via: "cwd" };

  it("a hint-only row reads from the guessed sid, shows the linked-by-folder chip, and Close never targets the guess", async () => {
    listRows = [{ ...ROW, session_id: null, session_hint: HINT }];
    mountAt("/terminals/t1");
    const panel = await screen.findByTestId("mock-panel");
    expect(panel.getAttribute("data-sid")).toBe("s-guess");
    // The desktop header slot and the phone title bar's name block each get the chip (PHUI-TERM).
    expect(within(screen.getByTestId("mock-panel-actions")).getByTestId("binding-presumed").textContent).toBe("Session linked by folder");
    expect(within(screen.getByTestId("mock-panel-binding")).getByTestId("binding-presumed").textContent).toBe("Session linked by folder");
    fireEvent.click(screen.getByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/sessions"));
  });

  it("a verified id wins over a hint and shows no chip", async () => {
    listRows = [{ ...ROW, session_id: "s-9", session_hint: HINT }];
    mountAt("/terminals/t1");
    expect((await screen.findByTestId("mock-panel")).getAttribute("data-sid")).toBe("s-9");
    expect(screen.queryByTestId("binding-presumed")).toBeNull();
  });
});

describe("/terminals/:id phone Back to the hub (HUBPHONE)", () => {
  const phoneMedia = () =>
    vi.stubGlobal(
      "matchMedia",
      (q: string) =>
        ({ matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) as unknown as MediaQueryList,
    );
  function Switcher({ to }: { to: string }) {
    const navigate = useNavigate();
    const l = useLocation();
    return (
      <button data-testid="do-switch" onClick={() => void navigate(to, switchNavOptions(l.state))}>
        switch
      </button>
    );
  }
  function mountEntries(entries: Array<string | { pathname: string; state?: unknown }>, index: number, switchTo?: string) {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={entries} initialIndex={index}>
          {switchTo ? <Switcher to={switchTo} /> : null}
          <Routes>
            <Route path="/terminals/:id" element={<TermPageRoute />} />
            <Route path="*" element={<Where />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
  }

  it("phone: Close pops the entry the row pushed instead of pushing or replacing another", async () => {
    phoneMedia();
    mountEntries(["/terminals?needs=1", { pathname: "/terminals/t1", state: FROM_HUB_STATE }], 1);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("phone: a cold deep link to a session-bound terminal has nothing to pop, so Close replaces it with its session page", async () => {
    phoneMedia();
    listRows = [{ ...ROW, session_id: "s-9" }];
    mountEntries(["/terminals/t1"], 0);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/sessions/s-9"));
  });

  it("phone: a cold deep link to an unbound terminal replaces itself with the hub", async () => {
    phoneMedia();
    mountEntries(["/terminals/t1"], 0);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("phone: hub -> A -> switch to B -> Close lands on the hub, not on A", async () => {
    phoneMedia();
    listRows = [ROW, { ...ROW, id: "t2" }];
    mountEntries(["/terminals", { pathname: "/terminals/t1", state: FROM_HUB_STATE }], 1, "/terminals/t2");
    fireEvent.click(await screen.findByTestId("do-switch"));
    await waitFor(() => expect(screen.getByTestId("mock-panel")).toBeTruthy());
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });

  it("phone: an entry NOT pushed from the hub is replaced by the hub, never popped to an unrelated page", async () => {
    phoneMedia();
    mountEntries(["/other", "/terminals/t1"], 1);
    fireEvent.click(await screen.findByTestId("mock-panel-close"));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals"));
  });
});

describe("TIDY2 ended card Restart", () => {
  beforeEach(() => {
    shownEnded.on = true;
    localStorage.clear();
  });
  afterEach(() => {
    shownEnded.on = false;
  });

  it("Restart launches ONCE with resume_sid, kills the old id and navigates to the new one", async () => {
    listRows = [{ ...ROW, session_id: "s-9" }];
    const posted: { url: string; body: unknown }[] = [];
    const listFetch = globalThis.fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (input: unknown, init?: RequestInit) => {
        if (init?.method === "POST") {
          posted.push({ url: String(input), body: init.body ? JSON.parse(String(init.body)) : null });
          return new Response(JSON.stringify(String(input) === "/api/terms" ? { id: "t-new" } : { exit_code: 0 }), {
            status: 200,
            headers: { "Content-Type": "application/json" },
          });
        }
        return listFetch(input as never, init);
      }),
    );
    mountAt("/terminals/t1");
    const b = (await screen.findByTestId("kb-term-overlay-restart")) as HTMLButtonElement;
    expect(b.disabled).toBe(false);
    fireEvent.click(b);
    fireEvent.click(b);
    await waitFor(() => expect(screen.getByTestId("mock-panel").getAttribute("data-term")).toBe("t-new"));
    const launches = posted.filter((p) => p.url === "/api/terms");
    expect(launches).toHaveLength(1);
    expect(launches[0].body).toEqual({ harness: "omp", cwd: "/srv/work/alpha", resume_sid: "s-9" });
    await waitFor(() => expect(posted.some((p) => p.url === "/api/terms/t1/kill")).toBe(true));
  });

  it("no bound session: Restart is disabled with the reason", async () => {
    mountAt("/terminals/t1");
    const b = (await screen.findByTestId("kb-term-overlay-restart")) as HTMLButtonElement;
    expect(b.disabled).toBe(true);
    expect(b.title).toMatch(/session/);
  });
});
