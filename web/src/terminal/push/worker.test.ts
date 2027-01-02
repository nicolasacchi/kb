// The service worker as the browser runs it: its file, with a stand-in for its global scope.
import { beforeEach, describe, expect, it, vi } from "vitest";
import { APPS_CACHE, APPS_URL } from "../hub/windowApp";
import { NOTIFY_SAYS_CACHE, NOTIFY_SAYS_URL } from "../notify/notifyPref";

// Node's fs via `process.getBuiltinModule`, typed by hand: web/ carries no Node typings, and Vite does not import
// a file of the public folder.
const node = globalThis as unknown as { process: { getBuiltinModule(name: string): unknown } };
const fs = node.process.getBuiltinModule("node:fs") as { readFileSync(url: URL, enc: "utf8"): string };
const source = fs.readFileSync(new URL("../../../public/push-sw.js", import.meta.url), "utf8");

const CHROME = "Mozilla/5.0 (Linux; Android 15) Chrome/150.0 Mobile Safari/537.36";
const SAFARI = "Mozilla/5.0 (iPhone; CPU iPhone OS 20_0 like Mac OS X) Version/20.0 Mobile Safari/604.1";

interface Page {
  url: string;
  visibilityState: "visible" | "hidden";
  focused: boolean;
  focus: () => Promise<void>;
  postMessage: (m: unknown, ports?: MessagePort[]) => void;
}
const page = (url: string, on = false): Page => ({
  url: `https://kb.test${url}`,
  visibilityState: on ? "visible" : "hidden",
  focused: on,
  focus: vi.fn(async () => undefined),
  postMessage: vi.fn(),
});

let pages: Page[];
let userAgent: string;
/** What was chosen in Settings; null: nothing. */
let says: string | null;
/** The windows that are apps on this device, as the page wrote them; null: none was ever. */
let apps: Record<string, { base: string; at: number }> | null;
const showNotification = vi.fn(async (_title: string, _options: Record<string, unknown>) => undefined);
const skipWaiting = vi.fn(async () => undefined);
const openWindow = vi.fn(async (_url: string) => undefined);

function start(): (type: string, event: Record<string, unknown>) => Promise<unknown> {
  const on = new Map<string, (e: Record<string, unknown>) => void>();
  const self = {
    addEventListener: (type: string, fn: (e: Record<string, unknown>) => void) => on.set(type, fn),
    navigator: { userAgent },
    clients: { matchAll: async () => pages, openWindow },
    caches: {
      match: async (url: string, { cacheName }: { cacheName: string }) =>
        apps !== null && url === APPS_URL && cacheName === APPS_CACHE ? new Response(JSON.stringify(apps)) :
        says !== null && url === NOTIFY_SAYS_URL && cacheName === NOTIFY_SAYS_CACHE ? new Response(says) : undefined,
    },
    registration: { showNotification },
    skipWaiting,
  };
  new Function("self", source)(self);
  return async (type, event) => {
    let done: unknown;
    on.get(type)!({ ...event, waitUntil: (p: unknown) => (done = p) });
    await done;
  };
}
const push = (message: unknown): Promise<unknown> => start()("push", { data: { json: () => message } });
const tap = (term: string | null, review = false, kind?: string): Promise<unknown> =>
  start()("notificationclick", { notification: { close: vi.fn(), data: { term, review, ...(kind ? { kind } : {}) } } });

beforeEach(() => {
  pages = [];
  userAgent = CHROME;
  says = null;
  apps = null;
  showNotification.mockClear();
  openWindow.mockClear();
});

it("a new version does not wait for the pages of kb to close", async () => {
  await start()("install", {});
  expect(skipWaiting).toHaveBeenCalledOnce();
});

describe("a push message", () => {
  it.each([
    ["asks", "Synthetic task needs you"],
    ["finished", "Synthetic task finished its turn"],
  ])("%s is one notification per terminal, by its name", async (kind, title) => {
    await push({ v: 1, kind, term: "t1", name: "Synthetic task", project: "demo" });
    expect(showNotification).toHaveBeenCalledTimes(1);
    expect(showNotification.mock.calls[0][0]).toBe(title);
    expect(showNotification.mock.calls[0][1]).toMatchObject({ body: "demo", tag: "kb-term-t1", data: { term: "t1", kind, at: expect.any(Number) } });
  });

  it("after a restart it says how many terminals can be reopened, also over a page in use", async () => {
    pages = [page("/search", true)];
    for (const count of [6, 1, undefined]) await push({ v: 1, kind: "restarted", count, name: "", project: "" });
    await push({ v: 1, kind: "restarted", count: 6, busy: 3, name: "", project: "" });
    expect(showNotification.mock.calls.map((c) => c[0])).toEqual([
      "6 terminals can be reopened after a restart or a log out",
      "1 terminal can be reopened after a restart or a log out",
      "Your terminals can be reopened after a restart or a log out",
      "6 terminals can be reopened after a restart or a log out, 3 had something running",
    ]);
  });

  it("memories that wait are a number, and a tap leads to the page that asks about them", async () => {
    for (const count of [3, 1, undefined]) await push({ v: 1, kind: "tocheck", count, name: "", project: "" });
    await push({ v: 1, kind: "quiet", finished: 0, asks: 0, reopen: 0, names: [], tocheck: true });
    await push({ v: 1, kind: "quiet", finished: 1, asks: 0, reopen: 0, names: ["A"], tocheck: true });
    expect(showNotification.mock.calls.map((c) => [c[0], c[1].data])).toEqual([
      ["3 memories wait for your answer", { term: null, review: false, memories: true }],
      ["1 memory waits for your answer", { term: null, review: false, memories: true }],
      ["Some memories wait for your answer", { term: null, review: false, memories: true }],
      ["While it was quiet: memories wait for your answer", { term: null, review: false, memories: true }],
      ["While it was quiet: 1 finished, memories wait for your answer", { term: null, review: true }],
    ]);
    const tapped = () => start()("notificationclick", { notification: { close: vi.fn(), data: { term: null, review: false, memories: true } } });
    pages = [page("/terminals")];
    await tapped();
    expect(openWindow.mock.calls).toEqual([["/memory"]]);
    expect(pages[0].postMessage).not.toHaveBeenCalled();
    pages = [page("/terminals"), page("/memory?sort=new")];
    await tapped();
    expect(pages[1].focus).toHaveBeenCalledOnce();
    expect(openWindow).toHaveBeenCalledOnce();
  });

  it("a timed launch that went wrong is said by its name, also over a page in use", async () => {
    pages = [page("/terminals", true)];
    await push({ v: 1, kind: "notstarted", name: "Morning", project: "" });
    await push({ v: 1, kind: "unsent", term: "t1", name: "Morning", project: "" });
    expect(showNotification.mock.calls.map((c) => c[0])).toEqual([
      "Morning did not start at its time",
      "Morning started, but its message was not sent",
    ]);
  });

  it("a session nobody saves, memory that runs out and a turn that failed are said by the terminal's name, also over a page in use", async () => {
    pages = [page("/terminals", true)];
    for (const kind of ["unsaved", "memory", "limit", "failed"]) await push({ v: 1, kind, term: "t1", name: "Synthetic task", project: "demo" });
    await push({ v: 1, kind: "merged", term: "t1", count: 7, name: "Synthetic task", project: "demo" });
    expect(showNotification.mock.calls.map((c) => c[0])).toEqual([
      "Synthetic task is not saved any more",
      "Memory is running out: the machine may stop Synthetic task",
      "Synthetic task stopped: a limit of the plan is reached",
      "Synthetic task stopped on an error",
      "Synthetic task merged #7",
    ]);
  });

  it("what an agent told is the text under the terminal's name, and keeps its place beside the end of the turn", async () => {
    const told = (text: string) => push({ v: 1, kind: "told", term: "t1", name: "Synthetic task", project: "demo", text });
    await told("It is live <b>now</b>");
    await told("The build is there");
    await push({ v: 1, kind: "finished", term: "t1", name: "Synthetic task", project: "demo" });
    const shown = showNotification.mock.calls.map((c) => [c[0], c[1].body, c[1].data]);
    expect(shown.slice(0, 2)).toEqual([
      ["Synthetic task", "It is live <b>now</b>", { term: "t1", review: false, home: { project: "demo" } }],
      ["Synthetic task", "The build is there", { term: "t1", review: false, home: { project: "demo" } }],
    ]);
    expect(new Set(showNotification.mock.calls.map((c) => c[1].tag)).size).toBe(3);
  });

  it("after the quiet hours it says how many, names up to three, and leads to the page that shows them", async () => {
    pages = [page("/search", true)];
    const quiet = (more: Record<string, unknown>) => push({ v: 1, kind: "quiet", finished: 0, asks: 0, reopen: 0, names: [], ...more });
    await quiet({ finished: 3, asks: 1, names: ["A", "B", "C"] });
    await quiet({ asks: 2, names: ["A", "B"] });
    await quiet({ finished: 1, names: ["A"], term: "t1" });
    await quiet({ reopen: 6 });
    await quiet({ finished: 1, names: ["A"], timer: true });
    await quiet({ finished: 1, unsaved: 1, names: ["A", "B"] });
    await quiet({ finished: 1, told: 2, names: ["A", "B", "C"] });
    await quiet({ told: 1, names: ["A"], term: "t1" });
    expect(showNotification.mock.calls.map((c) => [c[0], c[1].body, c[1].tag, c[1].data])).toEqual([
      ["While it was quiet: 3 finished, 1 asks you something", "A, B, C and 1 more", "kb-term-quiet", { term: null, review: true }],
      ["While it was quiet: 2 ask you something", "A, B", "kb-term-quiet", { term: null, review: true }],
      ["While it was quiet: 1 finished", "A", "kb-term-t1", { term: "t1", review: false }],
      ["While it was quiet: 6 terminals can be reopened after a restart or a log out", "", "kb-term-quiet", { term: null, review: false }],
      ["While it was quiet: 1 finished, a timed launch went wrong", "A", "kb-term-quiet", { term: null, review: true }],
      ["While it was quiet: 1 finished, 1 is not saved", "A, B", "kb-term-quiet", { term: null, review: true }],
      ["While it was quiet: 1 finished, 2 have something to tell you", "A, B, C", "kb-term-quiet", { term: null, review: true }],
      ["While it was quiet: 1 has something to tell you", "A", "kb-term-t1", { term: "t1", review: false }],
    ]);
  });

  it("says no more than was chosen in Settings", async () => {
    const about = { v: 1, term: "t1", name: "Synthetic task", project: "demo" };
    const all = async (): Promise<unknown[]> => {
      showNotification.mockClear();
      await push({ ...about, kind: "asks" });
      await push({ ...about, kind: "told", text: "It is live" });
      await push({ v: 1, kind: "quiet", finished: 2, asks: 0, reopen: 0, names: ["A", "B"] });
      return showNotification.mock.calls.map((c) => [c[0], c[1].body]);
    };
    says = "someone";
    expect(await all()).toEqual([
      ["A terminal needs you", ""],
      ["A terminal told you something", ""],
      ["While it was quiet: 2 finished", ""],
    ]);
    // Two lines of one terminal still stand beside each other.
    expect(showNotification.mock.calls[1][1].tag).toBe("kb-told-t1-It is live");
    says = "project";
    expect(await all()).toEqual([
      ["A terminal in demo needs you", ""],
      ["A terminal in demo told you something", ""],
      ["While it was quiet: 2 finished", ""],
    ]);
  });

  it("a page in use says it itself, except where a browser wants every message shown", async () => {
    pages = [page("/terminals", true)];
    const asks = { v: 1, kind: "asks", term: "t1", name: "n", project: "p" };
    await push(asks);
    await push({ ...asks, kind: "told", text: "It is live" });
    expect(showNotification).not.toHaveBeenCalled();
    userAgent = SAFARI;
    await push(asks);
    expect(showNotification).toHaveBeenCalledTimes(1);
  });

  it("a page in the background does not, and a test always shows", async () => {
    pages = [page("/terminals")];
    await push({ v: 1, kind: "asks", term: "t1", name: "n", project: "p" });
    pages = [page("/settings", true)];
    await push({ v: 1, kind: "test", name: "", project: "" });
    expect(showNotification.mock.calls.map((c) => c[0])).toEqual(["n needs you", "This device gets messages from kb"]);
  });

  it("one it cannot read still shows something", async () => {
    await push({ v: 2, kind: "asks" });
    await start()("push", {
      data: {
        json: () => {
          throw new Error("no json");
        },
      },
    });
    await start()("push", { data: null });
    expect(showNotification.mock.calls.map((c) => c[0])).toEqual(new Array(3).fill("Something in kb needs you"));
  });
});

describe("a tap", () => {
  it("opens the terminal when no page is open", async () => {
    pages = [page("/search")];
    await tap("t1");
    await tap(null);
    await tap(null, true);
    expect(openWindow.mock.calls.map((c) => c[0])).toEqual(["/terminals/t1", "/terminals", "/terminals/_review"]);
  });

  it("on what the quiet hours brought asks an open terminals page to go to To review", async () => {
    pages = [page("/terminals")];
    await tap(null, true);
    expect(pages[0].postMessage).toHaveBeenCalledWith({ type: "kb-open-terminal", term: null, review: true });
  });

  it("on a question tells the page that it was one, so that it can look whether it still is", async () => {
    pages = [page("/terminals")];
    await tap("t1", false, "asks");
    expect(pages[0].postMessage).toHaveBeenCalledWith({ type: "kb-open-terminal", term: "t1", kind: "asks" });
    await tap("t1", false, "finished");
    expect(pages[0].postMessage).toHaveBeenLastCalledWith({ type: "kb-open-terminal", term: "t1" });
  });

  it("goes to the page that shows it, else asks an open terminals page to go there", async () => {
    pages = [page("/terminals/t2"), page("/terminals/t1")];
    await tap("t1");
    expect(pages[1].focus).toHaveBeenCalled();
    expect(pages[1].postMessage).not.toHaveBeenCalled();
    await tap("t3");
    expect(pages[0].postMessage).toHaveBeenCalledWith({ type: "kb-open-terminal", term: "t3" });
    expect(pages[0].focus).toHaveBeenCalled();
    expect(openWindow).not.toHaveBeenCalled();
    // One of two side by side: the page makes it the active one.
    pages = [page("/terminals/t2"), page("/terminals/t1?beside=t4")];
    await tap("t4");
    expect(pages[1].postMessage).toHaveBeenCalledWith({ type: "kb-open-terminal", term: "t4" });
    expect(pages[1].focus).toHaveBeenCalled();
    expect(pages[0].focus).not.toHaveBeenCalled();
  });

  describe("with windows of a project or a group", () => {
    /** One that answers whose the terminal is, as PushHost does. */
    const answering = (url: string, said: unknown): Page => ({
      ...page(url),
      postMessage: vi.fn((m: unknown, ports?: MessagePort[]) => {
        if ((m as { type: string }).type === "kb-yours?") ports![0].postMessage(said);
      }),
    });
    const sent = (p: Page): unknown[] => vi.mocked(p.postMessage).mock.calls.map((c) => c[0]).filter((m) => (m as { type: string }).type !== "kb-yours?");
    const url = "/terminals/t1?group=g_0123456789ab";

    it("goes to the one of its group, else of its project, else to one of everything", async () => {
      const other = answering("/terminals/t2?project=beta", { fits: 0, url });
      const all = answering("/terminals/t3", { fits: 3, url });
      const project = answering("/terminals?project=alpha", { fits: 2, url });
      const group = answering("/terminals/t4?group=g_0123456789ab", { fits: 1, url });
      for (const [open, right] of [
        [[other, all, project, group], group],
        [[other, all, project], project],
        [[other, all], all],
      ] as const) {
        pages = [...open];
        await tap("t1");
        expect(sent(right)).toEqual([{ type: "kb-open-terminal", term: "t1" }]);
        expect(right.focus).toHaveBeenCalledOnce();
      }
      expect(sent(other)).toEqual([]);
      expect(openWindow).not.toHaveBeenCalled();
    });

    it("knows the pages of a group that is an app of its own", async () => {
      const app = answering("/w/g/g_0123456789ab/terminals/t4", { fits: 1, url });
      pages = [answering("/terminals/t3", { fits: 3, url }), app];
      await tap("t1");
      expect(sent(app)).toEqual([{ type: "kb-open-terminal", term: "t1" }]);
      expect(app.focus).toHaveBeenCalledOnce();
      await tap("t4");
      expect(sent(app)).toHaveLength(1);
      expect(app.focus).toHaveBeenCalledTimes(2);
      // A document open in it is no page of the terminals.
      pages = [page("/w/g/g_0123456789ab/a/notes/x.html")];
      await tap("t1");
      expect(openWindow.mock.calls).toEqual([["/terminals/t1"]]);
    });

    it("opens a new one when all of them are about something else", async () => {
      pages = [answering("/terminals/t2?project=beta", { fits: 0, url })];
      await tap("t1");
      expect(openWindow.mock.calls).toEqual([[url]]);
      expect(sent(pages[0])).toEqual([]);
      expect(pages[0].focus).not.toHaveBeenCalled();
    });

    it("goes to the first one when none knows the terminal, answers in time, or names an address of it", async () => {
      for (const said of [null, { fits: 0, url: "https://elsewhere.test/" }, { fits: 0, url: "/terminals/t9?project=beta" }]) {
        pages = [answering("/terminals/t2?project=beta", said), page("/terminals")];
        await tap("t1");
        expect(sent(pages[0])).toEqual([{ type: "kb-open-terminal", term: "t1" }]);
      }
      expect(openWindow).not.toHaveBeenCalled();
    });
  });

  describe("with a group or a project as an app on the phone", () => {
    const G = "g_0123456789ab";
    const base = `/w/g/${G}/`;
    const tapOf = (home: unknown, term: string | null = "t1") => start()("notificationclick", { notification: { close: vi.fn(), data: { term, review: false, home } } });
    beforeEach(() => {
      apps = { [`group:${G}`]: { base, at: Date.now() }, "project:my site": { base: "/w/p/my%20site/", at: Date.now() } };
    });

    it("opens in the app of its group, else of its project, else as before", async () => {
      await tapOf({ group: G, project: "my site" });
      await tapOf({ group: "g_ffffffffffff", project: "my site" });
      await tapOf({ project: "other" });
      await tapOf({ group: G }, null);
      expect(openWindow.mock.calls.map((c) => c[0])).toEqual([`${base}terminals/t1`, "/w/p/my%20site/terminals/t1", "/terminals/t1", "/terminals"]);
    });

    it("goes to a page of the app that is open, not to a tab of the browser", async () => {
      const tab = page("/terminals/t1");
      const app = page(`${base}terminals/t2`);
      pages = [tab, app];
      await tapOf({ group: G });
      expect(app.postMessage).toHaveBeenCalledWith({ type: "kb-open-terminal", term: "t1" });
      expect(app.focus).toHaveBeenCalledOnce();
      pages = [tab];
      await tapOf({ group: G });
      expect(tab.focus).not.toHaveBeenCalled();
      expect(openWindow.mock.calls).toEqual([[`${base}terminals/t1`]]);
    });

    it("changes nothing in Firefox, on a computer, for an app nobody opened for two months, and for an address that is none of an app", async () => {
      for (const agent of ["Mozilla/5.0 (Android 15; Mobile; rv:150.0) Gecko/150.0 Firefox/150.0", "Mozilla/5.0 (X11; Linux x86_64) Chrome/150.0 Safari/537.36"]) {
        userAgent = agent;
        await tapOf({ group: G });
      }
      userAgent = CHROME;
      apps = { [`group:${G}`]: { base, at: Date.now() - 61 * 24 * 60 * 60 * 1000 } };
      await tapOf({ group: G });
      apps = { [`group:${G}`]: { base: "https://elsewhere.test/", at: Date.now() } };
      await tapOf({ group: G });
      expect(openWindow.mock.calls).toEqual([["/terminals/t1"], ["/terminals/t1"], ["/terminals/t1"], ["/terminals/t1"]]);
    });

    it("the message says whose it is, also when Settings leaves the project out of the text", async () => {
      says = "someone";
      await push({ v: 1, kind: "asks", term: "t1", name: "Task", project: "my site", group: G });
      expect(showNotification.mock.calls[0]).toEqual(["A terminal needs you", expect.objectContaining({ body: "", data: expect.objectContaining({ home: { group: G, project: "my site" } }) })]);
    });
  });
});
