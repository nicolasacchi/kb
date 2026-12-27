// @vitest-environment jsdom
//
// The Ideas page against an in-memory stand-in for `/api/ideas`.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ProjectIdea } from "../../api/generated/ProjectIdea";
import { __resetToasts, peekToasts } from "../../lib/toast";

const rows = vi.hoisted(() => ({ list: [] as unknown[] }));
vi.mock("../hub/useSwitchRows", () => ({ useSwitchRows: () => rows.list }));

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
let sent: { method: string; url: string; body: unknown }[];
/** What the next start answers; null: it starts. */
let refusal: string | null;

beforeEach(() => {
  rows.list = [row("aaaa1111", "/srv/other"), row("bbbb2222", "/srv/demo"), row("cccc3333", "/srv/demo", "needs"), row("dddd4444", "/srv/demo", "idle", "codex")];
  store = [idea(1), idea(2, { body: "Why: it saves time" }), idea(3, { project: "site", cwd: undefined }), idea(4, { state: "done" })];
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
      if (method === "GET") return Response.json({ rev: 1, ideas: store });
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
    fireEvent.change(screen.getByTestId("ideas-harness"), { target: { value: "omp" } });
    fireEvent.click(item(2).getByTestId("idea-start"));
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: start(2), body: { harness: "omp" } }]));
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
    store = [idea(3, { cwd: undefined }), idea(5, { state: "started", started: { term: "bbbb2222", unix: 5, unsent: "It was not ready." } })];
    await open();
    expect((item(3).getByTestId("idea-start") as HTMLButtonElement).disabled).toBe(true);
    expect(item(5).getByTestId("idea-term").textContent).toBe("Started in Agent bbbb2222");
    expect(item(5).getByRole("alert").textContent).toBe("It was not ready.");
    expect(item(5).queryByTestId("idea-start")).toBeNull();
    fireEvent.click(item(5).getByTestId("idea-done"));
    await waitFor(() => expect(sent).toEqual([{ method: "PATCH", url: "/api/ideas/i_000000000005", body: { state: "done" } }]));
  });

  it("asks an agent for ideas, and only while it is free", async () => {
    await open();
    fireEvent.change(screen.getByTestId("ideas-ask"), { target: { value: "aaaa1111" } });
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: "/api/terms/aaaa1111/paste", body: { text: ASK_FOR_IDEAS, enter: true, if_free: true } }]));
  });

  it("adds one of yours with the folder of its project", async () => {
    await open();
    fireEvent.change(screen.getByTestId("ideas-add-title"), { target: { value: "A dark theme" } });
    fireEvent.change(screen.getByTestId("ideas-add-project"), { target: { value: "other" } });
    fireEvent.click(screen.getByTestId("ideas-add-go"));
    await waitFor(() => expect(sent).toEqual([{ method: "POST", url: "/api/ideas", body: { project: "other", title: "A dark theme", cwd: "/srv/other" } }]));
  });
});
