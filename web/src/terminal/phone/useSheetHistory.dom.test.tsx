// @vitest-environment jsdom
//
// FUPHONEMODE (PHONE-4) - where the platform has no CloseWatcher (iOS Safari)
// the sheet owns ONE history entry while open: Back closes it and the page
// stays; closing it by button pops that entry; with a CloseWatcher, or with
// nothing open, history is untouched.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { StrictMode, useState, type ReactElement } from "react";
import { HubSheet, type HubSheetApi } from "../hub/HubSheet";
import { offSheetEntry, useSheetHistory, useTermLayer } from "./useSheetHistory";

let popOwnEntry: () => boolean = () => false;
function Probe(props: { active: boolean; onClose: () => void }) {
  popOwnEntry = useSheetHistory(props.active, props.onClose);
  return null;
}

const tick = () => new Promise<void>((r) => setTimeout(r, 30));
const sheetKey = () => (window.history.state as { kbSheet?: string } | null)?.kbSheet;

beforeEach(() => {
  window.history.replaceState({ idx: 4 }, "", "/sessions/abc");
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
});

describe("useSheetHistory", () => {
  it("opening pushes one entry that keeps the router state; Back closes the sheet and the page stays", async () => {
    const onClose = vi.fn();
    const push = vi.spyOn(window.history, "pushState");
    render(<Probe active onClose={onClose} />);
    expect(push).toHaveBeenCalledTimes(1);
    expect(sheetKey()).toBeTruthy();
    expect((window.history.state as { idx: number }).idx).toBe(4);
    await act(async () => {
      window.history.back();
      await tick();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(window.location.pathname).toBe("/sessions/abc");
    expect(sheetKey()).toBeUndefined();
  });

  it("closing from the sheet's own button pops the entry and never calls onClose", async () => {
    const onClose = vi.fn();
    const push = vi.spyOn(window.history, "pushState");
    const r = render(<Probe active onClose={onClose} />);
    expect(push).toHaveBeenCalledTimes(1);
    expect(sheetKey()).toBeTruthy();
    // React flushes the effect cleanup when act exits: rerender first, wait after.
    act(() => {
      r.rerender(<Probe active={false} onClose={onClose} />);
    });
    await act(async () => {
      await tick();
    });
    expect(sheetKey()).toBeUndefined();
    expect(onClose).not.toHaveBeenCalled();
    expect(window.location.pathname).toBe("/sessions/abc");
  });

  it("with a CloseWatcher nothing is pushed (the shared hook already answers Back)", () => {
    (window as unknown as { CloseWatcher: unknown }).CloseWatcher = class {};
    const before = window.history.length;
    render(<Probe active onClose={() => {}} />);
    expect(window.history.length).toBe(before);
    expect(sheetKey()).toBeUndefined();
  });

  it("with no sheet open Back is unchanged and onClose is never called", async () => {
    const onClose = vi.fn();
    window.history.pushState({ idx: 5 }, "", "/sessions/abc");
    const before = window.history.length;
    render(<Probe active={false} onClose={onClose} />);
    expect(window.history.length).toBe(before);
    await act(async () => {
      window.history.back();
      await tick();
    });
    expect(onClose).not.toHaveBeenCalled();
  });

  it("StrictMode's effect replay keeps exactly one entry", async () => {
    const push = vi.spyOn(window.history, "pushState");
    render(
      <StrictMode>
        <Probe active onClose={() => {}} />
      </StrictMode>,
    );
    await act(async () => {
      await tick();
    });
    expect(push).toHaveBeenCalledTimes(1);
    expect(sheetKey()).toBeTruthy();
  });

  it("an entry the page already left (a route change) is not popped", async () => {
    const r = render(<Probe active onClose={() => {}} />);
    window.history.pushState({ idx: 9 }, "", "/other");
    const len = window.history.length;
    act(() => {
      r.unmount();
    });
    await act(async () => {
      await tick();
    });
    expect(window.history.length).toBe(len);
    expect(window.location.pathname).toBe("/other");
  });

  // FUTERMLIST interaction: opening a terminal pushes `?term=<id>` (entry below);
  // the sheet's own entry sits on top with the same URL.
  it("the close button pops the sheet entry so the ?term= entry below is replaced, not left to re-open the sheet", async () => {
    window.history.replaceState({ idx: 4 }, "", "/sessions?term=t1");
    const entryBelow = window.history.length;
    // The page's close handler replaces ?term= on whichever entry is current.
    const onClose = vi.fn(() => window.history.replaceState({ idx: 4 }, "", "/sessions"));
    render(<Probe active onClose={onClose} />);
    expect(sheetKey()).toBeTruthy();
    expect(window.history.length).toBe(entryBelow + 1);
    let popped = false;
    await act(async () => {
      popped = popOwnEntry();
      await tick();
    });
    expect(popped).toBe(true);
    expect(onClose).toHaveBeenCalledTimes(1);
    // Back from here must not land on a ?term= entry: the one below was rewritten.
    expect(window.location.search).toBe("");
    expect(sheetKey()).toBeUndefined();
    // With the entry gone, a second request is a no-op the caller closes itself.
    expect(popOwnEntry()).toBe(false);
  });

  it("a second Close before the popstate does not call history.back() again", async () => {
    const onClose = vi.fn();
    render(<Probe active onClose={onClose} />);
    const back = vi.spyOn(window.history, "back");
    let r: boolean[] = [];
    await act(async () => {
      r = [popOwnEntry(), popOwnEntry()];
      await tick();
    });
    expect(r).toEqual([true, true]);
    expect(back).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  // FUMINPHONE: switching between terminals remounts the sheet's hook (new key)
  // while the old entry is still the current one. The new owner must adopt it:
  // two stacked entries would need two Backs to leave one sheet.
  it("switching to another terminal keeps ONE entry: a single Back closes the new sheet once", async () => {
    const closeA = vi.fn();
    const closeB = vi.fn();
    const push = vi.spyOn(window.history, "pushState");
    const r = render(<Probe key="a" active onClose={closeA} />);
    expect(push).toHaveBeenCalledTimes(1);
    act(() => {
      r.rerender(<Probe key="b" active onClose={closeB} />);
    });
    await act(async () => {
      await tick();
    });
    // The new sheet adopted A's entry: still exactly one push in total.
    expect(push).toHaveBeenCalledTimes(1);
    expect(sheetKey()).toBeTruthy();
    await act(async () => {
      window.history.back();
      await tick();
    });
    expect(closeB).toHaveBeenCalledTimes(1);
    expect(closeA).not.toHaveBeenCalled();
    expect(sheetKey()).toBeUndefined();
  });

  it("after a switch the new sheet's own Close pops the adopted entry exactly once", async () => {
    const closeB = vi.fn();
    const r = render(<Probe key="a" active onClose={() => {}} />);
    act(() => {
      r.rerender(<Probe key="b" active onClose={closeB} />);
    });
    await act(async () => {
      await tick();
    });
    const back = vi.spyOn(window.history, "back");
    let popped = false;
    await act(async () => {
      popped = popOwnEntry();
      await tick();
    });
    expect(popped).toBe(true);
    expect(back).toHaveBeenCalledTimes(1);
    expect(closeB).toHaveBeenCalledTimes(1);
    expect(sheetKey()).toBeUndefined();
  });

  it("a reload with the sheet's entry still current adopts it instead of pushing a second", async () => {
    window.history.replaceState({ idx: 4, kbSheet: "left-over" }, "", "/sessions?term=t1");
    const push = vi.spyOn(window.history, "pushState");
    const onClose = vi.fn();
    render(<Probe active onClose={onClose} />);
    expect(push).not.toHaveBeenCalled();
    await act(async () => {
      popOwnEntry();
      await tick();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

// What opens over the terminal's sheet closes first, one layer for each Back.
describe("layers over the sheet", () => {
  let log: string[] = [];
  let openLayer: (name: string) => void = () => {};
  let dismiss: HubSheetApi["dismiss"] = () => {};

  function Layer({ close }: { close: () => void }): null {
    useTermLayer(true, close);
    return null;
  }

  /** A terminal sheet and what is open over it, in the order it was opened. "list" is the Terminals list. */
  function Stack({ first = [] }: { first?: string[] }): ReactElement {
    const [open, setOpen] = useState<string[]>(first);
    const [on, setOn] = useState(true);
    openLayer = (name) => setOpen((o) => [...o, name]);
    popOwnEntry = useSheetHistory(on, () => {
      log.push("terminal");
      setOn(false);
    });
    const closer = (name: string) => (): void => {
      log.push(name);
      setOpen((o) => o.filter((x) => x !== name));
    };
    return (
      <>
        {open.map((name) =>
          name === "list" ? (
            <HubSheet key={name} title="Terminals" id="list" onClose={closer(name)}>
              {(api) => {
                dismiss = api.dismiss;
                return null;
              }}
            </HubSheet>
          ) : (
            <Layer key={name} close={closer(name)} />
          ),
        )}
      </>
    );
  }

  const show = (name: string): void => act(() => openLayer(name));
  const back = (): Promise<void> =>
    act(async () => {
      window.history.back();
      await tick();
    });

  beforeEach(() => {
    log = [];
    window.history.replaceState({ idx: 4, key: "page" }, "", "/terminals/a");
  });
  // A sheet that is still open pops its entry when it goes; the next test starts after that.
  afterEach(async () => {
    cleanup();
    await tick();
  });

  it("Back closes the top layer, then the next one, then the terminal; one entry is put back each time", async () => {
    const push = vi.spyOn(window.history, "pushState");
    render(<Stack />);
    const entry = window.history.state as unknown;
    show("conversation");
    show("more");
    expect(push).toHaveBeenCalledTimes(1);
    await back();
    expect(log).toEqual(["more"]);
    expect(window.history.state).toEqual(entry);
    expect(push).toHaveBeenCalledTimes(2);
    await back();
    expect(log).toEqual(["more", "conversation"]);
    expect(window.history.state).toEqual(entry);
    await back();
    expect(log).toEqual(["more", "conversation", "terminal"]);
    expect(sheetKey()).toBeUndefined();
    expect(window.location.pathname).toBe("/terminals/a");
  });

  it("StrictMode's replay pushes one entry and registers each layer once", async () => {
    const push = vi.spyOn(window.history, "pushState");
    render(
      <StrictMode>
        <Stack first={["conversation"]} />
      </StrictMode>,
    );
    await act(tick);
    expect(push).toHaveBeenCalledTimes(1);
    await back();
    expect(log).toEqual(["conversation"]);
    await back();
    expect(log).toEqual(["conversation", "terminal"]);
  });

  it("the sheet's own Close closes the terminal, whatever is open over it", async () => {
    render(<Stack />);
    show("conversation");
    await act(async () => {
      expect(popOwnEntry()).toBe(true);
      await tick();
    });
    expect(log).toEqual(["terminal"]);
    expect(sheetKey()).toBeUndefined();
  });

  it("the Terminals list over a terminal: closing it moves no history and keeps the terminal", async () => {
    render(<Stack />);
    const entry = sheetKey();
    const length = window.history.length;
    const step = vi.spyOn(window.history, "back");
    show("list");
    expect(window.history.length).toBe(length);
    await act(async () => {
      dismiss();
      await tick();
    });
    expect(log).toEqual(["list"]);
    expect(step).not.toHaveBeenCalled();
    expect(sheetKey()).toBe(entry);
    expect(window.history.length).toBe(length);
  });

  it("the Terminals list over a terminal: Back closes the list only", async () => {
    render(<Stack />);
    show("list");
    await back();
    expect(log).toEqual(["list"]);
    await back();
    expect(log).toEqual(["list", "terminal"]);
  });

  it("the Terminals list on its own page still owns one entry", async () => {
    const onClose = vi.fn();
    render(
      <HubSheet title="Terminals" id="alone" onClose={onClose}>
        {null}
      </HubSheet>,
    );
    expect(sheetKey()).toBeTruthy();
    await back();
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(sheetKey()).toBeUndefined();
  });

  it("a Back that leaves a page of the address over the terminal closes neither a layer nor the terminal", async () => {
    render(<Stack />);
    show("conversation");
    const entry = sheetKey();
    window.history.pushState({ idx: 5, key: "agent" }, "", "/terminals/a?agent=x");
    window.history.pushState({ idx: 6, key: "changes" }, "", "/terminals/a?changes=a");
    await back();
    expect(window.location.search).toBe("?agent=x");
    await back();
    expect(sheetKey()).toBe(entry);
    expect(log).toEqual([]);
    await back();
    expect(log).toEqual(["conversation"]);
  });

  // A new terminal's page clears the launch from its entry's state, which by then is the sheet's.
  it("an entry the router wrote over is still the sheet's", async () => {
    render(<Stack />);
    window.history.replaceState({ idx: 4, key: "cleared" }, "", "/terminals/a");
    show("list");
    window.history.pushState({ idx: 5, key: "changes" }, "", "/terminals/a?changes=a");
    await back();
    expect(log).toEqual([]);
    await back();
    expect(log).toEqual(["list"]);
    await back();
    expect(log).toEqual(["list", "terminal"]);
  });

  // The router and React run before the hook hears of a Back: the page of a new terminal has then cleared the
  // launch from the entry below too, which has another key by now.
  it.each([
    { over: [], log: ["terminal"] },
    { over: ["more"], log: ["more", "terminal"] },
  ])("a Back counts although the page rewrites the entry it arrives at (over the terminal: $over)", async ({ over, log: want }) => {
    const rewrite = (): void => {
      if ((window.history.state as { key?: string }).key === "page") window.history.replaceState({ idx: 4, key: "again" }, "", "/terminals/a");
    };
    window.addEventListener("popstate", rewrite);
    try {
      render(<Stack first={over} />);
      window.history.replaceState({ idx: 4, key: "cleared" }, "", "/terminals/a");
      for (let i = 1; i <= want.length; i++) {
        await back();
        expect(log).toEqual(want.slice(0, i));
      }
      expect(window.history.state).toEqual({ idx: 4, key: "again" });
    } finally {
      window.removeEventListener("popstate", rewrite);
    }
  });

  it("offSheetEntry gives the entry up without closing the terminal, then goes; a second call is ignored", async () => {
    render(<Stack />);
    const step = vi.spyOn(window.history, "back");
    const go = vi.fn(() => expect(sheetKey()).toBeUndefined());
    const late = vi.fn();
    await act(async () => {
      offSheetEntry(go);
      offSheetEntry(late);
      expect(go).not.toHaveBeenCalled();
      await tick();
    });
    expect(go).toHaveBeenCalledTimes(1);
    expect(late).not.toHaveBeenCalled();
    expect(step).toHaveBeenCalledTimes(1);
    expect(log).toEqual([]);
    // With no sheet's entry on top there is nothing to wait for.
    offSheetEntry(late);
    expect(late).toHaveBeenCalledTimes(1);
  });

  it("with a CloseWatcher nothing is pushed and each Back closes one layer, once", () => {
    class Watcher {
      static live: Watcher[] = [];
      oncancel: ((e: Event) => void) | null = null;
      onclose: ((e: Event) => void) | null = null;
      constructor() {
        Watcher.live.push(this);
      }
      destroy(): void {
        Watcher.live = Watcher.live.filter((w) => w !== this);
      }
      requestClose(): void {
        this.destroy();
        this.onclose?.(new Event("close"));
      }
      close(): void {
        this.requestClose();
      }
    }
    (window as unknown as { CloseWatcher: unknown }).CloseWatcher = Watcher;
    const push = vi.spyOn(window.history, "pushState");
    render(<Stack />);
    show("conversation");
    show("more");
    expect(Watcher.live).toHaveLength(2);
    act(() => Watcher.live[1].requestClose());
    expect(log).toEqual(["more"]);
    act(() => Watcher.live[0].requestClose());
    expect(log).toEqual(["more", "conversation"]);
    expect(push).not.toHaveBeenCalled();
  });
});
