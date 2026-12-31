// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeLocks, installLocks, settle } from "./pageLocksKit";
import { ASK_MS, PAGE_LOCK, __resetPages, isHere, readPages, sayPage, speaker, speaks, type KbPage } from "./windows";

const page = (id: string, p: Partial<KbPage> = {}): KbPage => ({ id, here: false, hub: false, terms: [], ...p });
const AWAY = { here: false, hub: true, terms: ["t1"] };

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
    expect(speaker([page("a", { hub: true, terms: ["t1"] }), page("b", { here: true })], "t1")).toBeNull();
  });
  it("is the page that shows the terminal, else a terminal page, else any; of equal ones the first opened", () => {
    const doc = page("a");
    const hub = page("b", { hub: true, terms: ["t2"] });
    const shows = page("d", { hub: true, terms: ["t1", "t3"] });
    const later = page("e", { hub: true, terms: ["t1"] });
    expect(speaker([doc, hub, later, shows], "t1")).toBe("d");
    expect(speaker([later, doc, shows, hub], "t9")).toBe("b");
    expect(speaker([later, doc, shows, hub], null)).toBe("b");
    expect(speaker([page("z"), doc], "t1")).toBe("a");
    expect(speaker([], "t1")).toBeNull();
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
    expect(await speaks("t1")).toBe(true);
    const close = locks.open({ id: "0", hub: true, terms: ["t2"] });
    expect(await speaks("t1")).toBe(true);
    expect(await speaks("t2")).toBe(false);
    close();
    expect(await speaks("t2")).toBe(true);
    locks.open({ id: "z", here: true });
    expect(await speaks("t1")).toBe(false);
  });

  it("speaks when the focus left and it has not told the others yet", async () => {
    sayPage({ ...AWAY, here: true });
    expect(await speaks("t1")).toBe(true);
  });

  it("does not speak when the operator came to it while it asked", async () => {
    sayPage(AWAY);
    const asked = speaks("t1");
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
      const asked = speaks("t1");
      await vi.advanceTimersByTimeAsync(ASK_MS);
      expect(await asked).toBe(h);
    }
  });

  it("without Web Locks a page is here as long as it is visible", async () => {
    uninstall();
    sayPage(AWAY);
    expect(isHere()).toBe(true);
    expect(await speaks("t1")).toBe(false);
    hidden = true;
    expect(isHere()).toBe(false);
    expect(await speaks("t1")).toBe(true);
  });
});
