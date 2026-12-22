// @vitest-environment jsdom
// SUBAGTURNS - the view's Find beside an open subagent card. The strip sits above the main list, so
// a subagent's list comes first in the view; Find's scroll to a hit must still take the MAIN list's
// scroller, never the subagent's. The find, the strip, the hooks and both lists are real, composed
// as ConvView composes them; the daemon is a fetch stub and jsdom's missing layout is stubbed for
// the two scrollers and the marks. Every name, id and line is invented.

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCallback, useMemo, useRef, useState, type ReactElement } from "react";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The artifact host suffix is fixed so no identity read happens.
vi.mock("../../hooks/useArtifactHost", async (orig) => ({
  ...(await orig<typeof ArtifactHost>()),
  useArtifactHostSuffix: () => ".artifacts.example.test",
}));

import type * as ArtifactHost from "../../hooks/useArtifactHost";
import type { ConvMatch } from "../../api/generated/ConvMatch";
import type { Turn } from "../../api/generated/Turn";
import { useConvTurns } from "../../hooks/useConvTurns";
import { ConvSubagents } from "./ConvSubagents";
import { SUBAGENT_SCROLL_TEST_ID } from "./ConvSubagentTurns";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewFind } from "./ConvViewFind";
import { ConvViewList, type ConvListHandle } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import type { SidecarReader, SubagentCard } from "./convSubagents";
import { mkTurn } from "./convTurnsFixture.testutil";
import { makeDaemon, stubDaemon, transcriptKey } from "./subagentTurnsFixture.testutil";

const PARENT = "parent-1";
const READER: SidecarReader = { kb: "demo", artifactId: "abc123def456" };
const BUILDER: SubagentCard = { key: "a:0:builder", name: "builder", toolCalls: 1, errors: 0, tokens: 300, files: 0, open: { kind: "sidecar" } };
const HIT = 90;

/** A long main conversation; one late prompt holds the word looked for. */
function mainTurns(): Turn[] {
  const t = Array.from({ length: 100 }, (_, i) => mkTurn(i, { items: [{ item: "Prose", text: `turn ${i}` }] }));
  t[HIT] = mkTurn(HIT, { items: [{ item: "Prose", text: "the last quokka mention" }] });
  return t;
}

/** The subagent says the word too: it is still not the view's find that reads it. */
const sidecarTurns = (): Turn[] => [
  mkTurn(0, { sidechain: true, agent_id: "builder", items: [{ item: "Prose", text: "look for the quokka" }] }),
  mkTurn(1, { role: "assistant", sidechain: true, agent_id: "builder", items: [{ item: "Prose", text: "No quokka here." }] }),
];

const SCROLLER_TOP = 100;
const SCROLLER_H = 400;
const MARK_TOP = 500;
/** What Find adds to the scroller it picks: the mark's distance from the scroller's top, less a quarter of its height. */
const FIND_SCROLL = MARK_TOP - SCROLLER_TOP - SCROLLER_H / 4;

const scrollTops = new WeakMap<Element, number>();
const isScroller = (e: Element): boolean => e.classList.contains("kb-convview__scroll");
const protoRect = Element.prototype.getBoundingClientRect;
const descs = {
  clientHeight: Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight"),
  scrollTop: Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop"),
};
const rect = (top: number, h: number): DOMRect => ({ top, bottom: top + h, left: 0, right: 300, width: 300, height: h, x: 0, y: top, toJSON: () => ({}) });

interface Jump {
  main: number;
  nested: number;
}

const q = (root: ParentNode, id: string): HTMLElement | null => root.querySelector<HTMLElement>(`[data-testid="${id}"]`);
const all = (root: ParentNode, id: string): HTMLElement[] => Array.from(root.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`));
const top = (e: Element | null): number => (e ? (scrollTops.get(e) ?? 0) : Number.NaN);

/** Find, the strip and the main list under one highlight, in ConvView's order. */
function View({ onJumped }: { onJumped(at: Jump): void }): ReactElement {
  const [highlight, setHighlight] = useState<ConvHighlight>(NO_HIGHLIGHT);
  const listRef = useRef<ConvListHandle | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const turns = useConvTurns(PARENT, { enabled: true });
  const blocks = useMemo(() => groupTurns(turns.value?.windows.flatMap((w) => w.turns) ?? []).blocks, [turns.value]);
  const jumpTo = useCallback(
    (id: string): boolean => {
      const ok = listRef.current?.jumpTo(id) ?? false;
      const root = rootRef.current;
      // Where both scrollers stand once the list's own jump is done, before Find's scroll to the mark.
      if (root) onJumped({ main: top(q(root, "convview-scroll")), nested: top(q(root, SUBAGENT_SCROLL_TEST_ID)) });
      return ok;
    },
    [onJumped],
  );
  return (
    <ConvHighlightContext.Provider value={highlight}>
      <div className="kb-convview" data-kb-convview="" ref={rootRef}>
        <ConvViewFind sid={PARENT} onHighlight={setHighlight} jumpTo={jumpTo} />
        <ConvSubagents cards={[BUILDER]} reader={READER} sessionId={PARENT} />
        <ConvViewList
          ref={listRef}
          blocks={blocks}
          hiddenSubagent={0}
          visibleCount={blocks.length}
          total={turns.total}
          canLoadOlder={false}
          loadingOlder={false}
          onLoadOlder={() => undefined}
          states={DEFAULT_KIND_STATES}
          linkCtx={EMPTY_CTX}
          presumed={false}
          place={null}
          onPlace={() => undefined}
          onAtEnd={() => undefined}
        />
      </div>
    </ConvHighlightContext.Provider>
  );
}

const match = (n: number): ConvMatch => ({ n, id: mkTurn(n).id, field: "prompt", excerpt: `excerpt for turn ${n}` });

/** The session's own turns and its sidecar from the fixture; the whole-session find answered here. */
function install(matches: ConvMatch[]): void {
  const d = makeDaemon({ [transcriptKey(PARENT)]: { turns: mainTurns() }, [transcriptKey(PARENT, "builder")]: { turns: sidecarTurns() } });
  const base = stubDaemon(d);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const find = new URL(String(input), "http://x").searchParams.get("conv_q");
      if (find === null) return base(input);
      const body = {
        conversation: {
          schema: "conversation/1",
          total: 0,
          from: null,
          next_cursor: null,
          capture_gen: "",
          unchanged: false,
          rows: [],
          find: { q: find, scope: "all", total_matches: matches.length, truncated: false, matches },
        },
      };
      return { ok: true, status: 200, statusText: "", json: async () => body };
    }),
  );
}

beforeEach(() => {
  const def = (name: "clientHeight" | "scrollTop", get: (e: Element) => number, set?: (e: Element, v: number) => void): void => {
    const orig = descs[name];
    Object.defineProperty(Element.prototype, name, {
      configurable: true,
      get(this: Element) {
        return isScroller(this) ? get(this) : (orig?.get?.call(this) ?? 0);
      },
      set(this: Element, v: number) {
        if (isScroller(this) && set) set(this, v);
        else orig?.set?.call(this, v);
      },
    });
  };
  def("clientHeight", () => SCROLLER_H);
  def("scrollTop", (e) => scrollTops.get(e) ?? 0, (e, v) => scrollTops.set(e, v));
  Element.prototype.getBoundingClientRect = function (this: Element): DOMRect {
    if (isScroller(this)) return rect(SCROLLER_TOP, SCROLLER_H);
    if (this.tagName === "MARK") return rect(MARK_TOP, 20);
    return protoRect.call(this);
  };
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  for (const n of ["clientHeight", "scrollTop"] as const) {
    const d = descs[n];
    if (d) Object.defineProperty(Element.prototype, n, d);
  }
  Element.prototype.getBoundingClientRect = protoRect;
});

describe("Find beside an open subagent card", () => {
  it("jumping to a hit scrolls the main list to its mark and leaves the subagent's list where it was", async () => {
    install([match(HIT)]);
    const jumps: Jump[] = [];
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const { container } = render(
      <QueryClientProvider client={qc}>
        <View onJumped={(at) => jumps.push(at)} />
      </QueryClientProvider>,
    );
    // The main conversation is up, then the card shows its turns.
    await waitFor(() => expect(all(container, "convview-scroll")).toHaveLength(1));
    const main = q(container, "convview-scroll") as HTMLElement;
    await waitFor(() => expect(all(main, "convview-turn").length).toBeGreaterThan(0));
    fireEvent.click(q(container, "convview-subagents-head") as HTMLElement);
    fireEvent.click(q(container, "convview-subagent-turns-toggle") as HTMLElement);
    await waitFor(() => expect(all(q(container, "convview-subagent-turns") as HTMLElement, "convview-turn")).toHaveLength(2));
    const nested = q(container, SUBAGENT_SCROLL_TEST_ID) as HTMLElement;
    // The subagent's list comes FIRST in the view, and it is not one more `convview-scroll`.
    expect(nested.compareDocumentPosition(main) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(all(container, "convview-scroll")).toEqual([main]);

    const input = (): HTMLInputElement => screen.getByTestId("convview-find-input") as HTMLInputElement;
    act(() => input().focus());
    fireEvent.change(input(), { target: { value: "quokka" } });
    fireEvent.click(await screen.findByTestId("convview-find-g1-hit", {}, { timeout: 3000 }));
    await waitFor(() => expect(jumps.length).toBeGreaterThan(0), { timeout: 4000 });
    // The active hit is a mark in the main list; the subagent's list has no marks at all.
    await waitFor(() => expect(main.querySelector('mark[data-active="true"]')?.textContent).toBe("quokka"));
    expect(nested.querySelectorAll("mark")).toHaveLength(0);

    await waitFor(() => expect(top(main) - jumps[jumps.length - 1].main).toBe(FIND_SCROLL), { timeout: 2000 });
    expect(top(nested)).toBe(jumps[jumps.length - 1].nested);
  });
});
