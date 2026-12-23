// @vitest-environment jsdom
// T18 — the choice bar: only while the bound session is blocked, state from the
// shared live-sessions query alone, answers sent as key NAMES.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/sessions";
import { ChoiceBar } from "./ChoiceBar";
import { byId, maybeById, mkDrive, mount, press, rigFetch, settle, type FetchRig, type Mounted } from "./driveTestkit";

let rows: Array<Partial<LiveStatusRow>> = [];

vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows, loading: false }),
}));

/** What every blocked row says: whose question it is and since when. */
const ASKS = { session_id: "s1", term: "abcd1234", blocked: true, blocked_since_unix: 500 };

let m: Mounted | null = null;
let rig: FetchRig;

beforeEach(() => {
  rig = rigFetch();
  rows = [];
});

afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
});

// OMPKEYS: these are the Claude bar's tests (the digits and y/n are Claude's keys); omp is in ChoiceBar.omp.test.tsx.
const show = (over: Partial<ReturnType<typeof mkDrive>> = {}): Mounted => {
  m = mount(<ChoiceBar drive={mkDrive({ harness: "claude", ...over })} />);
  return m;
};

describe("ChoiceBar", () => {
  it("renders nothing, and takes no layout, when no row is bound to the terminal", () => {
    rows = [{ term: "other999", blocked: true }];
    show();
    expect(m!.host.innerHTML).toBe("");
  });

  it("renders nothing while the bound session is not blocked", () => {
    rows = [{ term: "abcd1234", blocked: false }];
    show();
    expect(m!.host.innerHTML).toBe("");
  });

  it("shows the caption and buttons 1-4 while blocked, and issues no request of its own", () => {
    rows = [{ ...ASKS, blocked_tool: "Bash" }];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Waiting on you: Bash");
    for (const k of ["1", "2", "3", "4"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`)).not.toBeNull();
    expect(maybeById(m!.host, "kb-drive-choice-5")).toBeNull();
    expect(rig.calls).toHaveLength(0);
  });

  it("names what it is waiting on: tool, else reason, else a prompt", () => {
    rows = [{ ...ASKS, detail_reason: "plan approval" }];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Waiting on you: plan approval");
    m!.unmount();
    rows = [ASKS];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Waiting on you: a prompt");
  });

  it("discloses 5-9 behind a button", () => {
    rows = [ASKS];
    show();
    press(byId(m!.host, "kb-drive-choice-more"));
    for (const k of ["5", "6", "7", "8", "9"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`)).not.toBeNull();
  });

  it("each button sends exactly its key name, with the viewer", async () => {
    rows = [ASKS];
    show();
    press(byId(m!.host, "kb-drive-choice-more"));
    const names = ["1", "2", "3", "4", "5", "9", "y", "n", "Esc"];
    for (const k of names) press(byId(m!.host, `kb-drive-choice-${k}`));
    await settle(12);
    expect(rig.urls().every((u) => u === "/api/terms/abcd1234/keys")).toBe(true);
    expect(rig.calls.map((c) => c.json?.keys)).toEqual(names.map((k) => [k]));
    for (const c of rig.calls) expect(c.json?.viewer).toBe("ws-abc1234567");
  });

  it("each press names the question, to be compared by the daemon, and lets the next question of the prompt be answered too", async () => {
    rows = [{ ...ASKS, request: { kind: "question", question: "Which?" } }];
    show();
    press(byId(m!.host, "kb-drive-choice-1"));
    press(byId(m!.host, "kb-drive-choice-2"));
    await settle(12);
    // One request per press and nothing else: the page reads no row first.
    expect(rig.calls.map((c) => c.json?.expect)).toEqual(
      ["1", "2"].map(() => ({ session_id: "s1", blocked_since_unix: 500, request: { kind: "question", question: "Which?" }, repeat: true })),
    );
  });

  it("every option has its digit, so there is no Enter, Up or Down here (the key bar has them)", () => {
    rows = [ASKS];
    show();
    for (const k of ["Enter", "Up", "Down", "hint"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`)).toBeNull();
  });

  it("disappears when the row stops being blocked (the live query flipped)", () => {
    rows = [ASKS];
    show();
    expect(maybeById(m!.host, "kb-drive-choicebar")).not.toBeNull();
    rows = [{ term: "abcd1234", blocked: false }];
    act(() => m!.root.render(<ChoiceBar drive={mkDrive({ harness: "claude" })} />));
    expect(m!.host.innerHTML).toBe("");
  });

  it("never takes focus on press", () => {
    rows = [ASKS];
    show();
    const ev = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    byId(m!.host, "kb-drive-choice-1").dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(byId(m!.host, "kb-drive-choice-1").tabIndex).toBe(-1);
  });

  // PHUI-TERM: ONE 52 px row; the caption ellipsizes visually but stays whole in the DOM and is the group's description.
  it("the whole caption is the group's accessible description", () => {
    rows = [{ ...ASKS, blocked_tool: "Bash" }];
    show();
    const group = byId(m!.host, "kb-drive-choicebar");
    const cap = byId(m!.host, "kb-drive-choice-caption");
    expect(group.getAttribute("aria-describedby")).toBe(cap.id);
    expect(cap.getAttribute("role")).toBe("status");
    expect(byId(m!.host, "kb-drive-choice-Esc").textContent).toBe("Esc");
  });

  it("the 5-9 disclosure shows a Minus icon (not a unicode minus) once open", () => {
    rows = [ASKS];
    show();
    press(byId(m!.host, "kb-drive-choice-more"));
    const more = byId(m!.host, "kb-drive-choice-more");
    expect(more.textContent).toBe("");
    expect(more.querySelector("svg")).not.toBeNull();
    expect(maybeById(m!.host, "kb-drive-choice-9")).not.toBeNull();
  });
});
