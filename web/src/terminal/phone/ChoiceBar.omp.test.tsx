// @vitest-environment jsdom
// OMPKEYS — the choice bar per harness: claude's digits and letters, omp approval and ask on observed keys only
// with an Enter that says which option it takes, anything unobserved read-only, and a press the daemon refuses
// (another question, another option marked) says so.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/sessions";
import { MOVED_COPY } from "../answer/answerModel";
import { ChoiceBar, STALE_PROMPT_COPY, UNMARKED_HINT } from "./ChoiceBar";
import { PROMPT_CHANGED_TYPE, SELECTION_MOVED_TYPE } from "./driveApi";
import type { ScreenTerm } from "./useMarkedOption";
import { byId, maybeById, mkDrive, mount, press, rigFetch, settle, type FetchRig, type Mounted } from "./driveTestkit";

let rows: Array<Partial<LiveStatusRow>> = [];
const toastErr = vi.fn();

vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows, loading: false }),
  LIVE_SESSIONS_KEY: ["sessions", "live"],
}));
vi.mock("../../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: vi.fn(), info: vi.fn() } }));

/** The terminal above the bar: its rows, and what tells the bar that they were written. */
let screenLines: string[] = [];
const written = new Set<() => void>();
const term: ScreenTerm = {
  rows: 8,
  buffer: {
    active: {
      // Two rows of scroll-back lie above the screen.
      baseY: 2,
      getLine: (y) => ({ translateToString: () => (y < 2 ? " \u276f an old line" : (screenLines[y - 2] ?? "")) }),
    },
  },
  onWriteParsed: (cb) => {
    written.add(cb);
    return { dispose: () => void written.delete(cb) };
  },
};
function draw(lines: string[]): void {
  screenLines = lines;
  act(() => {
    for (const cb of written) cb();
  });
}
/** An approval as omp draws it, with `on` marked. */
function approvalScreen(on: string, options = ["Approve", "Approve Bash for this session", "Deny"]): string[] {
  return [" Bash: cargo test", ...options.map((o) => `${o === on ? " \u276f" : "  "} ${o}`)];
}

let m: Mounted | null = null;
let rig: FetchRig;
let qc: QueryClient;

beforeEach(() => {
  rig = rigFetch();
  qc = new QueryClient();
  toastErr.mockReset();
  rows = [];
  screenLines = approvalScreen("Approve");
});
afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
});

const blocked = (over: Partial<LiveStatusRow> = {}): Partial<LiveStatusRow> => ({
  session_id: "s1",
  term: "abcd1234",
  blocked: true,
  blocked_tool: "bash",
  blocked_since_unix: 500,
  ...over,
});

function show(harness: string, row: Partial<LiveStatusRow>): void {
  rows = [row];
  m = mount(
    <QueryClientProvider client={qc}>
      <ChoiceBar drive={mkDrive({ harness })} term={term} />
    </QueryClientProvider>,
  );
}
const keysSent = (): unknown[] => rig.calls.map((c) => c.json?.keys);
const ids = (): string[] =>
  [...m!.host.querySelectorAll<HTMLElement>('[data-testid^="kb-drive-choice-"]')].map((e) => e.dataset.testid!.replace("kb-drive-choice-", ""));

const PERMISSION = { kind: "permission", tool: "bash" } as const;

describe("claude", () => {
  it("shows digits and y/n whatever the screen marks, and y posts keys [y]", async () => {
    show("claude", blocked({ request: { ...PERMISSION } }));
    expect(ids()).toEqual(["caption", "1", "2", "3", "4", "more", "y", "n", "Esc"]);
    press(byId(m!.host, "kb-drive-choice-y"));
    await settle(12);
    expect(keysSent()).toEqual([["y"]]);
  });
});

describe("omp approval", () => {
  const expected = { session_id: "s1", blocked_since_unix: 500, request: PERMISSION, repeat: true };
  beforeEach(() => show("omp", blocked({ request: { ...PERMISSION } })));

  it("Deny, Up, Down, and Enter with the words of the marked option; nothing trusts the selection to be where it was", () => {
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

  it("Enter posts [Enter] with the option it takes, never the enter op (the server refuses that one while blocked)", async () => {
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/keys"]);
    expect(rig.calls[0].json).toEqual({ keys: ["Enter"], expect: { ...expected, marked: "Approve" }, viewer: "ws-abc1234567" });
  });

  it("the answer for the session is one Down away: Down is sent alone, then Enter carries what the screen marks", async () => {
    press(byId(m!.host, "kb-drive-choice-Down"));
    await settle(12);
    draw(approvalScreen("Approve Bash for this session"));
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Approve Bash for this session");
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(keysSent()).toEqual([["Down"], ["Enter"]]);
    expect(rig.calls[0].json?.expect).toEqual(expected);
    expect(rig.calls[1].json?.expect).toEqual({ ...expected, marked: "Approve Bash for this session" });
  });

  it("a prompt with no answer for the session: Down leads to Deny, and Enter says Deny", () => {
    draw(approvalScreen("Deny", ["Approve", "Deny"]));
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Deny");
  });

  it("with a draft in the composer the mark is on Deny: Enter says so and never Approve", () => {
    draw([...approvalScreen("Deny and send", ["Approve", "Deny and send"]), "\u2500".repeat(20), " do it another way"]);
    expect(byId(m!.host, "kb-drive-choice-Enter").textContent).toBe("Deny and send");
  });

  it("no option to be seen, or two: no Enter, Up or Down, and it says to answer in the terminal; Deny stays", () => {
    for (const lines of [[" Approve", " Deny"], [...approvalScreen("Deny"), "> a draft"]]) {
      draw(lines);
      expect(ids()).toEqual(["caption", "deny", "hint"]);
      expect(byId(m!.host, "kb-drive-choice-hint").textContent).toBe(UNMARKED_HINT);
    }
    draw(approvalScreen("Approve"));
    expect(ids()).toEqual(["caption", "deny", "Up", "Down", "Enter"]);
  });

  it("Deny posts [Esc] and names no option", async () => {
    press(byId(m!.host, "kb-drive-choice-deny"));
    await settle(12);
    expect(rig.calls[0].json).toMatchObject({ keys: ["Esc"], expect: expected });
    expect(rig.calls[0].json?.expect).not.toHaveProperty("marked");
  });
});

describe("omp ask", () => {
  it("Up, Down and the marked option; the options are text too, not buttons; no digits", () => {
    draw([" Which?", "   Alpha", " \u276f Beta"]);
    show("omp", blocked({ request: { kind: "question", question: "Which?", options: ["Alpha", "Beta"] } }));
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
      show(h, row);
      expect(m!.host.querySelectorAll("button").length).toBe(0);
      expect(byId(m!.host, "kb-drive-choice-hint").textContent).toBe("Answer this in the terminal");
      await settle(12);
      expect(rig.calls).toHaveLength(0);
    });
  }
  it("shows the options of a read-only request as text", () => {
    show("omp", blocked({ request: { kind: "plan", options: ["Yes", "No"] } }));
    expect(byId(m!.host, "kb-drive-choice-options").textContent).toBe("YesNo");
  });
});

describe("what the daemon refuses", () => {
  it("another question by then: toasts and invalidates the live query", async () => {
    show("omp", blocked({ request: { ...PERMISSION } }));
    const spy = vi.spyOn(qc, "invalidateQueries");
    rig.reply(409, { type: PROMPT_CHANGED_TYPE, detail: "changed" });
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(toastErr).toHaveBeenCalledExactlyOnceWith(STALE_PROMPT_COPY);
    expect(spy).toHaveBeenCalledWith({ queryKey: ["sessions", "live"] });
  });
  it("another option marked by then: says so, and the next press names the one that is", async () => {
    show("omp", blocked({ request: { ...PERMISSION } }));
    rig.reply(409, { type: SELECTION_MOVED_TYPE, detail: "moved" });
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(toastErr).toHaveBeenCalledExactlyOnceWith(MOVED_COPY);
    draw(approvalScreen("Deny"));
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(rig.calls.map((c) => (c.json?.expect as { marked?: string }).marked)).toEqual(["Approve", "Deny"]);
  });
  it("any other refusal is said in the daemon's words", async () => {
    show("claude", blocked({ request: { ...PERMISSION } }));
    rig.reply(409, { type: "urn:kb:errors:terminal-conflict", detail: "the pane is busy" });
    press(byId(m!.host, "kb-drive-choice-1"));
    await settle(12);
    expect(toastErr).toHaveBeenCalledExactlyOnceWith("the pane is busy");
  });
  it("a block that does not say since when cannot be named: nothing is sent", async () => {
    show("claude", blocked({ blocked_since_unix: undefined }));
    press(byId(m!.host, "kb-drive-choice-1"));
    await settle(12);
    expect(rig.calls).toHaveLength(0);
    expect(toastErr).toHaveBeenCalledTimes(1);
  });
});
