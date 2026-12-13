// @vitest-environment jsdom
// OMPKEYS — the choice bar per harness: claude unchanged, omp approval and ask on observed keys only, anything
// unobserved read-only, and a press that no longer matches the current request sends nothing.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/sessions";
import { ChoiceBar, STALE_PROMPT_COPY } from "./ChoiceBar";
import { byId, maybeById, mkDrive, mount, press, rigFetch, settle, type FetchRig, type Mounted } from "./driveTestkit";

let rows: Array<Partial<LiveStatusRow>> = [];
let live: Array<Partial<LiveStatusRow>> | "throw" = [];
const toastErr = vi.fn();

vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows, loading: false }),
  LIVE_SESSIONS_KEY: ["sessions", "live"],
}));
vi.mock("../../api/sessions", () => ({
  fetchLiveStatus: async () => {
    if (live === "throw") throw new Error("offline");
    return live;
  },
}));
vi.mock("../../lib/toast", () => ({ toast: { err: (m: string) => toastErr(m), ok: vi.fn(), info: vi.fn() } }));

let m: Mounted | null = null;
let rig: FetchRig;
let qc: QueryClient;

beforeEach(() => {
  rig = rigFetch();
  qc = new QueryClient();
  toastErr.mockReset();
  rows = [];
  live = [];
});
afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
});

const blocked = (over: Partial<LiveStatusRow> = {}): Partial<LiveStatusRow> => ({
  term: "abcd1234",
  blocked: true,
  blocked_tool: "bash",
  blocked_since_unix: 500,
  ...over,
});

/** Render for `harness` with the bar's row and the live re-read both set to `row`. */
function show(harness: string, row: Partial<LiveStatusRow>): void {
  rows = [row];
  live = [row];
  m = mount(
    <QueryClientProvider client={qc}>
      <ChoiceBar drive={mkDrive({ harness })} />
    </QueryClientProvider>,
  );
}
const keysSent = (): unknown[] => rig.calls.map((c) => c.json?.keys);
const ids = (): string[] =>
  [...m!.host.querySelectorAll<HTMLElement>('[data-testid^="kb-drive-choice-"]')].map((e) => e.dataset.testid!.replace("kb-drive-choice-", ""));

describe("claude is unchanged", () => {
  it("shows digits and y/n, and y posts keys [y]", async () => {
    show("claude", blocked({ request: { kind: "permission", tool: "bash" } }));
    for (const k of ["1", "4", "y", "n", "Enter", "Esc", "Up", "Down", "more"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`), k).not.toBeNull();
    press(byId(m!.host, "kb-drive-choice-y"));
    await settle(12);
    expect(keysSent()).toEqual([["y"]]);
  });
});

describe("omp approval", () => {
  beforeEach(() => show("omp", blocked({ request: { kind: "permission", tool: "bash" } })));
  it("has no digit or y/n buttons", () => {
    expect(ids()).toEqual(["caption", "approve", "session", "deny", "Up", "Down", "Enter"]);
  });
  it("Approve posts [Enter]; Session posts [Down, Enter] in ONE request; Deny posts [Esc]", async () => {
    press(byId(m!.host, "kb-drive-choice-approve"));
    await settle(12);
    press(byId(m!.host, "kb-drive-choice-session"));
    await settle(12);
    press(byId(m!.host, "kb-drive-choice-deny"));
    await settle(12);
    expect(keysSent()).toEqual([["Enter"], ["Down", "Enter"], ["Esc"]]);
    expect(rig.calls[1].json?.viewer).toBe("ws-abc1234567");
  });
});

describe("omp ask", () => {
  it("Up, Down, Enter only; options are text, not buttons; no digits", () => {
    show("omp", blocked({ request: { kind: "question", question: "Which?", options: ["Alpha", "Beta"] } }));
    expect(ids()).toEqual(["caption", "Up", "Down", "Enter", "options"]);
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

describe("the stale-request guard", () => {
  const first = blocked({ request: { kind: "question", question: "Which?", options: ["A"] } });
  it("a changed request sends nothing, toasts and invalidates the live query", async () => {
    show("omp", first);
    const spy = vi.spyOn(qc, "invalidateQueries");
    live = [blocked({ request: { kind: "question", question: "Another?", options: ["A"] } })];
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(rig.calls).toHaveLength(0);
    expect(toastErr).toHaveBeenCalledWith(STALE_PROMPT_COPY);
    expect(spy).toHaveBeenCalledWith({ queryKey: ["sessions", "live"] });
  });
  it("a row that is no longer blocked sends nothing", async () => {
    show("claude", first);
    live = [{ ...first, blocked: false }];
    press(byId(m!.host, "kb-drive-choice-y"));
    await settle(12);
    expect(rig.calls).toHaveLength(0);
    expect(toastErr).toHaveBeenCalledWith(STALE_PROMPT_COPY);
  });
  it("a new block (different blocked_since_unix) sends nothing", async () => {
    show("claude", first);
    live = [{ ...first, blocked_since_unix: 900 }];
    press(byId(m!.host, "kb-drive-choice-y"));
    await settle(12);
    expect(rig.calls).toHaveLength(0);
  });
  it("a failed live read sends nothing", async () => {
    show("omp", first);
    live = "throw";
    press(byId(m!.host, "kb-drive-choice-Enter"));
    await settle(12);
    expect(rig.calls).toHaveLength(0);
    expect(toastErr).toHaveBeenCalledTimes(1);
  });
});
