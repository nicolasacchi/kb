// @vitest-environment jsdom
//
// HandoffPanel — injection happens only on explicit request: no fetch
// before the click, the click asks for the OTHER harness, the server's
// command + brief render, failures show the server's reason, and a harness
// outside the omp ⇄ Claude pair renders nothing.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { mkTerm } from "../terminal/hub/switchTestKit";
import { MemoryRouter, useLocation } from "react-router-dom";
import { HandoffDialog, HandoffPanel, handoffTargets } from "./HandoffPanel";
import { setFullscreenHarnesses } from "../api/terms";
import { toast } from "../lib/toast";
import type { HandoffOut } from "../api/generated/HandoffOut";

let mockPanelEvals = 0;
vi.mock("../terminal/TerminalPanel.lazy", () => {
  mockPanelEvals += 1;
  return {
    __esModule: true,
    default: (props: { termId: string; harness: string; sid: string; onClose?: () => void }) => (
      <div data-testid="mock-panel" data-term={props.termId} data-harness={props.harness}>
        <button type="button" data-testid="mock-panel-close" onClick={() => props.onClose?.()}>
          Close
        </button>
      </div>
    ),
  };
});

afterEach(() => {
  cleanup();
  setFullscreenHarnesses([]);
  vi.unstubAllGlobals();
});

function out(overrides: Partial<HandoffOut> = {}): HandoffOut {
  return {
    schema: "kb-handoff/1",
    session_id: "abc",
    source_harness: "omp",
    source_kind: "capture",
    target: "claude",
    brief: "[kb-handoff from omp session abc]\nresume the migration",
    chars: 52,
    truncated: [],
    notes: [],
    command: "kb sessions handoff abc --to claude --launch",
    scrubbed: false,
    ...overrides,
  } as HandoffOut;
}

function stubFetch(status: number, body: unknown) {
  const fn = vi.fn(
    async (_url: string | URL, _init?: RequestInit) =>
      new Response(JSON.stringify(body), {
        status,
        statusText: status === 200 ? "OK" : "Not Found",
        headers: { "Content-Type": "application/json" },
      }),
  );
  vi.stubGlobal("fetch", fn);
  return fn;
}

describe("handoffTargets", () => {
  it("maps each side of the pair to the other harness", () => {
    expect(handoffTargets("omp")).toEqual([{ to: "claude", label: "Continue in Claude Code" }]);
    expect(handoffTargets("claude")).toEqual([{ to: "omp", label: "Continue in omp" }]);
    expect(handoffTargets("codex")).toEqual([]);
  });
});

describe("HandoffPanel", () => {
  it("fetches nothing before the click, then asks for the other harness", async () => {
    const fetchFn = stubFetch(200, out());
    render(<HandoffPanel sessionId="abc" harness="omp" />);
    expect(fetchFn).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("session-handoff-claude"));
    await waitFor(() => expect(screen.getByTestId("session-handoff-result")).toBeTruthy());

    expect(fetchFn).toHaveBeenCalledTimes(1);
    const url = String(fetchFn.mock.calls[0][0]);
    expect(url).toContain("/api/sessions/abc/handoff");
    expect(url).toContain("to=claude");
  });

  it("renders the server command, brief, chars, truncated lanes, notes and scrub flag", async () => {
    stubFetch(
      200,
      out({
        truncated: ["tail", "files"],
        notes: ["no capture tail"],
        scrubbed: true,
      }),
    );
    render(<HandoffPanel sessionId="abc" harness="omp" />);
    fireEvent.click(screen.getByTestId("session-handoff-claude"));
    await waitFor(() => expect(screen.getByTestId("session-handoff-cmd")).toBeTruthy());

    expect(screen.getByTestId("session-handoff-cmd").textContent).toBe(
      "kb sessions handoff abc --to claude --launch",
    );
    expect(screen.getByTestId("session-handoff-brief").textContent).toContain(
      "resume the migration",
    );
    expect(screen.getByTestId("session-handoff-chars").textContent).toContain("52");
    expect(screen.getByTestId("session-handoff-truncated").textContent).toContain("tail, files");
    expect(screen.getByTestId("session-handoff-notes").textContent).toContain("no capture tail");
    expect(screen.getByTestId("session-handoff-scrubbed")).toBeTruthy();
    expect(screen.getByTestId("session-handoff-brief-copy")).toBeTruthy();
    expect(screen.getByTestId("session-handoff-cmd-copy")).toBeTruthy();
  });

  it("omits the truncated/notes/scrubbed lines when empty", async () => {
    stubFetch(200, out());
    render(<HandoffPanel sessionId="abc" harness="omp" />);
    fireEvent.click(screen.getByTestId("session-handoff-claude"));
    await waitFor(() => expect(screen.getByTestId("session-handoff-result")).toBeTruthy());
    expect(screen.queryByTestId("session-handoff-truncated")).toBeNull();
    expect(screen.queryByTestId("session-handoff-notes")).toBeNull();
    expect(screen.queryByTestId("session-handoff-scrubbed")).toBeNull();
  });

  it("shows the problem+json reason when the fetch fails", async () => {
    stubFetch(404, { title: "Not Found", detail: "no capture for session abc" });
    render(<HandoffPanel sessionId="abc" harness="claude" />);
    fireEvent.click(screen.getByTestId("session-handoff-omp"));
    await waitFor(() => expect(screen.getByTestId("session-handoff-error")).toBeTruthy());
    expect(screen.getByTestId("session-handoff-error").textContent).toContain(
      "Not Found: no capture for session abc",
    );
    expect(screen.queryByTestId("session-handoff-result")).toBeNull();
  });

  it("remounts per session: the previous brief is gone and nothing is fetched for the new one", async () => {
    const fetchFn = stubFetch(200, out());
    const { rerender } = render(<HandoffPanel key="a" sessionId="a" harness="omp" />);
    fireEvent.click(screen.getByTestId("session-handoff-claude"));
    await waitFor(() => expect(screen.getByTestId("session-handoff-result")).toBeTruthy());
    expect(fetchFn).toHaveBeenCalledTimes(1);

    rerender(<HandoffPanel key="b" sessionId="b" harness="omp" />);
    expect(screen.queryByTestId("session-handoff-result")).toBeNull();
    expect(screen.queryByTestId("session-handoff-brief")).toBeNull();
    expect(screen.queryByTestId("session-handoff-cmd")).toBeNull();
    expect(fetchFn).toHaveBeenCalledTimes(1);
  });

  it("says that the new terminal stays in the session's group", () => {
    const client = new QueryClient();
    client.setQueryData(["terms"], [mkTerm("t1", { session_id: "abc", group: "g1", group_name: "Corpora" })]);
    const panel = (sid: string) => (
      <QueryClientProvider client={client}>
        <HandoffPanel sessionId={sid} harness="omp" terminalAdmitted cwd="/w/a" />
      </QueryClientProvider>
    );
    const { rerender } = render(panel("abc"));
    expect(screen.getByTestId("session-handoff-group").textContent).toBe("The new session goes in the group Corpora.");
    rerender(panel("other"));
    expect(screen.queryByTestId("session-handoff-group")).toBeNull();
  });

  it("renders nothing for a harness outside the omp ⇄ Claude pair", () => {
    const fetchFn = stubFetch(200, out());
    const { container } = render(<HandoffPanel sessionId="abc" harness="codex" />);
    expect(container.firstChild).toBeNull();
    expect(fetchFn).not.toHaveBeenCalled();
  });
});

describe("HandoffPanel — Open in terminal", () => {
  const sid = "sid-1";
  const cwd = "/work/p";

  it("shows no button unless the lane is admitted and the cwd is known", () => {
    stubFetch(200, {});
    const { rerender } = render(<HandoffPanel sessionId={sid} harness="omp" cwd={cwd} />);
    expect(screen.queryByTestId("session-handoff-term-claude")).toBeNull();
    rerender(<HandoffPanel sessionId={sid} harness="omp" terminalAdmitted={false} cwd={cwd} />);
    expect(screen.queryByTestId("session-handoff-term-claude")).toBeNull();
    rerender(<HandoffPanel sessionId={sid} harness="omp" terminalAdmitted />);
    expect(screen.queryByTestId("session-handoff-term-claude")).toBeNull();
    rerender(<HandoffPanel sessionId={sid} harness="omp" terminalAdmitted cwd={null} />);
    expect(screen.queryByTestId("session-handoff-term-claude")).toBeNull();
    rerender(<HandoffPanel sessionId={sid} harness="omp" terminalAdmitted cwd={cwd} />);
    expect(screen.getByTestId("session-handoff-term-claude")).toBeTruthy();
  });

  it("launches nothing before the click, then POSTs /api/terms and mounts the lazy panel", async () => {
    const fetchFn = stubFetch(201, { id: "t7", cols: 120, rows: 40 });
    render(<HandoffPanel sessionId={sid} harness="omp" terminalAdmitted cwd={cwd} />);
    expect(fetchFn).not.toHaveBeenCalled();
    expect(screen.queryByTestId("mock-panel")).toBeNull();
    expect(mockPanelEvals).toBe(0);
    expect(screen.getByTestId("session-handoff-term-claude").getAttribute("title")).toContain(
      "--transplant --launch",
    );

    fireEvent.click(screen.getByTestId("session-handoff-term-claude"));
    const panel = await screen.findByTestId("mock-panel");
    expect(mockPanelEvals).toBe(1);
    expect(panel.getAttribute("data-term")).toBe("t7");
    expect(panel.getAttribute("data-harness")).toBe("claude");

    expect(fetchFn).toHaveBeenCalledTimes(1);
    const [url, init] = fetchFn.mock.calls[0];
    expect(String(url)).toBe("/api/terms");
    expect(init?.method).toBe("POST");
    const headers = init?.headers as Record<string, string>;
    expect(headers["X-Kb-Intent"]).toBe("terminal");
    expect(JSON.parse(String(init?.body))).toEqual({
      harness: "claude",
      cwd,
      handoff_from: sid,
    });

    // Close only unmounts the panel.
    fireEvent.click(screen.getByTestId("mock-panel-close"));
    expect(screen.queryByTestId("mock-panel")).toBeNull();
    expect(fetchFn).toHaveBeenCalledTimes(1);
  });

  it("a handoff into omp can be full screen where the runner takes it; one into Claude has no such choice", async () => {
    const fetchFn = stubFetch(201, { id: "t8", cols: 120, rows: 40 });
    setFullscreenHarnesses(["claude"]);
    const { rerender } = render(<HandoffPanel sessionId={sid} harness="claude" terminalAdmitted cwd={cwd} />);
    expect(screen.queryByTestId("session-handoff-fullscreen")).toBeNull();
    act(() => setFullscreenHarnesses(["claude", "omp"]));
    rerender(<HandoffPanel sessionId={sid} harness="omp" terminalAdmitted cwd={cwd} />);
    expect(screen.queryByTestId("session-handoff-fullscreen")).toBeNull();
    rerender(<HandoffPanel sessionId={sid} harness="claude" terminalAdmitted cwd={cwd} />);
    fireEvent.click(screen.getByTestId("session-handoff-fullscreen"));
    fireEvent.click(screen.getByTestId("session-handoff-term-omp"));
    await screen.findByTestId("mock-panel");
    expect(JSON.parse(String(fetchFn.mock.calls[0][1]?.body))).toEqual({
      harness: "omp",
      cwd,
      handoff_from: sid,
      renderer: "fullscreen",
    });
  });

  it("renders the launch error reason and mounts no panel", async () => {
    stubFetch(400, {
      type: "urn:kb:errors:bad-request",
      title: "Bad Request",
      detail: "cwd must be an absolute path",
    });
    render(<HandoffPanel sessionId={sid} harness="claude" terminalAdmitted cwd={cwd} />);
    fireEvent.click(screen.getByTestId("session-handoff-term-omp"));
    await waitFor(() => expect(screen.getByTestId("session-handoff-term-error")).toBeTruthy());
    expect(screen.getByTestId("session-handoff-term-error").textContent).toContain(
      "Bad Request: cwd must be an absolute path",
    );
    expect(screen.queryByTestId("mock-panel")).toBeNull();
    expect(screen.queryByTestId("session-handoff-error")).toBeNull();
  });
});

describe("HandoffDialog", () => {
  const had = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "showModal");
  beforeEach(() => {
    HTMLDialogElement.prototype.showModal = function showModal() {
      this.setAttribute("open", "");
    };
  });
  afterEach(() => {
    if (had) Object.defineProperty(HTMLDialogElement.prototype, "showModal", had);
    else delete (HTMLDialogElement.prototype as { showModal?: unknown }).showModal;
  });
  function Where() {
    return <output data-testid="where">{useLocation().pathname}</output>;
  }

  it.each([
    ["claude", "omp", "Continue in omp"],
    ["omp", "claude", "Continue in Claude Code"],
  ])("from %s: a launched terminal opens on its page, none is drawn in the dialog", async (harness, to, title) => {
    stubFetch(201, { id: "t7", cols: 120, rows: 40 });
    render(
      <MemoryRouter initialEntries={["/sessions/s1"]}>
        <Where />
        <HandoffDialog sessionId="s1" harness={harness} terminalAdmitted cwd="/srv/w" onClose={() => {}} />
      </MemoryRouter>,
    );
    expect(screen.getByRole("heading", { name: title })).toBeTruthy();
    fireEvent.click(screen.getByTestId(`session-handoff-term-${to}`));
    await waitFor(() => expect(screen.getByTestId("where").textContent).toBe("/terminals/t7"));
    expect(screen.queryByTestId("mock-panel")).toBeNull();
  });

  it("a launch that ends after the window was closed says so, and does not leave the page", async () => {
    let answer!: (r: Response) => void;
    const signals: (AbortSignal | null | undefined)[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((_url: string, init?: RequestInit) => {
        signals.push(init?.signal);
        return new Promise<Response>((r) => {
          answer = r;
        });
      }),
    );
    const told = vi.spyOn(toast, "ok");
    const page = (open: boolean) => (
      <MemoryRouter initialEntries={["/sessions/s1"]}>
        <Where />
        {open && <HandoffDialog sessionId="s1" harness="claude" terminalAdmitted cwd="/srv/w" onClose={() => {}} />}
      </MemoryRouter>
    );
    const { rerender } = render(page(true));
    fireEvent.click(screen.getByTestId("session-handoff-term-omp"));
    rerender(page(false));
    expect(signals.map((s) => s?.aborted)).toEqual([false]);
    await act(async () => {
      answer(new Response(JSON.stringify({ id: "t7", cols: 120, rows: 40 }), { status: 201, headers: { "Content-Type": "application/json" } }));
    });
    await waitFor(() => expect(told).toHaveBeenCalledTimes(1));
    expect(screen.getByTestId("where").textContent).toBe("/sessions/s1");
    act(() => told.mock.calls[0][1]!.onClick());
    expect(screen.getByTestId("where").textContent).toBe("/terminals/t7");
    told.mockRestore();
  });

  it("Close and Escape both close it", () => {
    const onClose = vi.fn();
    render(
      <MemoryRouter>
        <HandoffDialog sessionId="s1" harness="claude" onClose={onClose} />
      </MemoryRouter>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent(screen.getByTestId("session-handoff-dialog"), new Event("cancel", { cancelable: true }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});
