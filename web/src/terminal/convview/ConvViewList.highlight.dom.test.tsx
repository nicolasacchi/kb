// @vitest-environment jsdom
// CVFIND - the list's additive reading of the find highlight: the ACTIVE hit's line is
// shown open (that hit only), its text is marked, and a `:raw` key opens the bounded raw
// result with marks. No active hit means the list renders exactly as before.

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import type { ReactElement } from "react";
import type { Turn } from "../../api/generated/Turn";
import { ConvHighlightContext, NO_HIGHLIGHT, type ConvHighlight } from "./ConvText";
import { ConvViewList } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const tool = (headline: string, preview: string, raw: string) =>
  ({
    item: "ToolCall",
    name: "Bash",
    kind: "other",
    headline,
    input_view: { kind: "Small", pretty: "" },
    result: { preview, is_error: false, raw },
    unpaired: false,
    path_for_link: null,
  }) as const;

const human = mkTurn(0, { items: [{ item: "Prose", text: "hello there" }] });
const assistant: Turn = mkTurn(1, {
  role: "assistant",
  items: [tool("quokka build", "ok", "log quokka end"), tool("second tool", "fine", "nothing here")],
});
const KEY0 = `${assistant.id}:0`;

function list(hl: ConvHighlight): ReactElement {
  const g = groupTurns([human, assistant]);
  return (
    <ConvHighlightContext.Provider value={hl}>
      <ConvViewList
        blocks={g.blocks}
        hiddenSubagent={0}
        visibleCount={2}
        total={2}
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
    </ConvHighlightContext.Provider>
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("ConvViewList with a find highlight", () => {
  it("shows the active hit's folded line open and marked, and leaves its sibling folded", () => {
    const { container } = render(list({ query: "quokka", activeKey: KEY0 }));
    // Tools are folded by default: only the second call stays a fold line (the hit splits the work
    // run, and what is left of it is a run of one, which is never grouped).
    expect(container.querySelector('[data-testid="convview-work"]')).toBeNull();
    expect(container.querySelectorAll('[data-testid="convview-fold"]')).toHaveLength(1);
    expect(container.querySelector('[data-testid="convview-fold"]')?.textContent).toContain("second tool");
    const active = container.querySelector('mark[data-active="true"]');
    expect(active?.textContent).toBe("quokka");
    expect(active?.closest('[data-testid="convview-item"]')?.textContent).toContain("quokka build");
  });

  it("marks a multi-word query that matches across a newline in the raw result", () => {
    const t: Turn = mkTurn(2, {
      role: "assistant",
      items: [tool("split build", "ok", "alpha\n  beta gamma")],
    });
    const g = groupTurns([human, t]);
    const { container } = render(
      <ConvHighlightContext.Provider value={{ query: "alpha beta", activeKey: `${t.id}:0:raw` }}>
        <ConvViewList
          blocks={g.blocks}
          hiddenSubagent={0}
          visibleCount={2}
          total={2}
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
      </ConvHighlightContext.Provider>,
    );
    const mark = container.querySelector('[data-testid="convview-raw"] mark[data-active="true"]');
    expect(mark?.textContent).toBe("alpha\n  beta");
  });

  it("a :raw key opens the raw result and marks the query in it", () => {
    const { container } = render(list({ query: "quokka", activeKey: `${KEY0}:raw` }));
    const raw = container.querySelector('[data-testid="convview-raw"]');
    expect(raw).not.toBeNull();
    const mark = raw?.querySelector('mark[data-active="true"]');
    expect(mark?.textContent).toBe("quokka");
    expect(raw?.textContent).toBe("log quokka end");
    // The second call's raw result is not opened.
    expect(container.querySelectorAll('[data-testid="convview-raw"]')).toHaveLength(1);
  });

  it("no active hit, or one that matches nothing here, renders byte-identical to no highlight", () => {
    const base = render(list(NO_HIGHLIGHT)).container.innerHTML;
    cleanup();
    // CVRICH1: the default view folds the two calls under one Worked row.
    expect(base).toContain('data-testid="convview-work"');
    expect(base).not.toContain('data-testid="convview-fold"');
    for (const hl of [
      { query: "quokka", activeKey: null },
      { query: "quokka", activeKey: "t-000000000099:0" },
      { query: "quokka", activeKey: `${assistant.id}:10` },
    ]) {
      const { container } = render(list(hl));
      expect(container.innerHTML).toBe(base);
      expect(container.querySelectorAll('[data-testid="convview-work"]')).toHaveLength(1);
      expect(container.querySelector('[data-testid="convview-work"]')?.textContent).toBe("Worked 2 steps 2 tool calls");
      cleanup();
    }
  });
});
