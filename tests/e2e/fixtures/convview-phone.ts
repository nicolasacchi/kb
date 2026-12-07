// Shared by the CVPHONE and CVPHONE2 phone specs (moved out of the CVPHONE spec unchanged: a spec file must
// not import another spec file, Playwright refuses a test() call reached through an import).
// SYNTHETIC content only: the prompt box the fake terminal draws and the `/view` answer the page mocks.

import type { Page } from "@playwright/test";
import { SID } from "./fake-tap.mjs";

export const BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

function turn(ordinal: number): unknown {
  const human = ordinal % 2 === 0;
  return {
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role: human ? "human" : "assistant",
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: human ? `synthetic operator prompt number ${ordinal}` : `synthetic answer ${ordinal}. ${"filler text for height ".repeat(14)}` }],
    raw_lines: [ordinal],
  };
}

export async function mockView(page: Page, total: number): Promise<void> {
  const turns = Array.from({ length: total }, (_, i) => turn(i));
  const gen = `${Math.floor(Date.now() / 1000) - 30}-${total}`;
  await page.route(`**/api/sessions/${SID}/view*`, async (route) => {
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
}
