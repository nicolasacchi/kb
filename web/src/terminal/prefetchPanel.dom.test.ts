// @vitest-environment jsdom
// What is made ready before a terminal is opened from another page: its page's code and its panel's, each once,
// and held so that `React.lazy` has them on the spot.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { OPEN_AS_KEY } from "./openAs";
import type { HeldCode } from "./termCode";

let loads: string[];
let broken: boolean;

const chunk = (name: string) => (): Promise<{ name: string }> => {
  loads.push(name);
  return broken ? Promise.reject(new Error("offline")) : Promise.resolve({ name });
};

/** A page load: the modules anew, with chunks that say when they are asked for. */
async function pageLoad(): Promise<{ prefetch: () => void; route: HeldCode<unknown>; panel: HeldCode<unknown> }> {
  vi.resetModules();
  vi.doMock("./termCode", async () => {
    const { heldCode } = await vi.importActual<typeof import("./termCode")>("./termCode");
    return { heldCode, termPageCode: heldCode(chunk("route")), termPanelCode: heldCode(chunk("panel")) };
  });
  vi.doMock("./convfirst/ConvPanel", () => {
    loads.push("conversation");
    return { ConvPanel: () => null };
  });
  vi.doMock("./fonts", () => ({ fontGate: () => void loads.push("fonts") }));
  const { prefetchTerminalPanel } = await import("./prefetchPanel");
  const { termPageCode, termPanelCode } = await import("./termCode");
  return { prefetch: prefetchTerminalPanel, route: termPageCode, panel: termPanelCode };
}
const tick = (): Promise<void> => new Promise((r) => setTimeout(r, 0));

/** What `React.lazy` gets before anything else can run: undefined where it would have to wait. */
function onTheSpot(code: HeldCode<unknown>): unknown {
  let got: unknown;
  void code.forLazy().then((m) => (got = m));
  return got;
}

beforeEach(() => {
  localStorage.clear();
  loads = [];
  broken = false;
});

describe("prefetchTerminalPanel", () => {
  it("called three times, it loads the page's code, the panel's and the fonts once each", async () => {
    const { prefetch } = await pageLoad();
    for (let i = 0; i < 3; i += 1) prefetch();
    await tick();
    prefetch();
    expect([...loads].sort()).toEqual(["fonts", "panel", "route"]);
  });

  it("afterwards both are there on the spot, and are not asked for again", async () => {
    const { prefetch, route, panel } = await pageLoad();
    prefetch();
    await tick();
    expect(onTheSpot(route)).toEqual({ name: "route" });
    expect(onTheSpot(panel)).toEqual({ name: "panel" });
    expect(loads.filter((l) => l !== "fonts")).toHaveLength(2);
  });

  it("a failure is silent, and the open asks again", async () => {
    const { prefetch, route, panel } = await pageLoad();
    broken = true;
    prefetch();
    await tick();
    broken = false;
    await expect(route.forLazy()).resolves.toEqual({ name: "route" });
    await expect(panel.forLazy()).resolves.toEqual({ name: "panel" });
  });

  it("where agents open as conversations, their code comes too", async () => {
    localStorage.setItem(OPEN_AS_KEY, "conversation");
    const { prefetch } = await pageLoad();
    prefetch();
    await vi.waitFor(() => expect([...loads].sort()).toEqual(["conversation", "fonts", "panel", "route"]));
  });
});
