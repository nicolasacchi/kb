// @vitest-environment jsdom
// Code that is there is drawn at once: no stand-in, which React would keep for 300 ms.

import { Suspense, act, lazy, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { heldCode } from "./termCode";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLElement;
let root: Root;
let standIns: number;
beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  standIns = 0;
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

function StandIn(): ReactElement {
  standIns += 1;
  return <p>loading</p>;
}
const page = { default: (): ReactElement => <p>the page</p> };

describe("heldCode", () => {
  it("loaded before the render: the page is the first thing drawn", async () => {
    const code = heldCode(() => Promise.resolve(page));
    const Page = lazy(code.forLazy);
    await code.load();
    act(() => root.render(<Suspense fallback={<StandIn />}><Page /></Suspense>));
    expect(host.textContent).toBe("the page");
    expect(standIns).toBe(0);
  });

  it("not loaded yet: it is fetched when it is drawn, as with a plain lazy", async () => {
    const ask = vi.fn(() => Promise.resolve(page));
    const Page = lazy(heldCode(ask).forLazy);
    expect(ask).not.toHaveBeenCalled();
    await act(async () => root.render(<Suspense fallback={<StandIn />}><Page /></Suspense>));
    expect(ask).toHaveBeenCalledTimes(1);
    expect(standIns).toBeGreaterThan(0);
    expect(host.textContent).toBe("the page");
  });

  it("a failure is not kept: the page asks again", async () => {
    let broken = true;
    const code = heldCode(() => (broken ? Promise.reject(new Error("offline")) : Promise.resolve(page)));
    await expect(code.load()).rejects.toThrow("offline");
    broken = false;
    await expect(code.forLazy()).resolves.toBe(page);
  });
});
