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

import { EndTerminalButton, type EndTarget } from "./TermControls";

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

  it("a stale row's Remove confirms with its own words, then kills once", async () => {
    confirmMock.mockResolvedValue(true);
    mount(target({ stale: true }));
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
