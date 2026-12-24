// @vitest-environment jsdom
// BINDFIX — every rail tab x the three states a terminal can be in:
//   S0  nothing bound (sid null)            S1  bound, no capture yet (card `capture_pending`)
//   S2  bound and captured                  P   a PRESUMED (hinted) binding: reads only, captioned.
// Every cell must show real content or a designed state, never a red error, and
// a presumed session id must never reach a write (queue, board answer, resend).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { ReactElement } from "react";

const h = vi.hoisted(() => ({ live: { rows: [] as unknown[] }, terms: { rows: [] as unknown[] } }));
vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => async () => true,
  useConfirmOptional: () => async () => true,
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: h.live.rows, loading: false }) }));
vi.mock("../useTerms", () => ({ useTerms: () => ({ terms: h.terms.rows, isLoading: false, isError: false }) }));
vi.mock("../../hooks/useIsMobile", () => ({ usePhonePanel: () => false, useIsMobile: () => false }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_700_000_000_000 }));
vi.mock("../commands/palette/sendEntry", () => ({ focusTerminalPane: vi.fn() }));

import { NowRail } from "./now/NowRail";
import { NowQueueSeam } from "./now/NowQueueSeam";
import { ConversationRail } from "./ConversationRail";
import { ChangesRail } from "./changes/ChangesRail";
import { KnowledgeRail } from "./knowledge/KnowledgeRail";
import { BoardRail } from "./board/BoardRail";
import { TermRailContext, type TermRailContextValue } from "./context";
import { board, card as slateCard } from "./board/boardRows.testkit";
import { clearDrafts } from "../drafts";

const SID = "sid-verified-1";
const GUESS = "sid-guessed-9";
const CWD = "/work/demo";

type Mode = "s1" | "s2";
interface World {
  /** What the daemon says about each sid. */
  sessions: Record<string, Mode>;
  calls: { method: string; url: string; body: string }[];
}
let world: World;

const res = (status: number, body: unknown) => ({
  ok: status < 400,
  status,
  statusText: status < 400 ? "OK" : "Not Found",
  headers: { get: () => "application/json" },
  url: "",
  json: async () => body,
});

const convBody = {
  kb: "mem",
  conversation: {
    schema: "kb-conversation/1",
    total: 1,
    from: 1,
    next_cursor: null,
    capture_gen: "1700000000-1",
    unchanged: false,
    rows: [
      { n: 1, id: "t-aaaaaaaaaaaa", ts: null, prompt: "first prompt", answer: "an answer", asks: [], commits: [], files_touched: 0, errors: 0, subagents: { n: 0, errors: 0 } },
    ],
  },
};
const turnBody = { turns: [{ id: "t-a", ordinal: 1, role: "human", ts: null, sidechain: false, agent_id: null, items: [{ item: "Prose", text: "first prompt" }], raw_lines: [] }] };

function installFetch(): void {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: unknown, init?: RequestInit) => {
      const url = String(input);
      const method = init?.method ?? "GET";
      world.calls.push({ method, url, body: typeof init?.body === "string" ? init.body : "" });
      const m = /\/api\/sessions\/([^/?]+)(\/[a-z]+)?(\?.*)?$/.exec(url);
      if (m && m[1] !== "recollect") {
        const mode = world.sessions[m[1]];
        const leaf = m[2] ?? "";
        if (leaf === "/card") {
          if (mode === "s1") {
            return res(200, {
              schema: "kb-session-card/1",
              session_id: m[1],
              kb: "",
              artifact_id: "",
              capture_pending: true,
              summary: { available: false, display_name: "live", harness: "claude", project_slug: "demo" },
              outcome: { available: false },
              stats: { available: false, reason: "no capture yet" },
              children: { available: false },
            });
          }
          if (mode === "s2") {
            return res(200, {
              schema: "kb-session-card/1",
              session_id: m[1],
              kb: "mem",
              artifact_id: "a1",
              summary: { available: true, display_name: "captured", harness: "claude", project_slug: m[1] === GUESS ? "guessed-proj" : "demo" },
              outcome: { available: true, last_assistant_text: "the final answer" },
              stats: { available: false, reason: "n/a" },
              children: { available: false },
            });
          }
          return res(404, {});
        }
        if (mode !== "s2") return res(404, {});
        if (leaf === "") {
          return res(200, { session_id: m[1], kb: "mem", artifact_id: "a1", source_relative: "sessions/x.html", project_slug: m[1] === GUESS ? "guessed-proj" : "demo", memory_ids: [], segment_chain: [], continued_in: [] });
        }
        if (leaf === "/view") return res(200, url.includes("fields=turns") ? turnBody : convBody);
        if (leaf === "/recalls") return res(200, { recalls: [] });
        if (leaf === "/memories") return res(200, { memories: [] });
        if (leaf === "/research") return res(200, { research: [] });
        if (leaf === "/files") return res(200, { files: [] });
        if (leaf === "/commits") return res(200, { commits: [] });
        return res(404, {});
      }
      if (url.includes("/api/sessions/recollect")) return res(200, { ms: 1, sessions: [] });
      if (/\/api\/slates\/[^/?]+\/posts$/.test(url)) {
        return res(201, { post: { seq: 10 }, displaced: [], displaced_total: 0, nudge: null, head_seq: 10 });
      }
      if (/\/api\/slates\/[^/?]+\?/.test(url)) return res(200, board({ ask: [slateCard(5, "ask", { to: "you", line: "question for you" })] }));
      if (/\/api\/term-prompts\//.test(url)) {
        const items = method === "POST" ? [{ id: "q_000000000001", text: "saved", created_at: 1, done_at: null, order: 0 }] : [];
        return res(method === "POST" ? 201 : 200, { project: "demo", rev: method === "POST" ? 1 : 0, items });
      }
      if (/\/api\/terms\/[^/]+\/paste$/.test(url)) return res(200, {});
      if (url.includes("/api/memory/recall")) return res(200, { ms: 1, hits: [] });
      return res(404, {});
    }),
  );
}

type Tab = "now" | "conversation" | "changes" | "knowledge" | "board" | "queue";
const TABS: Record<Tab, () => ReactElement> = {
  now: () => <NowRail />,
  conversation: () => <ConversationRail />,
  changes: () => <ChangesRail />,
  knowledge: () => <KnowledgeRail />,
  board: () => <BoardRail />,
  queue: () => <NowQueueSeam />,
};

function mount(tab: Tab, ctx: Partial<TermRailContextValue>) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const value: TermRailContextValue = { termId: "t1", harness: "omp", cwd: CWD, ...ctx };
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <TermRailContext.Provider value={value}>{TABS[tab]()}</TermRailContext.Provider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const S0: Partial<TermRailContextValue> = {};
const S1: Partial<TermRailContextValue> = { sid: SID };
const S2: Partial<TermRailContextValue> = { sid: SID };
const PRESUMED: Partial<TermRailContextValue> = { sid: GUESS, presumed: true };

const degraded = () => document.querySelector('[data-kb-state-kind="degraded"]');
const text = () => document.body.textContent ?? "";
const writes = () => world.calls.filter((c) => c.method !== "GET");

beforeEach(() => {
  world = { sessions: { [SID]: "s1", [GUESS]: "s1" }, calls: [] };
  h.live.rows = [];
  h.terms.rows = [{ id: "t1", harness: "omp", cwd: CWD, pane_dead: false, started_unix: 1 }];
  installFetch();
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.unstubAllGlobals();
});

/** A cell settles when its tab shows no loading card any more. */
async function settled(): Promise<void> {
  await waitFor(() => expect(document.querySelector('[data-kb-state-kind="loading"]')).toBeNull());
  await waitFor(() => expect(screen.queryByText("Loading the queue")).toBeNull());
  await new Promise((r) => setTimeout(r, 20));
}

describe("rail tabs x session state: never a red error", () => {
  const states: Array<[string, Partial<TermRailContextValue>, Mode | null]> = [
    ["S0 no session", S0, null],
    ["S1 no capture yet", S1, "s1"],
    ["S2 captured", S2, "s2"],
    ["presumed, no capture", PRESUMED, "s1"],
    ["presumed, captured", PRESUMED, "s2"],
  ];
  for (const tab of Object.keys(TABS) as Tab[]) {
    for (const [name, ctx, mode] of states) {
      it(`${tab} / ${name}`, async () => {
        if (mode && ctx.sid) world.sessions[ctx.sid] = mode;
        mount(tab, ctx);
        await settled();
        expect(degraded()).toBeNull();
        expect(text()).not.toContain("Could not");
        if (ctx.presumed && tab !== "queue") expect(screen.getByTestId("binding-caption").textContent).toContain("Linked by folder");
        if (!ctx.presumed) expect(screen.queryByTestId("binding-caption")).toBeNull();
      });
    }
  }
});

describe("what each tab shows", () => {
  it("Now: S0 says not linked yet and still offers the queue; no asks section", async () => {
    mount("now", S0);
    await settled();
    expect(screen.getByText("Not linked to a session yet")).toBeTruthy();
    expect(screen.queryByTestId("now-sec-asks")).toBeNull();
    expect(await screen.findByTestId("queue-input")).toBeTruthy();
  });
  it("Now: S1 keeps live sections, stats and answer say they appear after the first capture", async () => {
    mount("now", S1);
    await settled();
    expect(screen.getByTestId("now-stats-none").textContent).toBe("Appears after the first capture");
    expect(screen.getByTestId("now-answer-pending").textContent).toBe("Appears after the first capture");
    expect(await screen.findByTestId("queue-input")).toBeTruthy();
  });
  it("Now: S2 shows the captured answer", async () => {
    world.sessions[SID] = "s2";
    mount("now", S2);
    expect((await screen.findByTestId("now-answer")).textContent).toBe("the final answer");
  });
  it("Conversation: S0 and S1 are designed empty states; S2 lists turns", async () => {
    mount("conversation", S0);
    expect(screen.getByText("No session linked yet")).toBeTruthy();
    cleanup();
    mount("conversation", S1);
    expect(await screen.findByText("Appears after the first capture")).toBeTruthy();
    cleanup();
    world.sessions[SID] = "s2";
    mount("conversation", S2);
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(1);
  });
  it("Changes: S0 no session, S1 not captured yet, S2 no changes", async () => {
    mount("changes", S0);
    expect(screen.getByText("No session linked yet")).toBeTruthy();
    cleanup();
    mount("changes", S1);
    expect(await screen.findByText("Not captured yet")).toBeTruthy();
    cleanup();
    world.sessions[SID] = "s2";
    mount("changes", S2);
    expect(await screen.findByText("No changes recorded")).toBeTruthy();
  });
  it("Knowledge: S0 no session, S1 every captured lane says it appears after the first capture", async () => {
    mount("knowledge", S0);
    expect(screen.getAllByText("No session linked yet").length).toBeGreaterThan(0);
    cleanup();
    mount("knowledge", S1);
    const lane = await screen.findByTestId("kn-state-injected-not-captured");
    expect(lane.textContent).toContain("Appears after the first capture");
    expect(screen.getByTestId("kn-state-written-not-captured").textContent).toContain("Appears after the first capture");
    expect(screen.getByTestId("kn-state-research-not-captured").textContent).toContain("Appears after the first capture");
  });
  it("Board: S0 shows the project board from the cwd and omits this session's posts", async () => {
    mount("board", S0);
    expect(await screen.findByTestId("board-sec-asks")).toBeTruthy();
    expect(screen.getAllByTestId("board-ask")).toHaveLength(1);
    expect(screen.queryByTestId("board-sec-mine")).toBeNull();
    expect(world.calls.some((c) => c.url.includes("/api/slates/demo"))).toBe(true);
  });
  it("Board: S1 shows the project board and the own-posts section waits for the first capture", async () => {
    mount("board", S1);
    expect(await screen.findByTestId("board-sec-asks")).toBeTruthy();
    expect(screen.getByTestId("board-mine-pending").textContent).toBe("Appears after the first capture");
  });
  it("Board: S2 shows this session's posts section", async () => {
    world.sessions[SID] = "s2";
    mount("board", S2);
    expect(await screen.findByTestId("board-sec-mine")).toBeTruthy();
    expect(screen.queryByTestId("board-mine-pending")).toBeNull();
  });
  it("Queue: usable from the cwd project in every state, before any capture", async () => {
    for (const [ctx, mode] of [[S0, null], [S1, "s1"], [S2, "s2"]] as const) {
      if (mode && ctx.sid) world.sessions[ctx.sid] = mode;
      world.calls = [];
      mount("queue", ctx);
      expect(await screen.findByTestId("queue-input")).toBeTruthy();
      expect(world.calls.some((c) => c.method === "GET" && c.url.endsWith("/api/term-prompts/demo"))).toBe(true);
      cleanup();
    }
  });
  it("a terminal with no usable folder says so in the queue, without an error card", async () => {
    mount("queue", { cwd: undefined });
    expect((await screen.findByTestId("now-queue-unbound")).textContent).toContain("No project folder");
    expect(degraded()).toBeNull();
  });
});

describe("a presumed session id never reaches a write", () => {
  const clean = () => {
    for (const w of writes()) {
      expect(w.url).not.toContain(GUESS);
      expect(w.body).not.toContain(GUESS);
      expect(w.url).not.toContain("guessed-proj");
    }
  };
  it("queue add and Send go to the cwd project and the terminal id", async () => {
    world.sessions[GUESS] = "s2";
    mount("queue", PRESUMED);
    const input = await screen.findByTestId("queue-input");
    await screen.findByText("No saved prompts");
    fireEvent.change(input, { target: { value: "saved" } });
    fireEvent.click(screen.getByTestId("queue-add"));
    await waitFor(() => expect(screen.getAllByTestId("queue-item")).toHaveLength(1));
    fireEvent.click(screen.getByTestId("queue-send"));
    await waitFor(() => expect(writes().some((w) => /\/api\/terms\/t1\/paste$/.test(w.url))).toBe(true));
    expect(writes().some((w) => w.url.endsWith("/api/term-prompts/demo"))).toBe(true);
    clean();
  });
  it("a board answer posts to the cwd project's slate", async () => {
    world.sessions[GUESS] = "s2";
    mount("board", PRESUMED);
    await screen.findByTestId("board-sec-asks");
    fireEvent.click(screen.getAllByTestId("board-ask")[0].querySelector('[data-act="answer"]') as HTMLElement);
    fireEvent.change(screen.getByTestId("board-answer-input"), { target: { value: "go" } });
    fireEvent.click(screen.getByTestId("board-answer-send"));
    await waitFor(() => expect(writes().some((w) => w.url.includes("/api/slates/demo/posts"))).toBe(true));
    clean();
  });
  it("presumed resend: excerpt pastes to the terminal; the guessed session's full prompt is never read or saved", async () => {
    world.sessions[GUESS] = "s2";
    mount("conversation", PRESUMED);
    expect(await screen.findAllByTestId("conv-row")).toHaveLength(1);
    await waitFor(() => expect(screen.getByTestId("conv-save-queue")).toBeTruthy());
    world.calls = [];
    fireEvent.click(screen.getByTestId("conv-paste-prompt"));
    await screen.findByTestId("conv-resend-note");
    fireEvent.click(screen.getByTestId("conv-save-queue"));
    await waitFor(() => expect(screen.getByTestId("conv-resend-note").textContent).toContain("presumed"));
    expect(world.calls.some((c) => c.url.includes("fields=turns"))).toBe(false);
    expect(writes()).toEqual([]);
    fireEvent.click(screen.getByTestId("conv-paste-excerpt"));
    await waitFor(() => expect(writes().some((w) => /\/api\/terms\/t1\/paste$/.test(w.url))).toBe(true));
    clean();
  });
  it("S1 conversation never fetches /view", async () => {
    mount("conversation", S1);
    expect(await screen.findByText("Appears after the first capture")).toBeTruthy();
    expect(world.calls.some((c) => /\/api\/sessions\/[^/]+\/view/.test(c.url))).toBe(false);
    clean();
  });
});
