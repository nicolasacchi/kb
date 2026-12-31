import { describe, expect, it, vi } from "vitest";
import {
  FS_OFF,
  createFullscreen,
  nativeHold,
  phoneFullscreenAvailable,
  readsKeyboardLock,
  type FsDoc,
  type FsRequest,
  type FsRoot,
  type FsState,
} from "./fullscreen";

type Listener = () => void;

/** An element that is always refused. `knows`: the browser reads the `keyboardLock` option, as Firefox 151 does. */
function prober(knows: boolean, refuse: "reject" | "throw" = "reject") {
  const requestFullscreen = vi.fn((o?: FsRequest): Promise<void> => {
    void o?.navigationUI;
    if (knows) void o?.keyboardLock;
    if (refuse === "throw") throw new TypeError("denied");
    return Promise.reject(new TypeError("denied"));
  });
  return { requestFullscreen };
}

function rig(opts: { lock?: boolean; option?: boolean; request?: "ok" | "reject" | "none" | "held"; enabled?: boolean } = {}) {
  const root = {} as FsRoot & { requestFullscreen?: ReturnType<typeof vi.fn> };
  const listeners = new Set<Listener>();
  const fire = (): void => listeners.forEach((cb) => cb());
  /** What the browser shows full screen, said as it says it. */
  const show = (el: unknown): void => {
    doc.fullscreenElement = el;
    fire();
  };
  const doc = {
    fullscreenElement: null as unknown,
    fullscreenEnabled: opts.enabled,
    exitFullscreen: vi.fn(async () => show(null)),
    addEventListener: (_t: string, cb: Listener) => void listeners.add(cb),
  };
  /** Lets a held request go. */
  let grant = (): void => undefined;
  if (opts.request !== "none") {
    root.requestFullscreen = vi.fn(async () => {
      if (opts.request === "reject") throw new Error("denied");
      if (opts.request === "held") await new Promise<void>((r) => (grant = r));
      show(root);
    });
  }
  const lock = vi.fn(async () => {});
  const unlock = vi.fn();
  const nav = opts.lock === false ? {} : { keyboard: { lock, unlock } };
  const states: FsState[] = [];
  const probe = prober(opts.option === true);
  const ctl = createFullscreen({ root, doc: doc as FsDoc, nav, probe, onChange: (s) => states.push(s) });
  const now = (): FsState => states.at(-1) ?? FS_OFF;
  return { root, doc, ctl, probe, lock, unlock, states, now, show, grant: () => grant() };
}
const tick = async (): Promise<void> => {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
};

describe("the browser's own full screen (Keyboard Lock present)", () => {
  it("covers before the browser is asked, asks it for the root, and holds Escape once it is granted", async () => {
    const r = rig({ request: "held" });
    const done = r.ctl.enter(false);
    expect(r.now()).toEqual({ on: true, whole: false, native: false, entering: true });
    expect(r.root.requestFullscreen).toHaveBeenCalledWith({ navigationUI: "hide" });
    expect(r.lock).not.toHaveBeenCalled();
    r.grant();
    await done;
    expect(r.now()).toEqual({ on: true, whole: false, native: true, entering: false });
    expect(r.lock).toHaveBeenCalledTimes(1);
    expect(r.lock).toHaveBeenCalledWith(["Escape"]);
    await r.ctl.exit();
    expect(r.doc.exitFullscreen).toHaveBeenCalledTimes(1);
    expect(r.unlock).toHaveBeenCalledTimes(1);
    expect(r.now()).toEqual(FS_OFF);
  });

  it("ends, the cover too, when the browser says nothing is full screen any more (Esc held)", async () => {
    const r = rig();
    await r.ctl.enter(false);
    r.show(null);
    expect(r.now()).toEqual(FS_OFF);
    expect(r.unlock).toHaveBeenCalledTimes(1);
  });

  it("a second press while the browser has not answered asks nothing again; the next one after that leaves", async () => {
    const r = rig({ request: "held" });
    r.ctl.toggle(false);
    r.ctl.toggle(false);
    expect(r.root.requestFullscreen).toHaveBeenCalledTimes(1);
    r.grant();
    await tick();
    expect(r.now().native).toBe(true);
    r.ctl.toggle(false);
    await tick();
    expect(r.now()).toEqual(FS_OFF);
  });

  it("left before the browser answered: what it still grants is given back, and full screen stays off", async () => {
    const r = rig({ request: "held" });
    const done = r.ctl.enter(false);
    await r.ctl.exit();
    expect(r.now().on).toBe(false);
    r.grant();
    await done;
    await tick();
    expect(r.doc.exitFullscreen).toHaveBeenCalled();
    expect(r.doc.fullscreenElement).toBeNull();
    expect(r.now()).toEqual(FS_OFF);
    expect(r.states.some((s) => s.native)).toBe(false);
  });

  it("another element's full screen, begun or ended, is not ours", async () => {
    const r = rig({ lock: false });
    r.show({});
    expect(r.states).toEqual([]);
    await r.ctl.enter(false);
    r.show({});
    r.show(null);
    expect(r.now()).toEqual({ on: true, whole: false, native: false, entering: false });
  });
});

describe("the browser's own full screen (the keyboardLock option, no Keyboard Lock)", () => {
  it("asks for the hold on Escape with the request itself, and ends when Escape was held", async () => {
    const r = rig({ lock: false, option: true });
    await r.ctl.enter(false);
    expect(r.root.requestFullscreen).toHaveBeenCalledTimes(1);
    expect(r.root.requestFullscreen).toHaveBeenCalledWith({ navigationUI: "hide", keyboardLock: "browser" });
    expect(r.now()).toEqual({ on: true, whole: false, native: true, entering: false });
    r.show(null);
    expect(r.now()).toEqual(FS_OFF);
  });

  it("refused: the cover stays", async () => {
    const r = rig({ lock: false, option: true, request: "reject" });
    await r.ctl.enter(false);
    expect(r.now()).toEqual({ on: true, whole: false, native: false, entering: false });
  });

  it("is not looked for where Keyboard Lock exists, nor on the phone, which holds nothing", async () => {
    const both = rig({ option: true });
    await both.ctl.enter(false);
    expect(both.root.requestFullscreen).toHaveBeenCalledWith({ navigationUI: "hide" });
    expect(both.lock).toHaveBeenCalledTimes(1);
    const phone = rig({ lock: false, option: true });
    await phone.ctl.enter(true);
    expect(phone.root.requestFullscreen).toHaveBeenCalledWith({ navigationUI: "hide" });
    for (const r of [both, phone]) expect(r.probe.requestFullscreen).not.toHaveBeenCalled();
  });
});

describe("the cover alone", () => {
  it.each([
    ["Escape cannot be held", { lock: false }],
    ["the page may not ask", { enabled: false }],
    ["the browser refuses", { request: "reject" }],
    ["the browser has no full screen", { request: "none" }],
  ] as const)("%s", async (_why, opts) => {
    const r = rig(opts);
    await r.ctl.enter(false);
    expect(r.now()).toEqual({ on: true, whole: false, native: false, entering: false });
    expect(r.lock).not.toHaveBeenCalled();
    if ("lock" in opts) expect(r.root.requestFullscreen).not.toHaveBeenCalled();
    await r.ctl.exit();
    expect(r.now()).toEqual(FS_OFF);
    expect(r.doc.exitFullscreen).not.toHaveBeenCalled();
  });
});

describe("the whole page", () => {
  const WHOLE = { on: false, whole: true, native: true, entering: false };
  const BOTH = { on: true, whole: true, native: true, entering: false };

  it("is the browser's own with nothing over it, Escape held, and the same press ends it", async () => {
    for (const opts of [{}, { lock: false, option: true }]) {
      const r = rig(opts);
      expect(r.ctl.canWhole()).toBe(true);
      r.ctl.toggleWhole();
      expect(r.states[0]).toEqual({ on: false, whole: false, native: false, entering: true });
      await tick();
      expect(r.now()).toEqual(WHOLE);
      expect(r.states.some((s) => s.on)).toBe(false);
      expect(r.root.requestFullscreen).toHaveBeenCalledWith("lock" in opts ? { navigationUI: "hide", keyboardLock: "browser" } : { navigationUI: "hide" });
      expect(r.lock).toHaveBeenCalledTimes("lock" in opts ? 0 : 1);
      r.ctl.toggleWhole();
      await tick();
      expect(r.now()).toEqual(FS_OFF);
    }
  });

  it("the terminal comes over it and gives it back, and the browser is asked once", async () => {
    const r = rig();
    r.ctl.toggleWhole();
    await tick();
    r.ctl.toggle(false);
    expect(r.now()).toEqual(BOTH);
    r.ctl.toggle(false);
    expect(r.now()).toEqual(WHOLE);
    r.ctl.toggle(false);
    await r.ctl.exit();
    expect(r.now()).toEqual(WHOLE);
    expect(r.root.requestFullscreen).toHaveBeenCalledTimes(1);
    expect(r.doc.exitFullscreen).not.toHaveBeenCalled();
  });

  it("from the terminal's full screen it takes the cover off and stays; from a cover alone it asks the browser", async () => {
    const r = rig();
    await r.ctl.enter(false);
    r.ctl.toggleWhole();
    expect(r.now()).toEqual(WHOLE);
    expect(r.root.requestFullscreen).toHaveBeenCalledTimes(1);
    const over = rig();
    over.root.requestFullscreen!.mockRejectedValueOnce(new Error("denied"));
    await over.ctl.enter(false);
    expect(over.now()).toEqual({ on: true, whole: false, native: false, entering: false });
    over.ctl.toggleWhole();
    await tick();
    expect(over.now()).toEqual(WHOLE);
  });

  it("the browser's own exit ends both, and so does `end`; the terminal's next full screen is its own again", async () => {
    const r = rig();
    for (const leave of [() => r.show(null), () => void r.ctl.end()]) {
      r.ctl.toggleWhole();
      await tick();
      r.ctl.toggle(false);
      expect(r.now()).toEqual(BOTH);
      leave();
      await tick();
      expect(r.now()).toEqual(FS_OFF);
    }
    await r.ctl.enter(false);
    expect(r.now()).toEqual({ on: true, whole: false, native: true, entering: false });
    await r.ctl.exit();
    expect(r.now()).toEqual(FS_OFF);
  });

  it("refused, or ended before the browser answered: nothing is full screen, and nothing ever was", async () => {
    const no = rig({ request: "reject" });
    no.ctl.toggleWhole();
    await tick();
    expect(no.now()).toEqual(FS_OFF);
    const late = rig({ request: "held" });
    late.ctl.toggleWhole();
    await late.ctl.end();
    late.grant();
    await tick();
    expect(late.doc.fullscreenElement).toBeNull();
    expect(late.now()).toEqual(FS_OFF);
    for (const r of [no, late]) expect(r.states.some((s) => s.on || s.whole || s.native)).toBe(false);
  });

  it("where Escape cannot be held there is none: the browser is not asked", async () => {
    for (const opts of [{ lock: false }, { enabled: false }, { request: "none" }] as const) {
      const r = rig(opts);
      expect(r.ctl.canWhole()).toBe(false);
      r.ctl.toggleWhole();
      await tick();
      expect(r.states).toEqual([]);
      if (r.root.requestFullscreen) expect(r.root.requestFullscreen).not.toHaveBeenCalled();
    }
  });

  it("a window that became a phone's has one full screen: its button ends it", async () => {
    const r = rig();
    r.ctl.toggleWhole();
    await tick();
    r.ctl.toggle(true);
    await tick();
    expect(r.now()).toEqual(FS_OFF);
  });
});

describe("the phone", () => {
  it("is the browser's own with no hold on Escape, and needs no Keyboard Lock", async () => {
    const r = rig({ lock: true });
    await r.ctl.enter(true);
    expect(r.now()).toEqual({ on: true, whole: false, native: true, entering: false });
    expect(r.lock).not.toHaveBeenCalled();
    const none = rig({ lock: false });
    await none.ctl.enter(true);
    expect(none.now().native).toBe(true);
  });

  it("a refusal is nothing at all: it was never on", async () => {
    const r = rig({ request: "reject" });
    await r.ctl.enter(true);
    expect(r.now()).toEqual(FS_OFF);
    expect(r.states.some((s) => s.on)).toBe(false);
  });

  it("the button is offered only where the page can be shown full screen", () => {
    const has = { requestFullscreen: async () => {} };
    expect(phoneFullscreenAvailable({ fullscreenEnabled: true, documentElement: has })).toBe(true);
    expect(phoneFullscreenAvailable({ fullscreenEnabled: true, documentElement: {} })).toBe(false);
    expect(phoneFullscreenAvailable({ fullscreenEnabled: false, documentElement: has })).toBe(false);
    expect(phoneFullscreenAvailable({ documentElement: has })).toBe(false);
  });
});

it("nativeHold: only where Escape can be held and the page may be shown full screen", () => {
  const root: FsRoot = { requestFullscreen: async () => {} };
  const nav = { keyboard: { lock: async () => {} } };
  expect(nativeHold(nav, {}, root)).toBe("api");
  expect(nativeHold(nav, {}, root, prober(true))).toBe("api");
  expect(nativeHold({}, {}, root, prober(true))).toBe("option");
  expect(nativeHold({}, {}, root, prober(false))).toBeNull();
  expect(nativeHold({}, {}, root)).toBeNull();
  expect(nativeHold(undefined, {}, root)).toBeNull();
  for (const p of [undefined, prober(true)]) {
    expect(nativeHold(nav, { fullscreenEnabled: false }, root, p)).toBeNull();
    expect(nativeHold(nav, {}, {}, p)).toBeNull();
  }
});

it("readsKeyboardLock: a browser that knows the option reads it, whichever way it refuses", () => {
  expect(readsKeyboardLock(prober(true))).toBe(true);
  expect(readsKeyboardLock(prober(true, "throw"))).toBe(true);
  expect(readsKeyboardLock(prober(false))).toBe(false);
  expect(readsKeyboardLock(prober(false, "throw"))).toBe(false);
  expect(readsKeyboardLock({})).toBe(false);
  expect(readsKeyboardLock(undefined)).toBe(false);
});
