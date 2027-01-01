// @vitest-environment jsdom
//
// FUTERMLIST — the End action and its button (the kill route is real
// server-side; here fetch is a recording stub). HUBACT: an ended row's Remove
// has its own words.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { toast } from "../lib/toast";

const confirmMock = vi.fn<(o: { title: string; body: unknown; confirmLabel?: string }) => Promise<boolean>>();
let confirmHost = true;
vi.mock("./ConfirmProvider", () => ({
  useConfirm: () => confirmMock,
  useConfirmOptional: () => (confirmHost ? confirmMock : null),
}));

import { noteOpenRuns } from "../terminal/convview/openRuns";
import { RUNS_END_TOO, EndTerminalButton, NOT_ANSWERING_END, endConfirm, endWord, type EndTarget } from "./TermControls";

type Call = { method: string; url: string; intent: string | null; hasBody: boolean };
let calls: Call[];
let killReply: { status: number; body: unknown };

beforeEach(() => {
  calls = [];
  killReply = { status: 200, body: { exit_code: 0 } };
  confirmMock.mockReset();
  confirmHost = true;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string | URL, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      calls.push({
        method: init?.method ?? "GET",
        url: String(url),
        intent: headers.get("X-Kb-Intent"),
        hasBody: init?.body != null,
      });
      return new Response(JSON.stringify(killReply.body), {
        status: killReply.status,
        statusText: killReply.status === 200 ? "OK" : "Err",
        headers: { "Content-Type": "application/json" },
      });
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const target = (o: Partial<EndTarget> = {}): EndTarget => ({
  termId: "t1",
  harness: "claude",
  cwd: "/srv/work/alpha",
  ...o,
});
const mount = (t: EndTarget = target(), onEnded?: () => void) =>
  render(<EndTerminalButton target={t} onEnded={onEnded} />);
const posts = () => calls.filter((c) => c.method === "POST");

describe("EndTerminalButton without a confirm host", () => {
  it("renders nothing (never a destructive control with no prompt)", () => {
    confirmHost = false;
    const { container } = mount();
    expect(container.innerHTML).toBe("");
  });

  it("with a host it is one End button", () => {
    const { container } = mount();
    expect(container.querySelectorAll('[data-testid="kb-term-end"]')).toHaveLength(1);
  });
});

describe("End terminal", () => {
  it("says that the commands under its answers end too, only when there are some", async () => {
    confirmMock.mockResolvedValue(false);
    mount();
    noteOpenRuns("t1", 1);
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(confirmMock.mock.calls[0][0].body).toContain(RUNS_END_TOO);
    noteOpenRuns("t1", 0);
    await waitFor(() => expect((screen.getByRole("button") as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(2));
    expect(confirmMock.mock.calls[1][0].body).not.toContain(RUNS_END_TOO);
  });

  it("opens the confirm first and sends nothing before the answer", async () => {
    let resolve: (v: boolean) => void = () => {};
    confirmMock.mockImplementation(() => new Promise<boolean>((r) => (resolve = r)));
    mount();
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(confirmMock.mock.calls[0][0].title).toBe("End terminal");
    expect(String(confirmMock.mock.calls[0][0].body)).toContain("claude");
    expect(String(confirmMock.mock.calls[0][0].body)).toContain("/srv/work/alpha");
    expect(posts()).toEqual([]);
    resolve(false);
  });

  it("Cancel sends zero POSTs", async () => {
    confirmMock.mockResolvedValue(false);
    mount();
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
  });

  it("Confirm sends exactly one POST /api/terms/{id}/kill with the intent header and no body", async () => {
    confirmMock.mockResolvedValue(true);
    const onEnded = vi.fn();
    mount(target(), onEnded);
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url).toBe("/api/terms/t1/kill");
    expect(posts()[0].intent).toBe("terminal");
    expect(posts()[0].hasBody).toBe(false);
    await waitFor(() => expect(onEnded).toHaveBeenCalledTimes(1));
  });

  it("a double click while the confirm is open asks once and kills once", async () => {
    confirmMock.mockResolvedValue(true);
    mount();
    const b = screen.getByTestId("kb-term-end");
    fireEvent.click(b);
    fireEvent.click(b);
    await waitFor(() => expect(posts()).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(posts()).toHaveLength(1);
  });

  it("a 200 with exit_code null (the holder was already gone) is success: no toast", async () => {
    confirmMock.mockResolvedValue(true);
    killReply = { status: 200, body: { exit_code: null } };
    const err = vi.spyOn(toast, "err");
    mount();
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(err).not.toHaveBeenCalled();
  });

  it("a failure toasts the error, does not report success, and the button is usable again", async () => {
    confirmMock.mockResolvedValue(true);
    killReply = { status: 502, body: { type: "urn:kb:errors:runner", title: "Bad Gateway", detail: "runner down" } };
    const err = vi.spyOn(toast, "err");
    const onEnded = vi.fn();
    mount(target(), onEnded);
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toContain("runner down");
    expect(onEnded).not.toHaveBeenCalled();
    await waitFor(() => expect((screen.getByTestId("kb-term-end") as HTMLButtonElement).disabled).toBe(false));
  });

  it("a terminal that is not answering offers Remove (reap-only), and its confirm says it is left alone if running", async () => {
    confirmMock.mockResolvedValue(true);
    mount(target({ stale: true }));
    // BPH-A4: Remove, but reap-only: nobody knows it stopped, and a holder that answers is never ended.
    expect(screen.getByTestId("kb-term-end").textContent).toBe("Remove");
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(confirmMock.mock.calls[0][0].title).toBe("Remove terminal");
    // BPH-A4: reap-only, so a holder that answers is never ended by this click.
    expect(posts()[0].url).toBe("/api/terms/t1/kill?only=stale");
  });

  it("a stale Remove whose holder answered says it is alive, ends nothing and refreshes the list (BPH-A4)", async () => {
    confirmMock.mockResolvedValue(true);
    killReply = {
      status: 409,
      body: { type: "urn:kb:errors:terminal-not-stale", title: "Conflict", detail: "the holder answers" },
    };
    const err = vi.spyOn(toast, "err");
    const onEnded = vi.fn();
    mount(target({ stale: true }), onEnded);
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(err).toHaveBeenCalledTimes(1));
    expect(String(err.mock.calls[0][0])).toContain("is alive");
    expect(posts()).toHaveLength(1);
    expect(posts()[0].url).toBe("/api/terms/t1/kill?only=stale");
    await waitFor(() => expect(onEnded).toHaveBeenCalledTimes(1));
  });

  it("a live End and an ended (pane-dead) Remove keep the plain kill, no query (BPH-A4)", async () => {
    confirmMock.mockResolvedValue(true);
    mount(target({ ended: true }));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    expect(posts()[0].url).toBe("/api/terms/t1/kill");
  });

  it("declining that confirm sends nothing", async () => {
    confirmMock.mockResolvedValue(false);
    mount(target({ stale: true }));
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    await new Promise((r) => setTimeout(r, 30));
    expect(posts()).toEqual([]);
  });

  it("the words follow what is known: only a live row says End; a reported exit is Remove even on a row that also stopped answering", () => {
    expect(endWord({})).toBe("End");
    expect(endWord({ stale: true })).toBe("Remove");
    expect(endWord({ ended: true })).toBe("Remove");
    expect(endWord({ ended: true, stale: true })).toBe("Remove");
    expect(endConfirm(target({ ended: true, stale: true })).title).toBe("Remove ended terminal");
    // No confirm claims a terminal that is only not answering has no process.
    const unanswering = endConfirm(target({ stale: true }));
    expect(String(unanswering.body).startsWith(NOT_ANSWERING_END)).toBe(true);
    expect(String(unanswering.body)).not.toMatch(/no process|has ended/i);
    expect(String(endConfirm(target()).body)).toContain("its process stops");
    expect(String(endConfirm(target({ loss: "The rest is lost." })).body)).toMatch(/Close only disconnects\. The rest is lost\.$/);
  });

  it("the confirm names the terminal when it has a name: two of one harness in one folder read differently", () => {
    for (const over of [{}, { ended: true }, { stale: true }]) {
      expect(String(endConfirm(target({ ...over, name: "Fix login" })).body)).toContain("“Fix login”");
      expect(String(endConfirm(target(over)).body)).not.toContain("“");
    }
  });

  it("an ended row's Remove says it clears the ended entry and its exit status", async () => {
    confirmMock.mockResolvedValue(true);
    mount(target({ ended: true }));
    expect(screen.getByTestId("kb-term-end").textContent).toBe("Remove");
    fireEvent.click(screen.getByTestId("kb-term-end"));
    await waitFor(() => expect(posts()).toHaveLength(1));
    const o = confirmMock.mock.calls[0][0];
    expect(o.title).toBe("Remove ended terminal");
    expect(String(o.body)).toContain("ended entry");
    expect(String(o.body)).toContain("exit status");
    expect(o.confirmLabel).toBe("Remove");
  });
});
