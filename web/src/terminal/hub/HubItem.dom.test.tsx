// @vitest-environment jsdom
//
// TERMUI — one Terminals page row through the real component, on rows joined the
// way the page joins them: an unknown fact renders nothing.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, within } from "@testing-library/react";
import { replaceEqualDeep } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";

const m = vi.hoisted(() => ({ peek: vi.fn() }));
vi.mock("../ticketStash", () => ({ premintTicket: vi.fn() }));
vi.mock("../peek", () => ({
  usePeekTrigger: (id: string) => {
    m.peek(id);
    return { onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} };
  },
}));
vi.mock("./HubRowActions", () => ({ HubRowActions: () => null }));

import { shareLiveRows } from "../../hooks/useLiveSessions";
import { __resetLooked, writeMark } from "../looked";
import { HubItem } from "./HubItem";
import { mkLive, mkTerm } from "./switchTestKit";
import { joinHub, type HubPrefs } from "./termHub";

/** What the daemon lists for a terminal whose holder does not answer: every runner fact null. */
function staleWire(id: string): TermRow {
  return JSON.parse(
    `{"id":"${id}","harness":null,"cwd":null,"started_unix":null,"resume_sid":null,"pane_pid":null,"cols":null,"rows":null,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":0,"anchor_pid":null,"stale":true}`,
  ) as TermRow;
}

function mount(term: TermRow, phone = false): HTMLElement {
  const [row] = joinHub([term], [], { labels: {}, pins: new Set() });
  render(
    <MemoryRouter>
      <ul>
        <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} />
      </ul>
    </MemoryRouter>,
  );
  return screen.getByTestId("hub-row");
}

/** The row link's accessible name, as computed from its content (it carries no aria-label). */
function spoken(row: HTMLElement): string {
  let name = "";
  within(row.parentElement as HTMLElement).getByRole("link", {
    name: (n) => {
      name = n;
      return true;
    },
  });
  return name;
}

afterEach(cleanup);

describe("HubItem", () => {
  it("a terminal with no known harness has no harness chip and no empty piece in its name", () => {
    const row = mount(staleWire("nv1"));
    expect(within(row).queryByTestId("hub-harness")).toBeNull();
    expect(row.querySelector(".kb-hub__harness")).toBeNull();
    // Named by its content: the id, the state, the headline, and nothing between them for the unknown harness.
    expect(row.hasAttribute("aria-label")).toBe(false);
    expect(spoken(row)).toMatch(/^nv1\s*ended\s*Nothing else is known about this terminal$/);
    expect(within(row).getByTestId("hub-headline").textContent).toBe("Nothing else is known about this terminal");
    // No start time is known either: the facts line has nothing to say about it.
    expect(row.querySelector('[data-fact="started"]')).toBeNull();
  });

  it("the phone card leaves the chip out the same way", () => {
    const row = mount(staleWire("nv1"), true);
    expect(within(row).queryByTestId("hub-harness")).toBeNull();
    expect(spoken(row)).toMatch(/^nv1\s*ended\s*Nothing else is known about this terminal$/);
  });

  it("a terminal whose harness is known keeps its chip and its place in the name", () => {
    const row = mount(mkTerm("a", { harness: "codex", cwd: "/w/alpha", stale: true }));
    expect(within(row).getByTestId("hub-harness").textContent).toBe("codex");
    expect(spoken(row)).toMatch(/^alpha, codex, \d\d:\d\d\s*codex\s*ended\s*Not answering/);
  });

  describe("a turn that ended since the operator looked", () => {
    const NOW_S = 1_000_000_000;
    const idle = (phone: boolean): HTMLElement => {
      const live = mkLive("s-a", { state: "waiting", since_unix: NOW_S - 720 });
      const [row] = joinHub([mkTerm("a", { state: "waiting" })], [live], { labels: {}, pins: new Set() });
      render(
        <MemoryRouter>
          <ul>
            <HubItem row={row} now={NOW_S * 1000} phone={phone} onBusy={() => {}} />
          </ul>
        </MemoryRouter>,
      );
      return screen.getByTestId("hub-row");
    };
    const news = (): string | null => screen.queryByTestId("hub-since")?.textContent ?? null;

    it.each([false, true])("says when, in its name too, and nothing it does not know (phone: %s)", (phone) => {
      window.localStorage.clear();
      __resetLooked();
      const row = idle(phone);
      expect(news()).toBeNull();
      act(() => writeMark("s-a", { at: (NOW_S - 800) * 1000, turn: null }));
      expect(news()).toBe("finished 12m ago, not looked at here since");
      expect(spoken(row)).toContain("finished 12m ago, not looked at here since");
      act(() => writeMark("s-a", { at: (NOW_S - 700) * 1000, turn: null }));
      expect(news()).toBeNull();
    });
  });

  describe("three rows over a changing list", () => {
    const onBusy = (): void => {};
    const NO_PREFS: HubPrefs = { labels: {}, pins: new Set() };
    const terms = ["a", "b", "c"].map((id) => mkTerm(id, { state: "working" }));
    const answer = (tools: Record<string, string>): LiveStatusRow[] =>
      ["a", "b", "c"].map((id) =>
        mkLive(`s-${id}`, { state: "working", title: `Task ${id}`, last_tool: tools[id], status: { context_pct: 40 } }),
      );
    const tree = (t: TermRow[], live: LiveStatusRow[], prefs: HubPrefs = NO_PREFS) => (
      <MemoryRouter>
        <ul>
          {joinHub(t, live, prefs).map((row) => (
            <HubItem key={row.term.id} row={row} now={1_000_000_000_000} phone={false} onBusy={onBusy} />
          ))}
        </ul>
      </MemoryRouter>
    );
    /** The rows rendered since the last call: a row render asks for its peek trigger once. */
    const rendered = (): string[] => {
      const ids = m.peek.mock.calls.map(([id]) => id as string);
      m.peek.mockClear();
      return ids;
    };
    const headline = (id: string): string | null =>
      within(document.querySelector<HTMLElement>(`[data-testid="hub-item"][data-term="${id}"]`)!).getByTestId("hub-headline")
        .textContent;

    it("a poll that changes one terminal renders its row only; a poll that changes none renders no row", () => {
      m.peek.mockClear();
      const first = answer({ a: "Bash", b: "Bash", c: "Bash" });
      const { rerender } = render(tree(terms, first));
      expect(rendered()).toEqual(["a", "b", "c"]);

      // Each answer is new JSON, shared with the previous one the way the two queries share it.
      const sameTerms = replaceEqualDeep(terms, structuredClone(terms));
      const second = shareLiveRows(first, answer({ a: "Bash", b: "Read", c: "Bash" }).map((r) => ({ ...r, since_secs: 20 })));
      rerender(tree(sameTerms, second));
      expect(rendered()).toEqual(["b"]);
      expect(headline("b")).toBe("Last tool started: Read");

      rerender(tree(sameTerms, shareLiveRows(second, structuredClone(second))));
      expect(rendered()).toEqual([]);
    });

    it("a rename or a pin, which no poll carries, renders the row it belongs to", () => {
      m.peek.mockClear();
      const live = answer({ a: "Bash", b: "Bash", c: "Bash" });
      const { rerender } = render(tree(terms, live));
      rendered();
      rerender(tree(terms, live, { labels: { c: "Renamed" }, pins: new Set() }));
      expect(rendered()).toEqual(["c"]);
      expect(screen.getByRole("link", { name: /^Renamed/ })).toBeTruthy();
      rerender(tree(terms, live, { labels: { c: "Renamed" }, pins: new Set(["a"]) }));
      expect(rendered()).toEqual(["a"]);
      expect(document.querySelector('[data-term="a"] .kb-hub__pinmark')).not.toBeNull();
    });
  });
});
