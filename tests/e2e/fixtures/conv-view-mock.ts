import { expect, type APIRequestContext, type Page } from "@playwright/test";
import { BASE } from "../helpers";
import { SID } from "./fake-tap.mjs";

// The synthetic Conversation-view pieces shared by e2e specs that open the phone
// terminal on a claude tail: the `tailText` that paints a prompt box, and the
// mocked `/view` read. Lifted unchanged from spa-terminal-convview-type.spec.ts
// (which keeps its own private copy for now and could adopt this module).

/** A claude prompt box: rule, empty prompt, rule, two status lines, cursor parked on the prompt. */
export const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

function turn(ordinal: number, ts: string | null = null): unknown {
  const human = ordinal % 2 === 0;
  return {
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role: human ? "human" : "assistant",
    ts,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: human ? `synthetic operator prompt number ${ordinal}` : `synthetic answer ${ordinal}. ${"filler text for height ".repeat(14)}` }],
    raw_lines: [ordinal],
  };
}

/** One lifecycle beat of the synthetic session, sent to the daemon as its harness hook would. */
export async function beatSession(request: APIRequestContext, event: string): Promise<void> {
  const r = await request.post(`${BASE}/api/sessions/beat`, {
    data: { v: 1, session_id: SID, harness: "claude", event, at: new Date().toISOString().replace(/\.\d+Z$/, "Z"), cwd: "/work/e2e-reader" },
  });
  expect(r.status(), `beat ${event}`).toBe(200);
}

/**
 * A new capture of the synthetic session lands on the daemon (a turn ends, its transcript is stored): a page
 * that has the conversation open reads it again. Pair it with `LiveView.grow`, which is what that read returns.
 */
export async function announceCapture(request: APIRequestContext): Promise<void> {
  await beatSession(request, "turn_end");
  const seed = await request.post(`${BASE}/api/kb/mem/artifacts`, {
    data: {
      title: `Session transcript 20260701T0900${Date.now() % 10000}Z`,
      body_html: `<pre>${[
        `{"type":"user","timestamp":"2026-07-01T09:00:00Z","cwd":"/work/synthetic","message":{"role":"user","content":"synthetic prompt"}}`,
        `{"type":"assistant","timestamp":"2026-07-01T09:05:00Z","message":{"role":"assistant","content":[{"type":"text","text":"synthetic closing"}]}}`,
      ].join("\n")}</pre>`,
      category: "memory-session",
      session_id: SID,
    },
  });
  expect(seed.ok()).toBeTruthy();
}

export interface LiveView {
  /** Append `n` SYNTHETIC turns (of the time `ts`) and move the capture generation on, as a new capture of the session would. */
  grow(n: number, ts?: string): void;
  /** The query string of every `/view` read answered so far, in order. */
  reads: string[];
}

/** Mock the session `/view` read with `total` SYNTHETIC turns. `delayFirstMs` delays only the FIRST answer. */
export async function mockView(page: Page, total: number, delayFirstMs = 0): Promise<void> {
  await mockLiveView(page, total, delayFirstMs);
}

/**
 * `mockView`, with a handle that lets the conversation grow while the page has it open. `lastText`: what the
 * last turn says (Markdown), instead of the filler.
 */
export async function mockLiveView(page: Page, total: number, delayFirstMs = 0, lastText?: string): Promise<LiveView> {
  let turns = Array.from({ length: total }, (_, i) => turn(i));
  if (lastText !== undefined) turns[total - 1] = { ...(turns[total - 1] as object), items: [{ item: "Prose", text: lastText }] };
  // Old enough that "now" is not inside the capture, young enough to never be stale.
  const genOf = (): string => `${Math.floor(Date.now() / 1000) - 30}-${turns.length}`;
  let gen = genOf();
  let first = true;
  const reads: string[] = [];
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
    reads.push(new URL(route.request().url()).search);
    if (first) {
      first = false;
      if (delayFirstMs > 0) await new Promise((r) => setTimeout(r, delayFirstMs));
    }
    const u = new URL(route.request().url());
    const fields = (u.searchParams.get("fields") ?? "").split(",");
    const spec = u.searchParams.get("turns") ?? "40";
    let picked = turns as Array<{ ordinal: number }>;
    if (/^\d+$/.test(spec)) picked = picked.slice(Math.max(0, picked.length - Number(spec)));
    else if (spec.includes("..")) {
      const [a, b] = spec.split("..").map(Number);
      picked = picked.filter((t) => t.ordinal >= a && t.ordinal <= b);
    }
    const body: Record<string, unknown> = {
      grammar: "session-view/1",
      session_id: SID,
      kb: "mem",
      artifact_id: "synthetic",
      turns_total: turns.length,
      turns_returned: picked.length,
    };
    if (fields.includes("turns")) body.turns = picked;
    if (fields.includes("conversation")) {
      body.conversation = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: gen,
        unchanged: u.searchParams.get("conv_gen") === gen,
        rows: [],
      };
    }
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
  await page.route(new RegExp(`/api/sessions/${SID}$`), (route) =>
    route.fulfill({
      status: 200,
      contentType: "application/json",
      body: JSON.stringify({ session_id: SID, kb: "mem", source_relative: "sessions/synthetic-convview.html" }),
    }),
  );
  return {
    grow(n, ts) {
      const from = turns.length;
      turns = turns.concat(Array.from({ length: n }, (_, i) => turn(from + i, ts)));
      gen = genOf();
    },
    reads,
  };
}
