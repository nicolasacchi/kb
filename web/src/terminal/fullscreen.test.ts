import { describe, expect, it, vi } from "vitest";
import { FS_OFF, createFullscreen, nativeUsable, phoneFullscreenAvailable, type FsDoc, type FsRoot, type FsState } from "./fullscreen";

type Listener = () => void;

function rig(opts: { lock?: boolean; request?: "ok" | "reject" | "none" | "held"; enabled?: boolean } = {}) {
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
  const ctl = createFullscreen({ root, doc: doc as FsDoc, nav, onChange: (s) => states.push(s) });
  const now = (): FsState => states.at(-1) ?? FS_OFF;
  return { root, doc, ctl, lock, unlock, states, now, show, grant: () => grant() };
}
const tick = async (): Promise<void> => {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
};

describe("the browser's own full screen (Keyboard Lock present)", () => {
  it("covers before the browser is asked, asks it for the root, and holds Escape once it is granted", async () => {
    const r = rig({ request: "held" });
    const done = r.ctl.enter(false);
    expect(r.now()).toEqual({ on: true, native: false, entering: true });
    expect(r.root.requestFullscreen).toHaveBeenCalledWith({ navigationUI: "hide" });
    expect(r.lock).not.toHaveBeenCalled();
    r.grant();
    await done;
    expect(r.now()).toEqual({ on: true, native: true, entering: false });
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
    expect(r.now()).toEqual({ on: true, native: false, entering: false });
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
    expect(r.now()).toEqual({ on: true, native: false, entering: false });
    expect(r.lock).not.toHaveBeenCalled();
    await r.ctl.exit();
    expect(r.now()).toEqual(FS_OFF);
    expect(r.doc.exitFullscreen).not.toHaveBeenCalled();
  });
});

describe("the phone", () => {
  it("is the browser's own with no hold on Escape, and needs no Keyboard Lock", async () => {
    const r = rig({ lock: true });
    await r.ctl.enter(true);
    expect(r.now()).toEqual({ on: true, native: true, entering: false });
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

it("nativeUsable: only where Escape can be locked and the page may be shown full screen", () => {
  const root: FsRoot = { requestFullscreen: async () => {} };
  const nav = { keyboard: { lock: async () => {} } };
  expect(nativeUsable(nav, {}, root)).toBe(true);
  expect(nativeUsable({}, {}, root)).toBe(false);
  expect(nativeUsable(undefined, {}, root)).toBe(false);
  expect(nativeUsable(nav, { fullscreenEnabled: false }, root)).toBe(false);
  expect(nativeUsable(nav, {}, {})).toBe(false);
});
