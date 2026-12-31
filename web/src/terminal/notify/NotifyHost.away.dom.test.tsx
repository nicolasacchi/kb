// @vitest-environment jsdom
// A system notification comes when the operator is at no page of kb, also where the desktop calls none of them hidden.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";

const state = vi.hoisted(() => ({ terms: [] as unknown[], live: [] as unknown[] }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("./useNotifyTerms", () => ({
  useNotifyTerms: () => ({ terms: state.terms, isLoading: false, isError: false }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: state.live, loading: false }) }));
const toastInfo = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast", () => ({ toast: { info: toastInfo, ok: vi.fn(), err: vi.fn() }, dismissToast: vi.fn() }));

import NotifyHost from "./NotifyHost";
import { __resetMarks, peekMarks } from "./attention";
import { FakeLocks, installLocks, settle } from "./pageLocksKit";
import { NOTIFY_KEY, setNotifySays } from "./notifyPref";
import { __resetNotifySupport } from "./notifySupport";
import { __resetPages } from "./windows";
import { PUSH_KEY } from "../push/device";
import { resetAttentionForTest } from "../../hooks/useDocumentTitle";

class Note {
  static made: Note[] = [];
  static permission = "granted";
  onclick: (() => void) | null = null;
  close = vi.fn();
  constructor(
    public title: string,
    public opts: { body: string; tag: string },
  ) {
    Note.made.push(this);
  }
}
const bodies = (): string[] => Note.made.map((n) => n.opts.body);

const term = (id: string, p: Record<string, unknown> = {}) => ({
  id,
  harness: "claude",
  cwd: "/w/proj",
  started_unix: 1,
  pane_dead: false,
  session_id: `s-${id}`,
  ...p,
});
const lv = (id: string, p: Record<string, unknown> = {}) => ({
  session_id: `s-${id}`,
  state: "working",
  blocked: false,
  title: `Title ${id}`,
  ...p,
});

let loc = "";
function Probe() {
  loc = useLocation().pathname;
  return null;
}
const ui = (path: string) => (
  <MemoryRouter initialEntries={[path]}>
    <NotifyHost />
    <Probe />
  </MemoryRouter>
);

let locks: FakeLocks;
let uninstall: () => void;
let focused: boolean;
beforeEach(() => {
  locks = new FakeLocks();
  uninstall = installLocks(locks);
  focused = false;
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  vi.spyOn(window, "focus").mockImplementation(() => undefined);
  Object.defineProperty(document, "hidden", { configurable: true, get: () => false });
  localStorage.clear();
  localStorage.setItem(NOTIFY_KEY, "1");
  Note.made = [];
  vi.stubGlobal("Notification", Note);
  state.terms = [term("a"), term("b")];
  state.live = [lv("a"), lv("b")];
  toastInfo.mockReset();
  __resetMarks();
  __resetNotifySupport();
  resetAttentionForTest();
});
afterEach(() => {
  cleanup();
  __resetPages();
  uninstall();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function open(path: string): Promise<(live: unknown[], terms?: unknown[]) => Promise<void>> {
  const r = render(ui(path));
  await act(settle);
  return async (live, terms) => {
    state.live = live;
    if (terms) state.terms = terms;
    r.rerender(ui(path));
    await act(settle);
  };
}
async function hears(event: string): Promise<void> {
  await act(async () => {
    window.dispatchEvent(new Event(event));
    await settle();
  });
  await settle();
}
/** The operator comes to this page, or leaves it. */
async function goes(there: boolean): Promise<void> {
  focused = there;
  await hears(there ? "focus" : "blur");
}
const ASKS = [lv("a"), lv("b", { blocked: true })];

describe("a system notification", () => {
  it("comes from a visible page without the focus, and not from one with it", async () => {
    const change = await open("/terminals/a");
    await change(ASKS);
    expect(bodies()).toEqual(["Title b (proj) needs you"]);
    await change([lv("a"), lv("b")]);
    expect(Note.made[0].close).toHaveBeenCalled();
    await goes(true);
    await change(ASKS);
    expect(Note.made).toHaveLength(1);
    expect(toastInfo).toHaveBeenCalledTimes(2);
  });

  it("comes for the terminal on the page too; no toast covers that one, and its mark goes when he is back", async () => {
    const change = await open("/terminals/b");
    await change([lv("a"), lv("b", { state: "waiting" })]);
    expect(bodies()).toEqual(["Title b (proj) finished"]);
    expect(toastInfo).not.toHaveBeenCalled();
    expect(peekMarks().b?.finishedUnseen).toBe(true);
    await goes(true);
    expect(peekMarks().b).toBeUndefined();
  });

  it("does not come while he is in another window of kb", async () => {
    const change = await open("/terminals/a");
    const close = locks.open({ id: "z", here: true });
    await change(ASKS);
    expect(Note.made).toEqual([]);
    close();
    await change([lv("a"), lv("b")]);
    await change(ASKS);
    expect(Note.made).toHaveLength(1);
  });

  it("comes once: from the window that shows the terminal", async () => {
    locks.open({ id: "0", hub: true, terms: ["b"] });
    const change = await open("/terminals/a");
    await change([lv("a", { blocked: true }), lv("b", { blocked: true })]);
    expect(bodies()).toEqual(["Title a (proj) needs you"]);
  });

  it("a burst is one, from one window", async () => {
    const ids = ["a", "b", "c", "d", "e"];
    state.terms = ids.map((i) => term(i));
    state.live = ids.map((i) => lv(i));
    const change = await open("/terminals");
    await change(ids.map((i) => lv(i, { blocked: true })));
    expect(bodies()).toEqual(["5 terminals need attention"]);
    locks.open({ id: "0", hub: true });
    await change(ids.map((i) => lv(i)));
    await change(ids.map((i) => lv(i, { blocked: true })));
    expect(Note.made).toHaveLength(1);
  });

  it("is not raised for a question that was answered before the windows were asked", async () => {
    const change = await open("/terminals/a");
    const query = vi.spyOn(locks, "query");
    let answer = (): void => undefined;
    query.mockImplementation(async () => {
      await new Promise<void>((resolve) => (answer = resolve));
      return { held: [...locks.held], pending: [] };
    });
    await change(ASKS);
    await change([lv("a"), lv("b")]);
    answer();
    await act(settle);
    expect(query).toHaveBeenCalled();
    expect(Note.made).toEqual([]);
  });

  it("a click brings the window and the terminal to the front", async () => {
    const change = await open("/terminals/a");
    await change(ASKS);
    act(() => Note.made[0].onclick!());
    expect(window.focus).toHaveBeenCalled();
    expect(loc).toBe("/terminals/b");
  });

  it("says no more than was chosen; a toast says it all", async () => {
    const change = await open("/terminals/a");
    setNotifySays("project");
    await change([lv("a"), lv("b", { blocked: true, told: { text: "It is live", at_unix: 9 } })]);
    expect(bodies()).toEqual(["A terminal in proj needs you", "A terminal in proj told you something"]);
    expect(toastInfo.mock.calls.map((c) => c[0])).toEqual(["Title b (proj) needs you", "Title b (proj): It is live"]);
    setNotifySays("someone");
    await change([lv("a", { state: "waiting" }), lv("b", { blocked: true, told: { text: "It is live", at_unix: 9 } })]);
    expect(bodies().slice(2)).toEqual(["A terminal finished"]);
  });

  it("leaves to the push messages of this browser what they tell", async () => {
    localStorage.setItem(PUSH_KEY, JSON.stringify({ id: "d", endpoint: "https://push.test/1", finished: false }));
    state.terms = [term("a"), term("b"), term("c"), term("u", { session_id: null })];
    state.live = [lv("a"), lv("b"), lv("c")];
    const change = await open("/terminals/a");
    await change(
      [lv("a"), lv("b", { blocked: true, told: { text: "It is live", at_unix: 9 } }), lv("c", { state: "waiting" })],
      [term("a"), term("b"), term("c"), term("u", { session_id: null, pane_dead: true })],
    );
    // The end of a turn was not asked of them, and a terminal without a session is not known to them.
    expect(Note.made.map((n) => n.opts.tag)).toEqual(["kb-term-c", "kb-term-u"]);
    expect(toastInfo).toHaveBeenCalledTimes(4);
  });

  it("tells itself of a session that is over, which no push message does", async () => {
    localStorage.setItem(PUSH_KEY, JSON.stringify({ id: "d", endpoint: "https://push.test/1", finished: true }));
    const change = await open("/terminals/a");
    await change([lv("a", { state: "waiting" }), lv("b", { state: "finished" })]);
    expect(bodies()).toEqual(["Title b (proj) finished"]);
  });
});

describe("what a page tells the others", () => {
  it("follows the focus and what it shows, and ends with the page", async () => {
    await open("/terminals/a");
    expect(locks.pages()).toEqual([expect.objectContaining({ here: false, hub: true, terms: ["a"] })]);
    await goes(true);
    expect(locks.pages()).toEqual([expect.objectContaining({ here: true })]);
    // Into a document's frame of the same page: the window hears of a blur, the page keeps the focus.
    await hears("blur");
    expect(locks.pages()).toEqual([expect.objectContaining({ here: true })]);
    await goes(false);
    expect(locks.pages()).toEqual([expect.objectContaining({ here: false })]);
    await hears("pagehide");
    expect(locks.held).toEqual([]);
  });

  it("notices a focus that went without a word", async () => {
    vi.useFakeTimers();
    try {
      focused = true;
      render(ui("/d/kb/x"));
      await act(() => vi.advanceTimersByTimeAsync(0));
      expect(locks.pages()).toEqual([expect.objectContaining({ here: true, hub: false })]);
      focused = false;
      await act(() => vi.advanceTimersByTimeAsync(1_000));
      await vi.advanceTimersByTimeAsync(0);
      expect(locks.pages()).toEqual([expect.objectContaining({ here: false })]);
    } finally {
      vi.useRealTimers();
    }
  });
});
