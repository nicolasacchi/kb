// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { MemoryRouter, useLocation, useNavigate } from "react-router-dom";

const state = vi.hoisted(() => ({
  admitted: true,
  terms: [] as unknown[],
  live: [] as unknown[],
  isLoading: false,
  isError: false,
  liveLoading: false,
}));
vi.mock("../../hooks/useArtifactHost", () => ({
  useIdentity: () => (state.admitted ? { terminal_admitted: true } : { terminal_admitted: false }),
}));
vi.mock("./useNotifyTerms", () => ({
  useNotifyTerms: () => ({ terms: state.terms, isLoading: state.isLoading, isError: state.isError }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({
  useLiveSessions: () => ({ rows: state.live, loading: state.liveLoading }),
}));
const toastInfo = vi.hoisted(() => vi.fn());
const toastGone = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast", () => ({ toast: { info: toastInfo, ok: vi.fn(), err: vi.fn() }, dismissToast: toastGone }));

import NotifyHost from "./NotifyHost";
import { peekMarks, __resetMarks } from "./attention";
import { dropFocusIntent } from "../focusIntent";
import { LiveTerminal } from "../focusTestKit";
import { publishSplit } from "../split/splitPage";
import { NOTIFY_KEY } from "./notifyPref";
import { LABELS_KEY, setLabel } from "../hub/termPrefs";
import { __resetNotifySupport } from "./notifySupport";
import { keepAlways, setQuiet } from "../push/quietHours";
import { resetAttentionForTest } from "../../hooks/useDocumentTitle";
import { makeSnooze } from "../../lib/snooze";
import { __resetSnoozes, addSnooze, removeSnooze } from "../../lib/snoozeStore";
import type { LiveStatusRow } from "../../api/sessions";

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
let where = "";
let go: (to: string) => void = () => {};
function Probe() {
  const l = useLocation();
  loc = l.pathname;
  where = l.pathname + l.search;
  go = useNavigate();
  return null;
}
function ui(path: string) {
  return (
    <MemoryRouter initialEntries={[path]}>
      <NotifyHost />
      <Probe />
    </MemoryRouter>
  );
}
function setHidden(v: boolean) {
  Object.defineProperty(document, "hidden", { configurable: true, get: () => v });
}

beforeEach(() => {
  state.admitted = true;
  state.terms = [term("a"), term("b")];
  state.live = [lv("a"), lv("b")];
  state.isLoading = state.isError = state.liveLoading = false;
  toastInfo.mockReset();
  toastGone.mockReset();
  __resetMarks();
  setHidden(false);
  localStorage.clear();
  __resetNotifySupport();
  resetAttentionForTest();
  document.title = "kb";
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function change(r: ReturnType<typeof render>, path: string, live: unknown[], terms?: unknown[]) {
  state.live = live;
  if (terms) state.terms = terms;
  act(() => r.rerender(ui(path)));
}

describe("NotifyHost", () => {
  it("no toast on first render, even when something is already blocked", () => {
    state.live = [lv("a"), lv("b", { blocked: true })];
    render(ui("/terminals/a"));
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it("two terminals on the page: neither raises a toast or keeps a mark, a third does, and its Go takes the active one's place", () => {
    state.terms = [term("a"), term("b"), term("c")];
    state.live = [lv("a"), lv("b"), lv("c")];
    publishSplit({ pageId: "a", ids: ["a", "b"], active: "b", shown: ["a", "b"], activate: vi.fn() });
    try {
      const r = render(ui("/terminals/a"));
      change(r, "/terminals/a", [lv("a", { state: "waiting" }), lv("b", { state: "waiting" }), lv("c", { state: "waiting" })]);
      expect(toastInfo.mock.calls.map((c) => c[0])).toEqual([expect.stringContaining("Title c")]);
      expect(Object.keys(peekMarks())).toEqual(["c"]);
      act(() => toastInfo.mock.calls[0][1].onClick());
      expect(where).toBe("/terminals/a?beside=c");
    } finally {
      act(() => publishSplit(null));
    }
  });

  it("the one of the two that a narrow window does not show is not on screen", () => {
    publishSplit({ pageId: "a", ids: ["a", "b"], active: "a", shown: ["a"], activate: vi.fn() });
    try {
      const r = render(ui("/terminals/a"));
      change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })]);
      expect(toastInfo).toHaveBeenCalledTimes(1);
    } finally {
      act(() => publishSplit(null));
    }
  });

  it("asks toast has exact wording, a Go action and navigates by the hub builder", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true, last_line: "SECRET-LINE", blocked_tool: "SECRET-TOOL" })]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
    const [msg, action] = toastInfo.mock.calls[0];
    expect(msg).toBe("Title b (proj) needs you");
    expect(action.label).toBe("Go");
    act(() => action.onClick());
    expect(loc).toBe("/terminals/b");
    // The terminal that opens gets the keyboard.
    const opened = render(<LiveTerminal id="b" />);
    expect(document.activeElement).toBe(opened.getByTestId("input-b"));
    dropFocusIntent();
    expect(peekMarks().b).toEqual({ asks: true, finishedUnseen: false });
    expect(JSON.stringify(toastInfo.mock.calls)).not.toMatch(/SECRET|\/w\//);
  });

  it("a toast names the terminal by the operator's hub label, else its live title", () => {
    localStorage.setItem("kb-term-labels", JSON.stringify([["b", "Deploy box"]]));
    state.terms = [term("a"), term("b"), term("c")];
    state.live = [lv("a"), lv("b"), lv("c")];
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true }), lv("c", { blocked: true })]);
    const msgs = toastInfo.mock.calls.map((c) => c[0]);
    expect(msgs).toContain("Deploy box (proj) needs you");
    expect(msgs).toContain("Title c (proj) needs you");
    expect(JSON.stringify(msgs)).not.toContain("Title b");
  });

  it("a toast uses the label the server keeps, over this browser's own", () => {
    localStorage.setItem("kb-term-labels", JSON.stringify([["b", "Local name"]]));
    state.terms = [term("a"), term("b", { label: "Deploy box", pinned: false, title: null })];
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })]);
    expect(toastInfo.mock.calls.map((c) => c[0])).toEqual(["Deploy box (proj) needs you"]);
  });

  it("reads the hub prefs once per change, not once per pass; a rename is no event and names the next toast", () => {
    const reads = vi.spyOn(Storage.prototype, "getItem");
    try {
      const labelReads = () => reads.mock.calls.filter((c) => c[0] === LABELS_KEY).length;
      const r = render(ui("/terminals/a"));
      const mounted = labelReads();
      change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
      change(r, "/terminals/a", [lv("a"), lv("b")]);
      expect(toastInfo).toHaveBeenCalledTimes(1);
      expect(labelReads()).toBe(mounted);

      toastInfo.mockReset();
      act(() => setLabel("b", "Deploy box"));
      expect(toastInfo).not.toHaveBeenCalled();
      change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })]);
      expect(toastInfo.mock.calls.map((c) => c[0])).toEqual(["Deploy box (proj) needs you"]);
    } finally {
      reads.mockRestore();
    }
  });

  it("finished toast has distinct wording and sets a finished-unseen mark", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    expect(toastInfo.mock.calls[0][0]).toBe("Title b (proj) finished");
    expect(peekMarks().b).toEqual({ asks: false, finishedUnseen: true });
    // viewing b clears the unseen mark
    act(() => go("/terminals/b"));
    change(r, "/terminals/b", [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b).toBeUndefined();
  });

  it("summary toast for more than 3 events leads to the hub", () => {
    const ids = ["a", "b", "c", "d", "e"];
    state.terms = ids.map((i) => term(i));
    state.live = ids.map((i) => lv(i));
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", ids.map((i) => lv(i, { blocked: i !== "a" })));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toBe("4 terminals need attention");
    act(() => toastInfo.mock.calls[0][1].onClick());
    expect(loc).toBe("/terminals");
  });

  it("nothing when not admitted", () => {
    state.admitted = false;
    const r = render(ui("/"));
    change(r, "/", [lv("a"), lv("b", { blocked: true })]);
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it("the viewed terminal is silent, unless the tab is hidden", () => {
    const r = render(ui("/terminals/b"));
    change(r, "/terminals/b", [lv("a"), lv("b", { blocked: true })]);
    expect(toastInfo).not.toHaveBeenCalled();
    setHidden(true);
    change(r, "/terminals/b", [lv("a"), lv("b", { blocked: false }), ]);
    change(r, "/terminals/b", [lv("a"), lv("b", { blocked: true })]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });

  it("a failed poll keeps the marks, the title count and the baseline; recovery notifies only the real transition", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b).toEqual({ asks: false, finishedUnseen: true });
    expect(document.title).toBe("(1) kb");
    toastInfo.mockReset();
    state.isError = true;
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b).toEqual({ asks: false, finishedUnseen: true });
    expect(document.title).toBe("(1) kb");
    state.isError = false;
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting", blocked: true })]);
    expect(peekMarks().b?.finishedUnseen).toBe(true);
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toBe("Title b (proj) needs you");
  });

  it("a successful list still prunes: a terminal that left the list loses its mark", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b).toBeDefined();
    change(r, "/terminals/a", [lv("a")], [term("a")]);
    expect(peekMarks().b).toBeUndefined();
    expect(document.title).toBe("kb");
  });

  it("losing admission still resets everything", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    state.admitted = false;
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b).toBeUndefined();
    expect(document.title).toBe("kb");
  });

  it("ended terminals never notify", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })], [term("a"), term("b", { pane_dead: true })]);
    expect(toastInfo).not.toHaveBeenCalled();
  });
});

describe("NotifyHost and what an agent told", () => {
  const P = "/terminals/a";
  const told = (text: string, at_unix = 100) => ({ told: { text, at_unix } });
  const said = () => toastInfo.mock.calls.map((c) => c[0] as string);

  it("each new line is one toast; what was told before the page opened is none", () => {
    state.live = [lv("a"), lv("b", told("before"))];
    const r = render(ui(P));
    change(r, P, [lv("a"), lv("b", told("before"))]);
    expect(toastInfo).not.toHaveBeenCalled();
    change(r, P, [lv("a"), lv("b", told("It is live", 200))]);
    // The same row again, and one read without it.
    change(r, P, [lv("a"), lv("b", told("It is live", 200))]);
    change(r, P, [lv("a")]);
    change(r, P, [lv("a"), lv("b", told("It is live", 200))]);
    expect(said()).toEqual(["Title b (proj): It is live"]);
    expect(peekMarks()).toEqual({});
    act(() => toastInfo.mock.calls[0][1].onClick());
    expect(where).toBe("/terminals/b");
  });

  it("the terminal on screen is told too, for the device shows nothing meanwhile", () => {
    const r = render(ui(P));
    change(r, P, [lv("a", told("The build is there")), lv("b")]);
    expect(said()).toEqual(["Title a (proj): The build is there"]);
    expect(toastInfo.mock.calls[0][1].label).toBe("OK");
  });

  it("a burst is one toast, and what is no line is none", () => {
    const ids = ["a", "b", "c", "d", "e"];
    state.terms = ids.map((i) => term(i));
    state.live = ids.map((i) => lv(i));
    const r = render(ui("/terminals"));
    const odd = [null, "text", {}, { text: 5, at_unix: 1 }, { text: "x", at_unix: null }];
    change(r, "/terminals", ids.map((i, n) => lv(i, { told: odd[n] })));
    expect(toastInfo).not.toHaveBeenCalled();
    change(r, "/terminals", ids.map((i) => lv(i, told("ready", 300))));
    expect(said()).toEqual(["5 terminals told you something"]);
  });
});

// A holder is stale after ONE missed 2 s probe and may answer the very next read. A stale read raises
// nothing and shows no ask, but it must not lose anything either: only a dead pane ends a terminal.
describe("NotifyHost and a terminal that is stale for a read", () => {
  const P = "/terminals/a";
  const ALIVE = () => [term("a"), term("b")];
  const B_STALE = () => [term("a"), term("b", { stale: true })];

  it("one stale read keeps a finished-unseen mark and the title count; both are still there when it answers", () => {
    const r = render(ui(P));
    change(r, P, [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b).toEqual({ asks: false, finishedUnseen: true });
    expect(document.title).toBe("(1) kb");

    change(r, P, [lv("a"), lv("b", { state: "waiting" })], B_STALE());
    expect(peekMarks().b).toEqual({ asks: false, finishedUnseen: true });
    expect(document.title).toBe("(1) kb");

    change(r, P, [lv("a"), lv("b", { state: "waiting" })], ALIVE());
    expect(peekMarks().b).toEqual({ asks: false, finishedUnseen: true });
    expect(document.title).toBe("(1) kb");
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });

  it("working, then one read stale and blocked, then alive and blocked: the ask is raised once, when it answers", () => {
    const r = render(ui(P));
    change(r, P, [lv("a"), lv("b", { blocked: true })], B_STALE());
    expect(toastInfo).not.toHaveBeenCalled();
    expect(peekMarks().b).toBeUndefined();

    change(r, P, [lv("a"), lv("b", { blocked: true })], ALIVE());
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toBe("Title b (proj) needs you");
    expect(peekMarks().b).toEqual({ asks: true, finishedUnseen: false });

    change(r, P, [lv("a"), lv("b", { blocked: true })], ALIVE());
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });

  it("an ask already raised is not raised again after a stale read; its mark hides while stale and returns", () => {
    const r = render(ui(P));
    change(r, P, [lv("a"), lv("b", { blocked: true })]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(peekMarks().b).toEqual({ asks: true, finishedUnseen: false });

    change(r, P, [lv("a"), lv("b", { blocked: true })], B_STALE());
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(peekMarks().b).toBeUndefined();

    change(r, P, [lv("a"), lv("b", { blocked: true })], ALIVE());
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(peekMarks().b).toEqual({ asks: true, finishedUnseen: false });
  });

  it("stale for many reads, then alive and unchanged: nothing is raised and nothing is marked", () => {
    const r = render(ui(P));
    for (let i = 0; i < 4; i += 1) change(r, P, [lv("a"), lv("b")], B_STALE());
    change(r, P, [lv("a"), lv("b")], ALIVE());
    change(r, P, [lv("a"), lv("b")], ALIVE());
    expect(toastInfo).not.toHaveBeenCalled();
    expect(peekMarks()).toEqual({});
    expect(document.title).toBe("kb");
  });

  it("stale, then really dead: a finished-unseen mark is dropped at the dead pane, not at the stale read", () => {
    const r = render(ui(P));
    change(r, P, [lv("a"), lv("b", { state: "waiting" })]);
    change(r, P, [lv("a"), lv("b", { state: "waiting" })], B_STALE());
    expect(document.title).toBe("(1) kb");
    change(r, P, [lv("a"), lv("b", { state: "waiting" })], [term("a"), term("b", { pane_dead: true })]);
    expect(peekMarks().b).toBeUndefined();
    expect(document.title).toBe("kb");
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });

  it("an unbound terminal: stale is silent, then its dead pane is finished exactly once", () => {
    const unbound = (p: Record<string, unknown> = {}) => [term("a"), term("u", { session_id: null, ...p })];
    state.terms = unbound();
    state.live = [lv("a")];
    const r = render(ui(P));
    change(r, P, [lv("a")], unbound({ stale: true }));
    expect(toastInfo).not.toHaveBeenCalled();
    expect(document.title).toBe("kb");

    change(r, P, [lv("a")], unbound({ pane_dead: true }));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toMatch(/finished$/);
    expect(document.title).toBe("(1) kb");

    change(r, P, [lv("a")], unbound({ pane_dead: true }));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(document.title).toBe("(1) kb");
  });
});

describe("NotifyHost browser Notification", () => {
  class Fake {
    static made: { title: string; opts: { body: string; tag: string } }[] = [];
    static permission = "granted";
    static requestPermission = vi.fn();
    onclick: (() => void) | null = null;
    constructor(public title: string, public opts: { body: string; tag: string }) {
      Fake.made.push({ title, opts });
    }
    close() {}
  }
  beforeEach(() => {
    Fake.made = [];
    Fake.permission = "granted";
    Fake.requestPermission.mockReset();
    vi.stubGlobal("Notification", Fake);
  });
  const fire = () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true, last_line: "SECRET" })]);
  };

  it("pref off -> never", () => {
    setHidden(true);
    fire();
    expect(Fake.made).toHaveLength(0);
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });
  it("pref on but visible -> never", () => {
    localStorage.setItem(NOTIFY_KEY, "1");
    fire();
    expect(Fake.made).toHaveLength(0);
  });
  it("pref on + hidden + granted -> exactly one, tagged, without secrets", () => {
    localStorage.setItem(NOTIFY_KEY, "1");
    setHidden(true);
    fire();
    expect(Fake.made).toHaveLength(1);
    expect(Fake.made[0].opts.tag).toBe("kb-term-b");
    expect(Fake.made[0].opts.body).toBe("Title b (proj) needs you");
    expect(JSON.stringify(Fake.made)).not.toContain("SECRET");
  });
  it("in the quiet hours the toast alone, unless questions ring or this device always does", () => {
    const night = { rev: 1, on: true, from: 1380, to: 420, questions: false };
    localStorage.setItem(NOTIFY_KEY, "1");
    setHidden(true);
    vi.setSystemTime(new Date(2026, 11, 25, 3, 0));
    const again = (): void => {
      cleanup();
      __resetMarks();
      state.live = [lv("a"), lv("b")];
      fire();
    };
    try {
      setQuiet(night);
      fire();
      expect(toastInfo).toHaveBeenCalledTimes(1);
      expect(Fake.made).toHaveLength(0);
      setQuiet({ ...night, questions: true });
      again();
      expect(Fake.made).toHaveLength(1);
      setQuiet(night);
      keepAlways(true);
      again();
      expect(Fake.made).toHaveLength(2);
      keepAlways(false);
      vi.setSystemTime(new Date(2026, 11, 25, 7, 0));
      again();
      expect(Fake.made).toHaveLength(3);
    } finally {
      setQuiet(null);
      vi.useRealTimers();
    }
  });
  it("hidden + default/denied -> never, and the host never requests permission", () => {
    localStorage.setItem(NOTIFY_KEY, "1");
    setHidden(true);
    for (const p of ["default", "denied"]) {
      Fake.permission = p;
      fire();
      cleanup();
      toastInfo.mockReset();
      __resetMarks();
    }
    expect(Fake.made).toHaveLength(0);
    expect(Fake.requestPermission).not.toHaveBeenCalled();
  });
});

describe("NotifyHost extra", () => {
  it("legacy /term/<id> path counts as the viewed terminal", () => {
    const r = render(ui("/term/b"));
    change(r, "/term/b", [lv("a"), lv("b", { blocked: true })]);
    expect(toastInfo).not.toHaveBeenCalled();
  });

  it("asks mark clears when the row unblocks", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })]);
    expect(peekMarks().b?.asks).toBe(true);
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: false })]);
    expect(peekMarks().b).toBeUndefined();
  });

  it("finished events folded into a summary still set marks", () => {
    const ids = ["a", "b", "c", "d", "e"];
    state.terms = ids.map((i) => term(i));
    state.live = ids.map((i) => lv(i));
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", ids.map((i) => lv(i, { state: "waiting" })));
    expect(toastInfo.mock.calls[0][0]).toBe("4 terminals finished");
    expect(peekMarks().e).toEqual({ asks: false, finishedUnseen: true });
    expect(peekMarks().a).toBeUndefined();
  });

  it("becoming visible clears the viewed terminal's finished mark without a data change", () => {
    setHidden(true);
    const r = render(ui("/terminals/b"));
    change(r, "/terminals/b", [lv("a"), lv("b", { state: "waiting" })]);
    expect(peekMarks().b?.finishedUnseen).toBe(true);
    setHidden(false);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(peekMarks().b).toBeUndefined();
  });
});

describe("NotifyHost Notification click and summary", () => {
  const made: { onclick: (() => void) | null; opts: { tag: string; body: string } }[] = [];
  class Fake {
    static permission = "granted";
    onclick: (() => void) | null = null;
    opts: { tag: string; body: string };
    constructor(_t: string, opts: { tag: string; body: string }) {
      this.opts = opts;
      made.push(this);
    }
    close() {}
  }
  beforeEach(() => {
    made.length = 0;
    vi.stubGlobal("Notification", Fake);
    localStorage.setItem(NOTIFY_KEY, "1");
    setHidden(true);
  });

  it("onclick focuses and navigates to the Go URL", () => {
    const focus = vi.spyOn(window, "focus").mockImplementation(() => {});
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })]);
    expect(made).toHaveLength(1);
    act(() => made[0].onclick!());
    expect(focus).toHaveBeenCalled();
    expect(loc).toBe("/terminals/b");
  });

  it("a summary raises exactly one OS notification tagged kb-term-summary", () => {
    const ids = ["a", "b", "c", "d", "e"];
    state.terms = ids.map((i) => term(i));
    state.live = ids.map((i) => lv(i));
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", ids.map((i) => lv(i, { blocked: i !== "a" })));
    expect(made).toHaveLength(1);
    expect(made[0].opts.tag).toBe("kb-term-summary");
  });
});

describe("NotifyHost NOTIFYWIRE", () => {
  it("a Notification constructor that throws (Android Chrome) still toasts, never escapes, and is tried once", () => {
    let attempts = 0;
    class Throws {
      static permission = "granted";
      constructor() {
        attempts += 1;
        throw new TypeError("Illegal constructor");
      }
    }
    vi.stubGlobal("Notification", Throws);
    localStorage.setItem(NOTIFY_KEY, "1");
    setHidden(true);
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true })]);
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: false }), lv("c", { blocked: false })]);
    state.terms = [term("a"), term("b"), term("c")];
    change(r, "/terminals/a", [lv("a"), lv("b", { blocked: true }), lv("c", { state: "waiting" })]);
    expect(toastInfo.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(attempts).toBe(1);
  });

  it("a hidden finished event puts the count in the title; becoming visible on that terminal restores it exactly", () => {
    setHidden(true);
    const before = document.title;
    const r = render(ui("/terminals/b"));
    change(r, "/terminals/b", [lv("a"), lv("b", { state: "waiting" })]);
    expect(document.title).toBe("(1) kb");
    setHidden(false);
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(document.title).toBe(before);
  });

  it("the finished count clears when the operator opens that terminal", () => {
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
    expect(document.title).toBe("(1) kb");
    act(() => go("/terminals/b"));
    change(r, "/terminals/b", [lv("a"), lv("b", { state: "waiting" })]);
    expect(document.title).toBe("kb");
  });

  it("an unbound terminal whose pane dies is one finished toast and a title count", () => {
    state.terms = [term("a"), term("u", { session_id: null })];
    state.live = [lv("a")];
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a")], [term("a"), term("u", { session_id: null, pane_dead: true })]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toMatch(/finished$/);
    expect(document.title).toBe("(1) kb");
  });

  describe("app badge", () => {
    const setAppBadge = vi.fn();
    const clearAppBadge = vi.fn();
    beforeEach(() => {
      setAppBadge.mockReset().mockResolvedValue(undefined);
      clearAppBadge.mockReset().mockResolvedValue(undefined);
      Object.defineProperty(navigator, "setAppBadge", { configurable: true, value: setAppBadge });
      Object.defineProperty(navigator, "clearAppBadge", { configurable: true, value: clearAppBadge });
    });
    afterEach(() => {
      delete (navigator as unknown as Record<string, unknown>).setAppBadge;
      delete (navigator as unknown as Record<string, unknown>).clearAppBadge;
    });
    it("follows the finished count and clears when it drops", () => {
      const r = render(ui("/terminals/a"));
      change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
      expect(setAppBadge).toHaveBeenLastCalledWith(1);
      act(() => go("/terminals/b"));
      change(r, "/terminals/b", [lv("a"), lv("b", { state: "waiting" })]);
      expect(clearAppBadge).toHaveBeenCalled();
    });
    it("a rejected badge call is swallowed", async () => {
      setAppBadge.mockRejectedValue(new Error("nope"));
      const r = render(ui("/terminals/a"));
      change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
      await Promise.resolve();
      expect(document.title).toBe("(1) kb");
    });
    it("an absent Badging API is fine", () => {
      delete (navigator as unknown as Record<string, unknown>).setAppBadge;
      delete (navigator as unknown as Record<string, unknown>).clearAppBadge;
      const r = render(ui("/terminals/a"));
      change(r, "/terminals/a", [lv("a"), lv("b", { state: "waiting" })]);
      expect(document.title).toBe("(1) kb");
    });
  });
});

describe("a context that is almost full", () => {
  const ctx = (id: string, pct: number) => lv(id, { status: { context_pct: pct } });

  it("is said once, with a way there; the terminal on screen is named without one", () => {
    state.live = [ctx("a", 50), ctx("b", 50)];
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [ctx("a", 50), ctx("b", 82.6)]);
    change(r, "/terminals/a", [ctx("a", 50), ctx("b", 84)]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toBe("Title b (proj): context 82% full");
    act(() => toastInfo.mock.calls[0][1].onClick());
    expect(loc).toBe("/terminals/b");
    toastInfo.mockReset();
    change(r, "/terminals/b", [ctx("a", 50), ctx("b", 10)]);
    change(r, "/terminals/b", [ctx("a", 50), ctx("b", 80)]);
    expect(toastInfo.mock.calls).toEqual([["Title b (proj): context 80% full", undefined]]);
  });

  it("a burst is one notice, and Off says nothing", () => {
    const ids = ["a", "b", "c", "d"];
    state.terms = ids.map((id) => term(id));
    state.live = ids.map((id) => ctx(id, 10));
    const r = render(ui("/terminals"));
    change(r, "/terminals", ids.map((id) => ctx(id, 90)));
    expect(toastInfo.mock.calls.map((c) => c[0])).toEqual(["4 sessions have an almost full context"]);
    toastInfo.mockReset();
    localStorage.setItem("kb-term-context-notice", "off");
    change(r, "/terminals", ids.map((id) => ctx(id, 10)));
    change(r, "/terminals", ids.map((id) => ctx(id, 95)));
    expect(toastInfo).not.toHaveBeenCalled();
  });
});

describe("NotifyHost and a restart of the daemon", () => {
  const P = "/terminals/a";
  const asks = (at: number) => [lv("a"), lv("b", { blocked: true, blocked_since_unix: at })];
  it("a question that is said again is told once; the next one is told", () => {
    const r = render(ui(P));
    change(r, P, asks(1_000));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    // The daemon restarted: no session, then the guess of the sweep, then the question with its own time.
    change(r, P, [], [term("a"), term("b", { session_id: null })]);
    change(r, P, [lv("a"), lv("b", { state: "waiting" })], [term("a"), term("b")]);
    change(r, P, asks(999));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(peekMarks().b).toEqual({ asks: true, finishedUnseen: false });
    change(r, P, [lv("a"), lv("b")]);
    change(r, P, asks(1_050));
    expect(toastInfo).toHaveBeenCalledTimes(2);
  });
  it("a question asked while the daemon was away is told", () => {
    const r = render(ui(P));
    change(r, P, [], [term("a"), term("b", { session_id: null })]);
    change(r, P, asks(1_000), [term("a"), term("b")]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
  });
});

// SNOOZE - a snoozed blocked session asks nobody until it wakes.
describe("NotifyHost and a question that is over", () => {
  const P = "/terminals/a";
  const asks = (at = 1_000) => [lv("a"), lv("b", { blocked: true, blocked_since_unix: at })];
  const quiet = () => [lv("a"), lv("b")];
  beforeEach(() => {
    let n = 40;
    toastInfo.mockImplementation(() => (n += 1));
  });

  it("answered elsewhere: its toast goes; one that is still asked keeps it", () => {
    const r = render(ui(P));
    change(r, P, asks());
    expect(toastInfo).toHaveBeenCalledTimes(1);
    change(r, P, asks());
    expect(toastGone).not.toHaveBeenCalled();
    change(r, P, quiet());
    expect(toastGone.mock.calls).toEqual([[41]]);
  });

  it("the live row says that it is answered while the terminals list is behind: no question, no toast", () => {
    const r = render(ui(P));
    change(r, P, quiet(), [term("a"), term("b", { blocked: true })]);
    expect(toastInfo).not.toHaveBeenCalled();
    expect(peekMarks().b).toBeUndefined();
  });

  it("another question takes the place of the first", () => {
    const r = render(ui(P));
    change(r, P, asks(1_000));
    change(r, P, asks(1_050));
    expect(toastInfo).toHaveBeenCalledTimes(2);
    expect(toastGone.mock.calls).toEqual([[41]]);
  });

  it("opening the terminal takes its toast away; a read that its holder missed does not", () => {
    const r = render(ui(P));
    change(r, P, asks());
    change(r, P, asks(), [term("a"), term("b", { stale: true })]);
    expect(toastGone).not.toHaveBeenCalled();
    change(r, P, asks(), [term("a"), term("b")]);
    act(() => go("/terminals/b"));
    expect(toastGone.mock.calls).toEqual([[41]]);
  });

  it("a burst stays until none of its terminals asks", () => {
    const ids = ["a", "b", "c", "d", "e"];
    const all = (n: number) => ids.map((i, k) => lv(i, { blocked: k > 0 && k <= n }));
    state.terms = ids.map((i) => term(i));
    state.live = all(0);
    const r = render(ui(P));
    change(r, P, all(4));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    change(r, P, all(1));
    expect(toastGone).not.toHaveBeenCalled();
    change(r, P, all(0));
    expect(toastGone.mock.calls).toEqual([[41]]);
  });

  it("a turn that a person stopped is not told as finished", () => {
    const r = render(ui(P));
    change(r, P, [lv("a"), lv("b", { state: "waiting", stopped: true })]);
    expect(toastInfo).not.toHaveBeenCalled();
    expect(peekMarks().b).toBeUndefined();
  });

  it("the desktop's notification is closed with it", () => {
    const closed = vi.fn();
    class Fake {
      static permission = "granted";
      onclick: (() => void) | null = null;
      close = closed;
    }
    vi.stubGlobal("Notification", Fake);
    localStorage.setItem(NOTIFY_KEY, "1");
    setHidden(true);
    const r = render(ui(P));
    change(r, P, asks());
    expect(closed).not.toHaveBeenCalled();
    change(r, P, quiet());
    expect(closed).toHaveBeenCalledTimes(1);
  });

  it("of what the service worker shows, only questions of terminals that ask no more are closed", async () => {
    const shown = [
      { data: { kind: "asks", term: "a" }, close: vi.fn() },
      { data: { kind: "asks", term: "b" }, close: vi.fn() },
      { data: { kind: "finished", term: "a" }, close: vi.fn() },
      { data: { term: "a" }, close: vi.fn() },
    ];
    Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { getRegistration: async () => ({ getNotifications: async () => shown }) } });
    const flush = () => act(async () => void (await new Promise((done) => setTimeout(done, 5))));
    try {
      state.live = asks();
      const r = render(ui(P));
      await flush();
      expect(shown.map((n) => n.close.mock.calls.length > 0)).toEqual([true, false, false, false]);
      change(r, P, quiet());
      await flush();
      expect(shown[1].close).toHaveBeenCalledTimes(1);
      expect(shown[2].close).not.toHaveBeenCalled();
      expect(shown[3].close).not.toHaveBeenCalled();
    } finally {
      Reflect.deleteProperty(navigator, "serviceWorker");
    }
  });
});

describe("NotifyHost and snooze", () => {
  it("no toast and no asks mark while snoozed; the ask fires when the snooze is lifted", () => {
    __resetSnoozes();
    const blockedB = lv("b", { blocked: true });
    addSnooze(makeSnooze(blockedB as unknown as LiveStatusRow, "1h", Date.now()));
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), blockedB]);
    expect(toastInfo).not.toHaveBeenCalled();
    expect(peekMarks().b).toBeUndefined();
    act(() => removeSnooze("s-b"));
    expect(toastInfo).toHaveBeenCalledTimes(1);
    expect(toastInfo.mock.calls[0][0]).toBe("Title b (proj) needs you");
    expect(peekMarks().b).toEqual({ asks: true, finishedUnseen: false });
    __resetSnoozes();
  });

  it("a question that was told before it was snoozed asks again when it wakes", () => {
    __resetSnoozes();
    const blockedB = lv("b", { blocked: true, blocked_since_unix: 1_000 });
    const r = render(ui("/terminals/a"));
    change(r, "/terminals/a", [lv("a"), blockedB]);
    expect(toastInfo).toHaveBeenCalledTimes(1);
    act(() => void addSnooze(makeSnooze(blockedB as unknown as LiveStatusRow, "1h", Date.now())));
    act(() => removeSnooze("s-b"));
    expect(toastInfo).toHaveBeenCalledTimes(2);
    __resetSnoozes();
  });
});
