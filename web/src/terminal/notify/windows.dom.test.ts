// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeLocks, installLocks, settle } from "./pageLocksKit";
import type { NoticeAbout } from "./places";
import { ASK_MS, PAGE_LOCK, __resetPages, isHere, readPages, sayPage, speaker, toaster, voice, type KbPage } from "./windows";

const page = (id: string, p: Partial<KbPage> = {}): KbPage => ({ id, here: false, hub: false, terms: [], scope: "", covers: true, seen: false, ...p });
const AWAY = { here: false, hub: true, terms: ["t1"], scope: "", covers: true, seen: true };
const G = "g_0123456789ab";
const about = (term: string, project = "alpha", group: string | null = null): NoticeAbout => ({ term, project, group });
/** A window of one project or group, whose column says who waits elsewhere. */
const of = (id: string, scope: string, p: Partial<KbPage> = {}): KbPage => page(id, { hub: true, scope, covers: false, ...p });
const system = async (term: string): Promise<boolean> => (await voice()).system(about(term));
const toast = async (term: string): Promise<boolean> => (await voice()).toast(about(term));

let locks: FakeLocks;
let uninstall: () => void;
let hidden: boolean;
beforeEach(() => {
  locks = new FakeLocks();
  uninstall = installLocks(locks);
  hidden = false;
  Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
});
afterEach(() => {
  __resetPages();
  uninstall();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("speaker", () => {
  it("is nobody while the operator is at one of the pages", () => {
    expect(speaker([page("a", { hub: true, terms: ["t1"] }), page("b", { here: true })], about("t1"))).toBeNull();
  });
  it("is the page that shows the terminal, else a terminal page, else any; of equal ones the first opened", () => {
    const doc = page("a");
    const hub = page("b", { hub: true, terms: ["t2"] });
    const shows = page("d", { hub: true, terms: ["t1", "t3"] });
    const later = page("e", { hub: true, terms: ["t1"] });
    expect(speaker([doc, hub, later, shows], about("t1"))).toBe("d");
    expect(speaker([later, doc, shows, hub], about("t9"))).toBe("b");
    expect(speaker([later, doc, shows, hub], null)).toBe("b");
    expect(speaker([page("z"), doc], about("t1"))).toBe("a");
    expect(speaker([], about("t1"))).toBeNull();
  });
});

describe("windows of a project or a group", () => {
  const [mine, group, project, all, doc] = [
    of("z5", "project:beta"),
    of("z4", `group:${G}`),
    of("z3", "project:alpha"),
    page("z2", { hub: true }),
    page("z1"),
  ];
  const t = about("t1", "alpha", G);

  it("the one that shows it raises the notification, then its group's, its project's, one of everything, any other", () => {
    const order: KbPage[] = [of("z9", "project:beta", { terms: ["t1"] }), group, project, all, mine, doc];
    for (let i = 0; i < order.length; i += 1) expect(speaker([...order.slice(i)].reverse(), t)).toBe(order[i].id);
    expect(speaker([project, all], about("t2", "beta"))).toBe("z2");
  });

  it("the toast is in the window it belongs to, also while he is in another one that says who waits elsewhere", () => {
    const here = { ...mine, here: true };
    expect(toaster([here, doc, all, project, group], t)).toBe("z4");
    expect(toaster([here, doc, all, project], t)).toBe("z3");
    expect(toaster([here, all], t)).toBe("z2");
    expect(toaster([here, of("a", "project:gamma")], t)).toBe("z5");
    // A document in another tab is no window of terminals: a toast there would be seen by nobody.
    expect(toaster([here, doc], t)).toBe("z5");
    expect(toaster([here, { ...doc, seen: true }], t)).toBe("z5");
  });

  it("the toast is where he is when nothing else there would say it, or when it is that window's own", () => {
    for (const where of [{ ...doc, here: true }, { ...all, here: true }, { ...mine, here: true, covers: true }, { ...project, here: true }, { ...mine, here: true, terms: ["t1"] }]) {
      expect(toaster([group, where], t)).toBe(where.id);
    }
    expect(toaster([all, { ...mine, here: true }], null)).toBe("z5");
  });

  it("with nobody at any page the toast is in one that he may see", () => {
    expect(toaster([page("a", { hub: true }), page("b", { seen: true })], t)).toBe("b");
    expect(toaster([page("a"), page("b", { hub: true })], t)).toBe("b");
    expect(toaster([], t)).toBeNull();
  });
});

describe("readPages", () => {
  it("takes what a page said last, and leaves out what is no page", () => {
    const name = (p: object): string => PAGE_LOCK + JSON.stringify(p);
    expect(
      readPages([
        name({ id: "a", turn: 2, here: true, hub: true, terms: ["t1"] }),
        name({ id: "a", turn: 1, here: false, hub: true, terms: [] }),
        undefined,
        "another-lock",
        `${PAGE_LOCK}{`,
        name({ id: "b" }),
      ]),
    ).toEqual([page("a", { here: true, hub: true, terms: ["t1"] })]);
    expect(readPages([name({ id: "a", turn: 1, terms: [], scope: "project:x", covers: false, seen: true })])).toEqual([page("a", { scope: "project:x", covers: false, seen: true })]);
  });
});

describe("a page and the others", () => {
  it("is here only with the focus, also where the page counts as visible", () => {
    expect(isHere()).toBe(false);
    vi.mocked(document.hasFocus).mockReturnValue(true);
    expect(isHere()).toBe(true);
    hidden = true;
    expect(isHere()).toBe(false);
  });

  it("is in the list as it is now, once, and gone when it goes", async () => {
    sayPage(AWAY);
    sayPage({ ...AWAY, terms: ["t2"] });
    await settle();
    expect(locks.pages()).toEqual([expect.objectContaining({ hub: true, terms: ["t2"] })]);
    sayPage({ ...AWAY, here: true });
    await settle();
    expect(locks.pages()).toEqual([expect.objectContaining({ here: true, terms: ["t1"] })]);
    sayPage(null);
    await settle();
    expect(locks.held).toEqual([]);
  });

  it("speaks when nobody is at any page and it is the one", async () => {
    sayPage(AWAY);
    expect(await system("t1")).toBe(true);
    const close = locks.open({ id: "0", hub: true, terms: ["t2"] });
    expect(await system("t1")).toBe(true);
    expect(await system("t2")).toBe(false);
    close();
    expect(await system("t2")).toBe(true);
    locks.open({ id: "z", here: true });
    expect(await system("t1")).toBe(false);
  });

  it("speaks when the focus left and it has not told the others yet", async () => {
    sayPage({ ...AWAY, here: true });
    expect(await system("t1")).toBe(true);
  });

  it("does not speak when the operator came to it while it asked", async () => {
    sayPage(AWAY);
    const asked = system("t1");
    vi.mocked(document.hasFocus).mockReturnValue(true);
    expect(await asked).toBe(false);
  });

  it("goes by its own visibility when the browser does not say", async () => {
    sayPage(AWAY);
    await settle();
    locks.silent = true;
    vi.useFakeTimers();
    for (const h of [false, true]) {
      hidden = h;
      const asked = system("t1");
      await vi.advanceTimersByTimeAsync(ASK_MS);
      expect(await asked).toBe(h);
    }
    const asked = toast("t9");
    await vi.advanceTimersByTimeAsync(ASK_MS);
    expect(await asked).toBe(true);
  });

  it("one page shows the toast", async () => {
    sayPage(AWAY);
    expect(await toast("t2")).toBe(true);
    locks.open({ id: "zz", hub: true, scope: "project:alpha", covers: false });
    expect(await toast("t2")).toBe(false);
    vi.mocked(document.hasFocus).mockReturnValue(true);
    expect(await toast("t2")).toBe(true);
  });

  it("without Web Locks a page is here as long as it is visible", async () => {
    uninstall();
    sayPage(AWAY);
    expect(isHere()).toBe(true);
    expect(await system("t1")).toBe(false);
    expect(await toast("t1")).toBe(true);
    hidden = true;
    expect(isHere()).toBe(false);
    expect(await system("t1")).toBe(true);
  });
});
