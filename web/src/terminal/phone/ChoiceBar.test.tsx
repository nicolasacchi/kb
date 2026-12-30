// @vitest-environment jsdom
// T18 — the choice bar: only while the bound session is blocked, state from the
// shared live-sessions query alone, answers sent as key NAMES.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveStatusRow } from "../../api/sessions";
import { ChoiceBar } from "./ChoiceBar";
import { SETTLE_MS } from "../pressGuards";
import { SCREEN_AGAIN_MS } from "../answer/useAnswer";
import { byId, click, maybeById, mkDrive, mount, press, rigAnswers, settle, tap, type AnswerRig, type Mounted } from "./driveTestkit";

let rows: Array<Partial<LiveStatusRow>> = [];

vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows, loading: false }),
}));

/** What every blocked row says: whose question it is and since when. */
const ASKS = { session_id: "s1", term: "abcd1234", blocked: true, blocked_since_unix: 500 };

let m: Mounted | null = null;
let rig: AnswerRig;

beforeEach(() => {
  vi.useFakeTimers();
  rig = rigAnswers();
  rows = [];
});

afterEach(() => {
  m?.unmount();
  m = null;
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

// PERMCARD: a row that names a permission has the card instead of the bar (ChoiceBar.omp.test.tsx has both programs).
// OMPKEYS: these are the Claude bar's tests (the digits and y/n are Claude's keys); omp is in ChoiceBar.omp.test.tsx.
const show = (over: Partial<ReturnType<typeof mkDrive>> = {}): Mounted => {
  m = mount(<ChoiceBar drive={mkDrive({ harness: "claude", ...over })} />);
  return m;
};
/** The prompt was read, and the bar has stood still for a while. */
async function ready(): Promise<void> {
  await settle(40);
  act(() => void vi.advanceTimersByTime(SETTLE_MS));
}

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

  it("shows the caption and buttons 1-4 while blocked, and sends nothing by itself", () => {
    rows = [ASKS];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Waiting on you: a prompt");
    for (const k of ["1", "2", "3", "4"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`)).not.toBeNull();
    expect(maybeById(m!.host, "kb-drive-choice-5")).toBeNull();
    expect(rig.sent()).toEqual([]);
  });

  it("names what it is waiting on: the reason, else a prompt", () => {
    rows = [{ ...ASKS, detail_reason: "plan approval" }];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Waiting on you: plan approval");
    m!.unmount();
    rows = [ASKS];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Waiting on you: a prompt");
  });

  it("says that it may be over when kb cannot confirm the question", () => {
    rows = [{ ...ASKS, detail_reason: "plan approval", asks_unsure: true } as Partial<LiveStatusRow>];
    show();
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("May still be waiting for you: plan approval");
  });

  it("discloses 5-9 behind a button", () => {
    rows = [ASKS];
    show();
    tap(byId(m!.host, "kb-drive-choice-more"));
    for (const k of ["5", "6", "7", "8", "9"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`)).not.toBeNull();
  });

  it("each button sends exactly its key name to its terminal, with the viewer and the prompt it was read from", async () => {
    const question = (n: number): string[] => [
      ` Question ${n}?`,
      ...Array.from({ length: 9 }, (_, i) => `${i === 0 ? " \u276f" : "  "} ${i + 1}. Option`),
    ];
    rows = [ASKS];
    rig.shows(question(0));
    show();
    await ready();
    tap(byId(m!.host, "kb-drive-choice-more"));
    const names = ["1", "2", "3", "4", "5", "9", "y", "n", "Esc"];
    for (const [i, k] of names.entries()) {
      // Every answer brings the next question of the prompt.
      rig.shows(question(i + 1));
      tap(byId(m!.host, `kb-drive-choice-${k}`));
      await ready();
    }
    expect(rig.sent()).toEqual(names.map((k, i) => ({ keys: [k], prompt: rig.token(question(i)), viewer: "ws-abc1234567" })));
    expect(rig.urls().filter((u) => !u.endsWith("/read")).every((u) => u === "/api/terms/abcd1234/keys")).toBe(true);
  });

  it("a press before the prompt was read, or just after the bar appeared, sends nothing", async () => {
    rows = [ASKS];
    show();
    tap(byId(m!.host, "kb-drive-choice-1"));
    await settle(40);
    expect(byId(m!.host, "kb-drive-choice-1").getAttribute("aria-disabled")).toBe("false");
    tap(byId(m!.host, "kb-drive-choice-1"));
    await settle(40);
    expect(rig.sent()).toEqual([]);
  });

  it("a digit the prompt has no option for is not there", async () => {
    rows = [ASKS];
    show();
    await ready();
    for (const k of ["1", "2", "y", "n", "Esc"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`), k).not.toBeNull();
    for (const k of ["3", "4", "more"]) expect(maybeById(m!.host, `kb-drive-choice-${k}`), k).toBeNull();
  });

  it("an answered prompt takes no second key; the caption says that it was answered", async () => {
    rows = [ASKS];
    show();
    await ready();
    tap(byId(m!.host, "kb-drive-choice-1"));
    await ready();
    tap(byId(m!.host, "kb-drive-choice-1"));
    await settle(40);
    expect(rig.sent()).toHaveLength(1);
    expect(byId(m!.host, "kb-drive-choice-caption").textContent).toBe("Answer sent.");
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

  it("contact alone, or a press the scroll takes over, answers nothing; a tap answers once", async () => {
    rows = [ASKS];
    show();
    await ready();
    press(byId(m!.host, "kb-drive-choice-1"));
    press(byId(m!.host, "kb-drive-choice-1"), "pointercancel");
    await settle(40);
    expect(rig.sent()).toEqual([]);
    tap(byId(m!.host, "kb-drive-choice-1"));
    await settle(40);
    expect(rig.sent()).toHaveLength(1);
  });

  it("a click that lands on another answer than the one touched answers nothing", async () => {
    rows = [ASKS];
    show();
    await ready();
    press(byId(m!.host, "kb-drive-choice-2"));
    press(byId(m!.host, "kb-drive-choice-2"), "pointerup");
    click(byId(m!.host, "kb-drive-choice-1"));
    await settle(40);
    expect(rig.sent()).toEqual([]);
  });

  it("a swipe that starts on 5-9 does not open it", () => {
    rows = [ASKS];
    show();
    press(byId(m!.host, "kb-drive-choice-more"));
    press(byId(m!.host, "kb-drive-choice-more"), "pointercancel");
    expect(byId(m!.host, "kb-drive-choice-more").getAttribute("aria-expanded")).toBe("false");
  });

  it("an answer names the prompt the finger touched, not one drawn before the finger lifted", async () => {
    const first = [" First?", " \u276f 1. Yes", "   2. No"];
    rows = [ASKS];
    rig.shows(first);
    show();
    await settle(40);
    // Touched after the bar stood still, while the second read of the screen is still to come.
    act(() => void vi.advanceTimersByTime(SETTLE_MS));
    press(byId(m!.host, "kb-drive-choice-1"));
    rig.shows([" Second?", " \u276f 1. Yes", "   2. No"]);
    await act(async () => {
      vi.advanceTimersByTime(SCREEN_AGAIN_MS);
    });
    await ready();
    press(byId(m!.host, "kb-drive-choice-1"), "pointerup");
    click(byId(m!.host, "kb-drive-choice-1"));
    await settle(40);
    // The daemon compares the token with the screen and refuses an old one.
    expect(rig.sent().map((b) => b.prompt)).toEqual([rig.token(first)]);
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
    rows = [{ ...ASKS, detail_reason: "plan approval" }];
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
    tap(byId(m!.host, "kb-drive-choice-more"));
    const more = byId(m!.host, "kb-drive-choice-more");
    expect(more.textContent).toBe("");
    expect(more.querySelector("svg")).not.toBeNull();
    expect(maybeById(m!.host, "kb-drive-choice-9")).not.toBeNull();
  });
});
