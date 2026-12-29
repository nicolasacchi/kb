// @vitest-environment jsdom
//
// The Ideas page against an in-memory stand-in for `/api/ideas`.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { IdeaQueue } from "../../api/generated/IdeaQueue";
import type { ProjectIdea } from "../../api/generated/ProjectIdea";
import { __resetToasts, peekToasts } from "../../lib/toast";

const rows = vi.hoisted(() => ({ list: [] as unknown[] }));
vi.mock("../hub/useSwitchRows", () => ({ useSwitchRows: () => rows.list }));

import { deviceZone } from "../push/device";
import { ASK_FOR_IDEAS } from "./ideas";
import { IdeasPage } from "./IdeasPage";

const row = (id: string, cwd: string, run = "idle", harness = "omp") => ({
  term: { id, cwd, harness, pane_dead: false, stale: false },
  title: `Agent ${id}`,
  project: cwd.split("/").pop(),
  run,
  live: null,
  activity: {},
});
const idea = (n: number, o: Partial<ProjectIdea> = {}): ProjectIdea => ({
  id: `i_00000000000${n}`,
  project: "demo",
  title: `Idea ${n}`,
  cwd: "/srv/demo",
  created_unix: n,
  state: "open",
  ...o,
});

let store: ProjectIdea[];
let queue: IdeaQueue;
let waits: string | undefined;
let sent: { method: string; url: string; body: unknown }[];
/** What the next start answers; null: it starts. */
let refusal: string | null;

beforeEach(() => {
  rows.list = [row("aaaa1111", "/srv/other"), row("bbbb2222", "/srv/demo"), row("cccc3333", "/srv/demo", "needs"), row("dddd4444", "/srv/demo", "idle", "codex")];
  store = [idea(1), idea(2, { body: "Why: it saves time" }), idea(3, { project: "site", cwd: undefined }), idea(4, { state: "done" })];
  queue = { on: false, at_once: 1, harness: "omp", ids: [] };
  waits = undefined;
  sent = [];
  refusal = null;
  localStorage.clear();
  __resetToasts();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      const body = typeof init?.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null;
      if (method !== "GET") sent.push({ method, url, body });
      if (url.endsWith("/paste")) return Response.json({ entered: true });
      if (method === "GET") return Response.json({ rev: 1, ideas: store, queue, waits });
      if (url.endsWith("/queue")) queue = { ...(body as unknown as IdeaQueue), ids: queue.ids };
      if (url.endsWith("/start") && refusal !== null) {
        return Response.json({ type: "urn:kb:errors:idea-not-started", title: "Conflict", detail: refusal }, { status: 409 });
      }
      return method === "DELETE" ? new Response(null, { status: 204 }) : Response.json(idea(9));
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function open(): Promise<void> {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <IdeasPage />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  await screen.findAllByTestId("idea");
}
const item = (n: number) => within(screen.getAllByTestId("idea").find((e) => e.dataset.idea === `i_00000000000${n}`)!);
const start = (n: number) => `/api/ideas/i_00000000000${n}/start`;

describe("the Ideas page", () => {
  it("lists what is not done by project, and starts one in a new session of the chosen tool", async () => {
    await open();
    expect(screen.getAllByTestId("ideas-project").map((e) => e.getAttribute("aria-label"))).toEqual(["site", "demo"]);
    expect(screen.queryByText("Idea 4")).toBeNull();
    fireEvent.click(item(2).getByTestId("idea-start"));
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: start(2), body: { harness: "omp" } }]));
  });

  it("keeps the tool and the model of new sessions on the daemon: another tool has other models", async () => {
    queue = { ...queue, model: "opus" };
    await open();
    fireEvent.click(item(1).getByTestId("idea-start"));
    await waitFor(() => expect(sent.map((s) => s.body)).toEqual([{ harness: "omp", model: "opus" }]));
    sent = [];
    const model = screen.getByTestId("ideas-model");
    fireEvent.change(model, { target: { value: "not a name" } });
    fireEvent.blur(model);
    expect(model.getAttribute("aria-invalid")).toBe("true");
    expect(sent).toEqual([]);
    fireEvent.change(model, { target: { value: "sonnet" } });
    fireEvent.keyDown(model, { key: "Enter" });
    fireEvent.change(screen.getByTestId("ideas-harness"), { target: { value: "claude" } });
    const how = { on: false, at_once: 1 };
    await waitFor(() =>
      expect(sent).toEqual([
        { method: "PUT", url: "/api/ideas/queue", body: { ...how, harness: "omp", model: "sonnet" } },
        { method: "PUT", url: "/api/ideas/queue", body: { ...how, harness: "claude" } },
      ]),
    );
  });

  it("puts ideas in line, one or the chosen ones, and says which place each has", async () => {
    queue = { ...queue, ids: ["i_000000000001"] };
    await open();
    expect(item(1).getByTestId("idea-place").textContent).toBe("In line: 1");
    expect(item(1).queryByTestId("idea-line")).toBeNull();
    expect((item(3).getByTestId("idea-line") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(item(2).getByTestId("idea-line"));
    await waitFor(() => expect(sent).toEqual([{ method: "PUT", url: "/api/ideas/i_000000000002/line", body: {} }]));
    sent = [];
    fireEvent.click(item(2).getByTestId("idea-choose"));
    fireEvent.click(screen.getByText("Put it in line"));
    await waitFor(() => expect(sent.map((s) => s.url)).toEqual(["/api/ideas/i_000000000002/line"]));
  });

  it("shows the line in its order and why nothing starts; it is turned on, turned around and left", async () => {
    queue = { ...queue, ids: ["i_000000000002", "i_000000000001"] };
    await open();
    const line = within(screen.getByTestId("ideas-line"));
    expect(line.getAllByTestId("ideas-line-item").map((e) => e.querySelector("span")?.textContent)).toEqual(["1. Idea 2", "2. Idea 1"]);
    expect(line.getByTestId("ideas-line-state").textContent).toContain("Turned off");
    fireEvent.click(line.getByTestId("ideas-line-on"));
    fireEvent.change(line.getByTestId("ideas-line-most"), { target: { value: "3" } });
    // The second keeps the first, which the page does not show yet.
    await waitFor(() =>
      expect(sent).toEqual([
        { method: "PUT", url: "/api/ideas/queue", body: { on: true, at_once: 1, harness: "omp" } },
        { method: "PUT", url: "/api/ideas/queue", body: { on: true, at_once: 3, harness: "omp" } },
      ]),
    );
    sent = [];
    fireEvent.click(line.getByTestId("ideas-line-first"));
    fireEvent.click(line.getAllByTestId("ideas-line-out")[0]);
    await waitFor(() =>
      expect(sent).toEqual([
        { method: "PUT", url: "/api/ideas/i_000000000001/line", body: { first: true } },
        { method: "DELETE", url: "/api/ideas/i_000000000002/line", body: null },
      ]),
    );
    cleanup();
    queue = { ...queue, on: true };
    waits = "Memory is short.";
    await open();
    expect(screen.getByTestId("ideas-line-state").textContent).toBe("The next one waits. Memory is short.");
  });

  it("starts them only at certain hours: the night first, both times changed on the clock they were set on", async () => {
    queue = { ...queue, on: true, ids: ["i_000000000001"] };
    await open();
    const on = (): HTMLInputElement => screen.getByTestId("ideas-hours-on");
    expect(on().checked).toBe(false);
    expect(screen.queryByTestId("ideas-hours-from")).toBeNull();
    fireEvent.click(on());
    const how = { on: true, at_once: 1, harness: "omp" };
    await waitFor(() => expect(sent.map((s) => s.body)).toEqual([{ ...how, hours: { from: 1380, to: 420, zone: deviceZone() } }]));
    cleanup();

    sent = [];
    const hours = { from: 1380, to: 420, zone: "Asia/Tokyo" };
    queue = { ...queue, hours };
    waits = "Outside its hours: it goes on at 23:00.";
    await open();
    expect(on().checked).toBe(true);
    expect(screen.getByTestId("ideas-line-state").textContent).toBe("The next one waits. Outside its hours: it goes on at 23:00.");
    expect(screen.getByTestId("ideas-hours-note").textContent).toContain("Asia/Tokyo");
    const from = screen.getByTestId<HTMLSelectElement>("ideas-hours-from");
    expect(from.selectedOptions[0].textContent).toBe("23:00");
    expect([...from.options].map((o) => o.value)).not.toContain("420");
    fireEvent.change(from, { target: { value: "1320" } });
    fireEvent.change(screen.getByTestId("ideas-hours-to"), { target: { value: "450" } });
    // Each keeps those before it, which the page does not show yet.
    fireEvent.change(screen.getByTestId("ideas-line-most"), { target: { value: "2" } });
    fireEvent.click(on());
    await waitFor(() =>
      expect(sent.map((s) => s.body)).toEqual([
        { ...how, hours: { ...hours, from: 1320 } },
        { ...how, hours: { ...hours, from: 1320, to: 450 } },
        { ...how, at_once: 2, hours: { ...hours, from: 1320, to: 450 } },
        { ...how, at_once: 2 },
      ]),
    );
  });

  it("starts the chosen ones each in its own session, and stops at the first refusal", async () => {
    await open();
    fireEvent.click(item(1).getByTestId("idea-choose"));
    fireEvent.click(item(2).getByTestId("idea-choose"));
    fireEvent.click(screen.getByText("Start 2 in parallel"));
    await waitFor(() => expect(sent.map((s) => s.url)).toEqual([start(2), start(1)]));
    await waitFor(() => expect(peekToasts()[0]?.msg).toContain("Started 2"));

    refusal = "8 terminals are open, the limit is 8.";
    sent = [];
    fireEvent.click(item(1).getByTestId("idea-choose"));
    fireEvent.click(item(2).getByTestId("idea-choose"));
    fireEvent.click(screen.getByText("Start 2 in parallel"));
    await waitFor(() => expect(peekToasts().some((t) => t.msg.includes("Started 0 of 2") && t.msg.includes("the limit is 8"))).toBe(true));
    expect(sent).toHaveLength(1);
  });

  it("gives one to an agent that can take it: those of its project first, none that asks something", async () => {
    await open();
    const give = item(1).getByTestId("idea-give") as HTMLSelectElement;
    expect([...give.options].map((o) => o.value)).toEqual(["", "bbbb2222", "aaaa1111"]);
    refusal = "The agent asks something first. The message was not sent.";
    fireEvent.change(give, { target: { value: "bbbb2222" } });
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: start(1), body: { term: "bbbb2222" } }]));
    expect((await item(1).findByTestId("idea-failed")).textContent).toBe(refusal);
  });

  it("one without a folder can only be given to an agent; a started one names its terminal and what went wrong", async () => {
    store = [idea(3, { cwd: undefined }), idea(5, { state: "started", started: { term: "bbbb2222", unix: 5, unsent: "It was not ready." } }), idea(6, { state: "started", started: { term: "", unix: 6, by_line: true } })];
    await open();
    expect((item(3).getByTestId("idea-start") as HTMLButtonElement).disabled).toBe(true);
    expect(item(5).getByTestId("idea-term").textContent).toBe("Started in Agent bbbb2222");
    expect(item(5).getByRole("alert").textContent).toBe("It was not ready.");
    expect(item(5).queryByTestId("idea-start")).toBeNull();
    expect(item(6).queryByTestId("idea-term")).toBeNull();
    expect(item(6).getByText("Starting…")).toBeTruthy();
    fireEvent.click(item(5).getByTestId("idea-done"));
    await waitFor(() => expect(sent).toEqual([{ method: "PATCH", url: "/api/ideas/i_000000000005", body: { state: "done" } }]));
  });

  it("asks an agent for ideas, and only while it is free", async () => {
    await open();
    fireEvent.change(screen.getByTestId("ideas-ask"), { target: { value: "aaaa1111" } });
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: "/api/terms/aaaa1111/paste", body: { text: ASK_FOR_IDEAS, enter: true, if_free: true } }]));
  });

  it("an agent in a working copy is one of the project, and a new idea still gets the project's own folder", async () => {
    const copy = row("eeee5555", "/srv/copies/fix-1");
    rows.list = [row("aaaa1111", "/srv/other"), { ...copy, term: { ...copy.term, project: "demo" } }, row("bbbb2222", "/srv/demo")];
    store = [idea(1, { cwd: undefined })];
    await open();
    const give = item(1).getByTestId("idea-give") as HTMLSelectElement;
    expect([...give.options].map((o) => o.value)).toEqual(["", "eeee5555", "bbbb2222", "aaaa1111"]);
    fireEvent.change(screen.getByTestId("ideas-add-title"), { target: { value: "A dark theme" } });
    fireEvent.change(screen.getByTestId("ideas-add-project"), { target: { value: "demo" } });
    fireEvent.click(screen.getByTestId("ideas-add-go"));
    await waitFor(() => expect(sent.at(-1)?.body).toEqual({ project: "demo", title: "A dark theme", cwd: "/srv/demo" }));
  });

  it("adds one of yours with the folder of its project", async () => {
    await open();
    fireEvent.change(screen.getByTestId("ideas-add-title"), { target: { value: "A dark theme" } });
    fireEvent.change(screen.getByTestId("ideas-add-project"), { target: { value: "other" } });
    fireEvent.click(screen.getByTestId("ideas-add-go"));
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: "/api/ideas", body: { project: "other", title: "A dark theme", cwd: "/srv/other" } }]));
  });
});
