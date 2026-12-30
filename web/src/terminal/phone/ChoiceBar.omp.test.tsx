// @vitest-environment jsdom
// OMPKEYS — the choice bar per harness: claude's digits and letters, omp approval and ask on observed keys only
// with an Enter that says which option it takes, anything unobserved read-only, and a press the daemon refuses
// (another question, another option marked) says so.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/sessions";
import { STALE_PROMPT_COPY, UNSEEN_COPY } from "../answer/useAnswer";
import { SETTLE_MS } from "../pressGuards";
import { ChoiceBar } from "./ChoiceBar";
import { PROMPT_CHANGED_TYPE } from "./driveApi";
import { byId, mkDrive, mount, rigAnswers, settle, tap as fingerTap, type AnswerRig, type Mounted } from "./driveTestkit";

let rows: Array<Partial<LiveStatusRow>> = [];
const toastErr = vi.fn();

vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows, loading: false }),
  LIVE_SESSIONS_KEY: ["sessions", "live"],
}));
vi.mock("../../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: vi.fn(), info: vi.fn() } }));

/** An approval as omp draws it, with `on` marked. */
function approvalScreen(on: string, options = ["Approve", "Approve Bash for this session", "Deny"]): string[] {
  return [" Bash: cargo test", ...options.map((o) => `${o === on ? " \u276f" : "  "} ${o}`)];
}

let m: Mounted | null = null;
let rig: AnswerRig;
let qc: QueryClient;

beforeEach(() => {
  vi.useFakeTimers();
  rig = rigAnswers();
  qc = new QueryClient();
  toastErr.mockReset();
  rows = [];
  rig.shows(approvalScreen("Approve"));
});
afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const blocked = (over: Partial<LiveStatusRow> = {}): Partial<LiveStatusRow> => ({
  session_id: "s1",
  term: "abcd1234",
  blocked: true,
  blocked_tool: "bash",
  blocked_since_unix: 500,
  ...over,
});

/** What is due happens, and the bar has stood still for a while. */
async function ready(): Promise<void> {
  await settle(40);
  act(() => void vi.advanceTimersByTime(SETTLE_MS));
  await settle(40);
}
async function show(harness: string, row: Partial<LiveStatusRow>): Promise<void> {
  rows = [row];
  m = mount(
    <QueryClientProvider client={qc}>
      <ChoiceBar drive={mkDrive({ harness })} />
    </QueryClientProvider>,
  );
  await ready();
}
async function tap(id: string): Promise<void> {
  fingerTap(byId(m!.host, `kb-drive-choice-${id}`));
  await ready();
}
const ids = (): string[] =>
  [...m!.host.querySelectorAll<HTMLElement>('[data-testid^="kb-drive-choice-"]')].map((e) => e.dataset.testid!.replace("kb-drive-choice-", ""));

const PERMISSION = { kind: "permission", tool: "bash" } as const;
/** Claude's prompt: its options are numbered. */
const NUMBERED = [" Proceed?", " \u276f 1. Yes", "   2. No"];

describe("claude", () => {
  it("shows the prompt's digits and y/n whatever the screen marks, and y posts keys [y]", async () => {
    rig.shows(NUMBERED);
    await show("claude", blocked({ request: { ...PERMISSION } }));
    expect(ids()).toEqual(["caption", "1", "2", "y", "n", "Esc"]);
    await tap("y");
    expect(rig.sent().map((b) => b.keys)).toEqual([["y"]]);
  });
});

describe("omp approval", () => {
  const start = () => show("omp", blocked({ request: { ...PERMISSION } }));

  it("Deny, Up, Down, and Enter with the words of the marked option; nothing trusts the selection to be where it was", async () => {
    await start();
    expect(ids()).toEqual(["caption", "deny", "Up", "Down", "Enter"]);
    const enter = byId(m!.host, "kb-drive-choice-Enter");
    expect(enter.textContent).toBe("Approve");
    expect(enter.getAttribute("aria-label")).toBe("Approve");
    for (const k of ["Up", "Down"]) {
      const b = byId(m!.host, `kb-drive-choice-${k}`);
      expect(b.querySelector("svg"), k).not.toBeNull();
      expect(b.getAttribute("title"), k).toBe(b.getAttribute("aria-label"));
    }
  });

  it("Enter posts [Enter] as a key, never the enter op (the server refuses that one while blocked)", async () => {
    await start();
    await tap("Enter");
    expect(rig.urls().filter((u) => !u.endsWith("/read"))).toEqual(["/api/terms/abcd1234/keys"]);
    expect(rig.sent()).toEqual([{ keys: ["Enter"], prompt: rig.token(approvalScreen("Approve")), viewer: "ws-abc1234567" }]);
  });

  it("the answer for the session is one Down away: Down is sent alone, then Enter carries what the screen marks", async () => {
    await start();
    const moved = approvalScreen("Approve Bash for this session");
    rig.shows(moved);
    await tap("Down");
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Approve Bash for this session");
    await tap("Enter");
    expect(rig.sent()).toEqual([
      { keys: ["Down"], viewer: "ws-abc1234567" },
      { keys: ["Enter"], prompt: rig.token(moved), viewer: "ws-abc1234567" },
    ]);
  });

  it("with a draft in the composer the mark is on Deny: Enter says so and never Approve", async () => {
    rig.shows(approvalScreen("Deny and send", ["Approve", "Deny and send"]));
    await start();
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Deny and send");
  });

  it("no prompt on the screen: no key at all, and it says to answer in the terminal", async () => {
    rig.shows(null);
    await start();
    expect(ids()).toEqual(["caption", "hint"]);
    expect(byId(m!.host, "kb-drive-choice-hint").textContent).toBe(UNSEEN_COPY);
  });

  it("Deny posts [Esc]", async () => {
    await start();
    await tap("deny");
    expect(rig.sent()).toMatchObject([{ keys: ["Esc"], prompt: rig.token(approvalScreen("Approve")) }]);
  });
});

describe("omp ask", () => {
  it("Up, Down and the marked option; the options are text too, not buttons; no digits", async () => {
    rig.shows([" Which?", "   Alpha", " \u276f Beta"]);
    await show("omp", blocked({ request: { kind: "question", question: "Which?", options: ["Alpha", "Beta"] } }));
    expect(ids()).toEqual(["caption", "Up", "Down", "Enter", "options"]);
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Beta");
    expect(byId(m!.host, "kb-drive-choice-options").textContent).toBe("AlphaBeta");
    expect(m!.host.querySelectorAll("button").length).toBe(3);
  });
});

describe("unobserved combinations are read-only", () => {
  const cases: Array<[string, string, Partial<LiveStatusRow>]> = [
    ["omp plan", "omp", blocked({ request: { kind: "plan", summary: "p" } })],
    ["omp no request", "omp", blocked()],
    ["codex", "codex", blocked({ request: { kind: "permission", tool: "x" } })],
  ];
  for (const [name, h, row] of cases) {
    it(`${name}: text and a hint, zero buttons, zero requests`, async () => {
      await show(h, row);
      expect(m!.host.querySelectorAll("button").length).toBe(0);
      expect(byId(m!.host, "kb-drive-choice-hint").textContent).toBe("Answer this in the terminal");
      expect(rig.calls).toHaveLength(0);
    });
  }
  it("shows the options of a read-only request as text", async () => {
    await show("omp", blocked({ request: { kind: "plan", options: ["Yes", "No"] } }));
    expect(byId(m!.host, "kb-drive-choice-options").textContent).toBe("YesNo");
  });
});

describe("what the daemon refuses", () => {
  it("another prompt by then: says so, reads the rows again, and the next press is for the one that is", async () => {
    await show("omp", blocked({ request: { ...PERMISSION } }));
    const spy = vi.spyOn(qc, "invalidateQueries");
    rig.refuse(409, { type: PROMPT_CHANGED_TYPE, detail: "changed" });
    rig.shows(approvalScreen("Deny"));
    await tap("Enter");
    expect(toastErr).toHaveBeenCalledExactlyOnceWith(STALE_PROMPT_COPY);
    expect(spy).toHaveBeenCalledWith({ queryKey: ["sessions", "live"] });
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Deny");
    await tap("Enter");
    expect(rig.sent().map((b) => b.prompt)).toEqual([approvalScreen("Approve"), approvalScreen("Deny")].map(rig.token));
  });
  it("any other refusal is said in the daemon's words", async () => {
    rig.shows(NUMBERED);
    await show("claude", blocked({ request: { ...PERMISSION } }));
    rig.refuse(409, { type: "urn:kb:errors:terminal-conflict", detail: "the pane is busy" });
    await tap("1");
    expect(toastErr).toHaveBeenCalledExactlyOnceWith("the pane is busy");
  });
});
