// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";

const live = vi.hoisted(() => ({ rows: [] as unknown[] }));
const detailMock = vi.hoisted(() => ({ detail: null as unknown }));
const phone = vi.hoisted(() => ({ on: false }));
const confirmMock = vi.hoisted(() => ({ fn: vi.fn(async () => true) }));
/** The shared terminals list the Send gate reads: this rail's terminal is `t1`. */
const termsMock = vi.hoisted(() => ({ terms: [] as unknown[], isLoading: false, isError: false }));
vi.mock("../../useTerms", () => ({ useTerms: () => ({ terms: termsMock.terms, isLoading: termsMock.isLoading, isError: termsMock.isError }) }));
vi.mock("../../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: live.rows, loading: false }) }));
vi.mock("../../../hooks/useSessionHead", () => ({ useSessionHead: () => ({ detail: detailMock.detail, loading: false }) }));
vi.mock("../../../hooks/useIsMobile", () => ({ usePhonePanel: () => phone.on }));
vi.mock("../../../components/ConfirmProvider", () => ({ useConfirm: () => confirmMock.fn }));

import { NowQueueSeam, STALE_CAPTION } from "./NowQueueSeam";
import { TermRailContext } from "../context";
import { termPromptsKey } from "../../prompts/promptsApi";
import { clearDrafts } from "../../drafts";
import type { WhenDone } from "../../../api/generated/WhenDone";

interface Item {
  id: string;
  text: string;
  created_at: number;
  done_at: number | null;
  order: number;
  when_done?: WhenDone;
}
interface Server {
  rev: number;
  items: Item[];
  calls: { method: string; url: string; body: Record<string, unknown> | null; ifMatch: string | null }[];
  /** Force the next PATCH to answer 412. */
  stale: number;
  /** Status the paste route answers (200 by default). */
  pasteStatus?: number;
}
let srv: Server;
let nextId = 1;

const mkItem = (text: string, done: number | null = null): Item => ({ id: `q_${String(nextId++).padStart(12, "0")}`, text, created_at: 1, done_at: done, order: 0 });
const view = () => ({ project: "demo", rev: srv.rev, items: srv.items.map((i, order) => ({ ...i, order })) });
const respond = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

function installFetch() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const method = init?.method ?? "GET";
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null;
      const h = (init?.headers ?? {}) as Record<string, string>;
      srv.calls.push({ method, url, body, ifMatch: h["If-Match"] ?? null });
      if (/\/api\/terms\/[^/]+\/(paste|enter|keys)$/.test(url)) return respond(srv.pasteStatus ?? 200, srv.pasteStatus ? { type: "urn:kb:errors:terminal-conflict", title: "Conflict", detail: "pane busy" } : {});
      const m = /\/api\/term-prompts\/demo(?:\/(q_[0-9a-f_]+))?$/.exec(url);
      if (!m) return respond(404, {});
      const id = m[1];
      if (method === "GET") return respond(200, view());
      if (method === "POST") {
        srv.items.push(mkItem(String(body?.text ?? "").trim()));
        srv.rev += 1;
        return respond(201, view());
      }
      if (srv.stale > 0 || h["If-Match"] !== `"${srv.rev}"`) {
        srv.stale = Math.max(0, srv.stale - 1);
        return respond(412, { type: "urn:kb:errors:prompts-stale", title: "Precondition Failed", detail: "changed", rev: srv.rev });
      }
      const idx = srv.items.findIndex((i) => i.id === id);
      if (idx < 0) return respond(404, { type: "urn:kb:errors:prompt-not-found", title: "Not Found", detail: "no such prompt" });
      if (method === "DELETE") srv.items.splice(idx, 1);
      else {
        const it = srv.items[idx];
        if (typeof body?.text === "string") it.text = body.text;
        if (typeof body?.done === "boolean") it.done_at = body.done ? 9 : null;
        if (typeof body?.arm === "string") it.when_done = { term_id: body.arm, session_id: "sid-1", armed_at: 1, state: "armed" };
        if (body?.disarm === true) delete it.when_done;
        if (typeof body?.position === "number") {
          srv.items.splice(idx, 1);
          srv.items.splice(body.position, 0, it);
        }
      }
      srv.rev += 1;
      return respond(200, view());
    }),
  );
}

let qc: QueryClient;
/** `null` = a terminal with no bound session (the default is the bound `sid-1`). */
function mount(sid: string | null = "sid-1", onPasted?: () => void): ReactElement {
  return (
    <QueryClientProvider client={qc}>
      <TermRailContext.Provider value={{ termId: "t1", harness: "omp", sid: sid ?? undefined, ...(onPasted ? { onPasted } : {}) }}>
        <NowQueueSeam />
      </TermRailContext.Provider>
    </QueryClientProvider>
  );
}

const texts = () => screen.queryAllByTestId("queue-text").map((e) => e.textContent);
const apiCalls = (kind: string) => srv.calls.filter((c) => c.url.includes(kind));

beforeEach(() => {
  nextId = 1;
  srv = { rev: 0, items: [], calls: [], stale: 0 };
  live.rows = [{ session_id: "sid-1", blocked: false }];
  termsMock.terms = [{ id: "t1", pane_dead: false, stale: false }];
  termsMock.isLoading = false;
  termsMock.isError = false;
  detailMock.detail = { project_slug: "demo" };
  phone.on = false;
  confirmMock.fn = vi.fn(async () => true);
  qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  installFetch();
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.unstubAllGlobals();
});

function seed(...t: string[]): void {
  for (const x of t) srv.items.push(mkItem(x));
  srv.rev = t.length;
}

describe("NowQueueSeam", () => {
  it("keeps the reserved seam identity and states its freshness", async () => {
    seed("one");
    render(mount());
    const sec = await screen.findByTestId("now-queue");
    expect(sec.getAttribute("data-seam")).toBe("pqui");
    expect(sec.hidden).toBe(false);
    expect(screen.getByTestId("now-fresh-queue").textContent).toBe("synced by the daemon");
  });

  it("a prompt being added cannot be added again by a tab that comes back before the answer", async () => {
    let answer!: () => void;
    const held = new Promise<void>((r) => {
      answer = r;
    });
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      if (init?.method === "POST") {
        const reply = await real(url, init);
        await held;
        return reply;
      }
      return real(url, init);
    });
    const adds = () => srv.calls.filter((c) => c.method === "POST");
    const one = render(mount());
    fireEvent.change(await screen.findByTestId("queue-input"), { target: { value: "once only" } });
    fireEvent.click(screen.getByTestId("queue-add"));
    await waitFor(() => expect(adds()).toHaveLength(1));
    one.unmount();
    render(mount());
    expect(((await screen.findByTestId("queue-input")) as HTMLTextAreaElement).value).toBe("once only");
    expect((screen.getByTestId("queue-add") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.submit(screen.getByTestId("queue-add").closest("form")!);
    answer();
    await waitFor(() => expect((screen.getByTestId("queue-input") as HTMLTextAreaElement).value).toBe(""));
    expect(adds()).toHaveLength(1);
  });

  it("lists open items in stored order, done items in a collapsed Done group", async () => {
    srv.items = [mkItem("first"), mkItem("old", 5), mkItem("second")];
    srv.rev = 3;
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["first", "second"]));
    const done = screen.getByTestId("queue-done") as HTMLDetailsElement;
    expect(done.open).toBe(false);
    expect(within(done).getByText("Done (1)")).toBeTruthy();
    expect(screen.getByTestId("queue-done-text").textContent).toBe("old");
  });

  it("adds a prompt (button disabled when blank or over the byte cap)", async () => {
    render(mount());
    const add = (await screen.findByTestId("queue-add")) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    const input = screen.getByTestId("queue-input") as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: "a".repeat(8193) } });
    expect(add.disabled).toBe(true);
    expect(screen.getByTestId("queue-count").getAttribute("data-over")).toBe("1");
    fireEvent.change(input, { target: { value: "ship it" } });
    expect(add.disabled).toBe(false);
    fireEvent.click(add);
    await waitFor(() => expect(texts()).toEqual(["ship it"]));
    expect(input.value).toBe("");
    expect(apiCalls("term-prompts")[1]).toMatchObject({ method: "POST", body: { text: "ship it" } });
  });

  it("edits inline, moves, deletes (through the confirm host) and reopens", async () => {
    seed("a", "b");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["a", "b"]));
    // Edit
    fireEvent.click(screen.getAllByTestId("queue-edit")[0]);
    fireEvent.change(screen.getByTestId("queue-edit-input"), { target: { value: "a2" } });
    fireEvent.click(screen.getByTestId("queue-save"));
    await waitFor(() => expect(texts()).toEqual(["a2", "b"]));
    expect(srv.calls.at(-1)).toMatchObject({ method: "PATCH", body: { text: "a2" }, ifMatch: '"2"' });
    // Move the second item up: position = its neighbour's index.
    fireEvent.click(screen.getAllByTestId("queue-up")[1]);
    await waitFor(() => expect(texts()).toEqual(["b", "a2"]));
    expect(srv.calls.at(-1)?.body).toEqual({ position: 0 });
    // The ends cannot move.
    expect((screen.getAllByTestId("queue-up")[0] as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getAllByTestId("queue-down")[1] as HTMLButtonElement).disabled).toBe(true);
    // Delete asks the confirm host (never window.confirm).
    const winConfirm = vi.spyOn(window, "confirm");
    fireEvent.click(screen.getAllByTestId("queue-delete")[0]);
    await waitFor(() => expect(texts()).toEqual(["a2"]));
    expect(confirmMock.fn).toHaveBeenCalledTimes(1);
    expect(winConfirm).not.toHaveBeenCalled();
    // A declined confirm deletes nothing.
    confirmMock.fn.mockResolvedValueOnce(false);
    fireEvent.click(screen.getAllByTestId("queue-delete")[0]);
    await act(async () => {});
    expect(texts()).toEqual(["a2"]);
  });

  it("renders hostile prompt text as text nodes", async () => {
    const tag = "kb-prompt";
    const evil = `<img src=x onerror="alert(1)"> <template id="${tag}">x</template>`;
    seed(evil);
    const { container } = render(mount());
    await waitFor(() => expect(texts()).toEqual([evil]));
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("template")).toBeNull();
    expect(screen.getByTestId("queue-text").children.length).toBe(0);
  });

  it("a 412 shows the honest caption and refetches (never auto-retries an edit)", async () => {
    seed("a");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["a"]));
    srv.items[0].text = "changed elsewhere";
    srv.rev = 7;
    fireEvent.click(screen.getByTestId("queue-edit"));
    fireEvent.change(screen.getByTestId("queue-edit-input"), { target: { value: "mine" } });
    fireEvent.click(screen.getByTestId("queue-save"));
    await waitFor(() => expect(screen.getByTestId("queue-note").textContent).toBe(STALE_CAPTION));
    expect(apiCalls("term-prompts").filter((c) => c.method === "PATCH")).toHaveLength(1);
    await waitFor(() => expect(qc.getQueryData<{ rev: number }>(termPromptsKey("demo"))?.rev).toBe(7));
    expect(srv.items[0].text).toBe("changed elsewhere");
  });

  it("Send pastes one line WITHOUT Enter, then marks the item done", async () => {
    seed("first", "line one\nline two");
    render(mount());
    await waitFor(() => expect(texts()).toHaveLength(2));
    fireEvent.click(screen.getAllByTestId("queue-send")[1]);
    await waitFor(() => expect(screen.getByTestId("queue-done-text").textContent).toBe("line one\nline two"));
    const pastes = apiCalls("/paste");
    expect(pastes).toHaveLength(1);
    expect(pastes[0].body).toEqual({ text: "line one line two" });
    expect(apiCalls("/enter")).toHaveLength(0);
    expect(screen.getByTestId("queue-note").textContent).toBe("Sent as one line (line breaks removed)");
    expect(texts()).toEqual(["first"]);
  });

  it("PHONE PATH: with the phone panel on, a two-line prompt is one /paste with no CR/LF, no `enter`, no /enter request", async () => {
    phone.on = true;
    seed("alpha\r\nbeta\ngamma");
    render(mount());
    await waitFor(() => expect(texts()).toHaveLength(1));
    expect(screen.getByTestId("now-queue-body").getAttribute("data-phone")).toBe("1");
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(apiCalls("/paste")).toHaveLength(1));
    const body = apiCalls("/paste")[0].body as Record<string, unknown>;
    expect(String(body.text)).not.toMatch(/[\r\n]/);
    expect("enter" in body).toBe(false);
    expect(apiCalls("/enter")).toHaveLength(0);
    expect(apiCalls("/keys")).toHaveLength(0);
  });

  it("Send calls onPasted once on success; a failed paste and a blocked Send never do", async () => {
    const onPasted = vi.fn();
    seed("go");
    render(mount("sid-1", onPasted));
    await waitFor(() => expect(texts()).toEqual(["go"]));
    srv.pasteStatus = 409;
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(apiCalls("/paste")).toHaveLength(1));
    await waitFor(() => expect(screen.getByTestId("queue-note").textContent).toBe("pane busy"));
    expect(onPasted).not.toHaveBeenCalled();
    srv.pasteStatus = undefined;
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(screen.getByTestId("queue-done-text").textContent).toBe("go"));
    expect(onPasted).toHaveBeenCalledTimes(1);
  });

  it("a stale done-mark after the paste refetches, retries once and never pastes twice", async () => {
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    srv.stale = 1;
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(screen.getByTestId("queue-done-text").textContent).toBe("go"));
    expect(apiCalls("/paste")).toHaveLength(1);
    expect(apiCalls("term-prompts").filter((c) => c.method === "PATCH")).toHaveLength(2);
  });

  it("a blocked session disables Send and says why", async () => {
    live.rows = [{ session_id: "sid-1", blocked: true }];
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    expect((screen.getByTestId("queue-send") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("queue-blocked").textContent).toBe("Session is waiting on you; answer it first");
    fireEvent.click(screen.getByTestId("queue-send"));
    await act(async () => {});
    expect(apiCalls("/paste")).toHaveLength(0);
  });

  // The same gate and the same sentences as the Conversation tab's resend (resend/useSendGate.ts).
  it.each([
    ["stale (its holder does not answer)", { id: "t1", pane_dead: false, stale: true }],
    ["ended (its pane is dead)", { id: "t1", pane_dead: true, stale: false }],
  ])("a terminal that is %s disables Send, says it is not running and pastes nothing", async (_what, term) => {
    termsMock.terms = [term];
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    expect((screen.getByTestId("queue-send") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("queue-blocked").textContent).toBe("Terminal is not running");
    fireEvent.click(screen.getByTestId("queue-send"));
    await act(async () => {});
    expect(apiCalls("/paste")).toHaveLength(0);
    // The rest of the queue still works beside a terminal that is gone.
    expect((screen.getByTestId("queue-edit") as HTMLButtonElement).disabled).toBe(false);
  });

  it("not running outranks blocked, and a terminal that answers again enables Send", async () => {
    live.rows = [{ session_id: "sid-1", blocked: true }];
    termsMock.terms = [{ id: "t1", pane_dead: false, stale: true }];
    seed("go");
    const view = render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    expect(screen.getByTestId("queue-blocked").textContent).toBe("Terminal is not running");

    live.rows = [{ session_id: "sid-1", blocked: false }];
    termsMock.terms = [{ id: "t1", pane_dead: false, stale: false }];
    view.rerender(mount());
    expect(screen.queryByTestId("queue-blocked")).toBeNull();
    expect((screen.getByTestId("queue-send") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(apiCalls("/paste")).toHaveLength(1));
  });

  // A terminal the list does not name is UNKNOWN, not gone: it is live in front of the reader.
  it.each([
    ["the terminals list could not be read", { terms: [] as unknown[], isError: true }],
    ["the terminal is not listed yet (just launched)", { terms: [{ id: "t-other", pane_dead: false, stale: false }], isError: false }],
  ])("when %s, Send stays enabled, says nothing and pastes", async (_what, list) => {
    termsMock.terms = list.terms;
    termsMock.isError = list.isError;
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    expect(screen.queryByTestId("queue-blocked")).toBeNull();
    expect((screen.getByTestId("queue-send") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(apiCalls("/paste")).toHaveLength(1));
    await waitFor(() => expect(screen.getByTestId("queue-done-text").textContent).toBe("go"));
  });

  it("an unknown terminal that really is gone is answered by the daemon, and that answer is shown", async () => {
    termsMock.terms = [];
    termsMock.isError = true;
    srv.pasteStatus = 409;
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(screen.getByTestId("queue-note").textContent).toBe("pane busy"));
    expect(texts()).toEqual(["go"]);
  });

  it("an unknown terminal whose session is waiting on the operator is still blocked", async () => {
    termsMock.terms = [];
    live.rows = [{ session_id: "sid-1", blocked: true }];
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    expect(screen.getByTestId("queue-blocked").textContent).toBe("Session is waiting on you; answer it first");
    expect((screen.getByTestId("queue-send") as HTMLButtonElement).disabled).toBe(true);
  });

  it("while the terminals list is still loading Send waits and says so, never that the terminal is gone", async () => {
    termsMock.terms = [];
    termsMock.isLoading = true;
    seed("go");
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["go"]));
    expect((screen.getByTestId("queue-send") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByTestId("queue-blocked").textContent).toBe("Loading terminal...");
  });

  it("an unbound terminal, or a session with no valid project, makes no request", async () => {
    const { unmount } = render(mount(null));
    expect(screen.getByTestId("now-queue-unbound").textContent).toBe("No project folder is known for this terminal yet, so the queue is unavailable");
    unmount();
    detailMock.detail = { project_slug: "Not A Slug" };
    render(mount("sid-1"));
    expect(await screen.findByTestId("now-queue-unbound")).toBeTruthy();
    await act(async () => {});
    // Only the session card read (a 404 here) may have been made: no queue request.
    expect(srv.calls.filter((c) => c.url.includes("/api/term-prompts"))).toHaveLength(0);
  });

  it("shows the empty state for a project with no prompts", async () => {
    render(mount());
    expect(await screen.findByText("No saved prompts")).toBeTruthy();
  });
});

describe("Send when done", () => {
  it("marks the item while the agent works; a marked one can be cancelled but not sent by hand", async () => {
    live.rows = [{ session_id: "sid-1", term: "t1", state: "working", blocked: false }];
    seed("a");
    render(mount());
    fireEvent.click(await screen.findByTestId("queue-when-done"));
    expect((await screen.findByTestId("when-done-note")).textContent).toBe("Goes when the agent is done.");
    expect(apiCalls("term-prompts").find((c) => c.method === "PATCH")?.body).toEqual({ arm: "t1" });
    expect(screen.queryByTestId("queue-send")).toBeNull();
    fireEvent.click(screen.getByTestId("when-done-keep"));
    expect(await screen.findByTestId("queue-send")).toBeTruthy();
    expect(texts()).toEqual(["a"]);
    expect(apiCalls("/paste")).toHaveLength(0);
  });

  it("is not offered when the agent is free", async () => {
    live.rows = [{ session_id: "sid-1", term: "t1", state: "waiting", blocked: false }];
    seed("a");
    render(mount());
    expect(await screen.findByTestId("queue-send")).toBeTruthy();
    expect(screen.queryByTestId("queue-when-done")).toBeNull();
  });
});

describe("unsent text (drafts.ts)", () => {
  it("a new prompt and an edit wait while the tab is off the page, and end when they are saved or cancelled", async () => {
    seed("a");
    const one = render(mount());
    await waitFor(() => expect(texts()).toEqual(["a"]));
    fireEvent.change(screen.getByTestId("queue-input"), { target: { value: "half a prompt" } });
    fireEvent.click(screen.getByTestId("queue-edit"));
    fireEvent.change(screen.getByTestId("queue-edit-input"), { target: { value: "a, but better" } });
    one.unmount();
    const two = render(mount());
    expect(((await screen.findByTestId("queue-edit-input")) as HTMLTextAreaElement).value).toBe("a, but better");
    expect((screen.getByTestId("queue-input") as HTMLTextAreaElement).value).toBe("half a prompt");
    fireEvent.click(screen.getByTestId("queue-cancel"));
    fireEvent.click(screen.getByTestId("queue-add"));
    await waitFor(() => expect(texts()).toEqual(["a", "half a prompt"]));
    two.unmount();
    render(mount());
    await waitFor(() => expect(texts()).toEqual(["a", "half a prompt"]));
    expect((screen.getByTestId("queue-input") as HTMLTextAreaElement).value).toBe("");
    expect(screen.queryByTestId("queue-edit-input")).toBeNull();
  });
});
