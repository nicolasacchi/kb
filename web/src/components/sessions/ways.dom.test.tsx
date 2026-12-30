// @vitest-environment jsdom
// The parts that show how sessions belong together: the second line of a row, the block of a page, a found way.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const m = vi.hoisted(() => ({ admitted: false, terms: [] as unknown[] }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: m.admitted }) }));
vi.mock("../../terminal/useTerms", () => ({ termsQueryOptions: { queryKey: ["terms"], queryFn: async () => m.terms, staleTime: Infinity } }));

import type { WayPoint } from "../../api/generated/WayPoint";
import { mkWay, ORIGIN_WORDS } from "../../lib/sessionWays.testutil";
import { ConvWayLine } from "../../terminal/convview/ConvWayLine";
import { mkTerm } from "../../terminal/hub/switchTestKit";
import { FoundWays } from "./FoundWays";
import { WaysBlock, wayRows, type WaysOf } from "./WaysBlock";
import { WaysLine } from "./WaysLine";

function show(el: ReactElement): void {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  qc.setQueryData(["terms"], m.terms);
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>{el}</MemoryRouter>
    </QueryClientProvider>,
  );
}
const block = (of: Partial<WaysOf>): void => show(<WaysBlock of={{ harness: "claude", ...of }} nowMs={2_000_000} />);

beforeEach(() => {
  m.admitted = false;
  m.terms = [];
});
afterEach(cleanup);

describe("one made-up conversation", () => {
  it("has the same words in every place", () => {
    show(<WaysLine origin={mkWay()} />);
    expect(screen.getByTestId("ways-line").textContent).toBe(ORIGIN_WORDS);
    cleanup();
    block({ origin: mkWay() });
    expect(screen.getByTestId("ways-this").textContent?.toLowerCase()).toContain(ORIGIN_WORDS.toLowerCase());
    cleanup();
    show(<FoundWays ways={[{ session_id: "s-2", display_name: "Reader fonts, way 2", origin: mkWay() }]} hit={(t) => t} door={(to) => ({ to, state: { from: "/search" }, onClick: () => {} })} />);
    expect(screen.getByTestId("found-way").textContent).toContain(ORIGIN_WORDS);
  });
});

describe("the second line of a row", () => {
  it("leads to the session, and to its terminal where it runs in one", () => {
    show(<WaysLine origin={mkWay()} />);
    expect(screen.getByTestId("ways-open").getAttribute("href")).toBe("/sessions/s-first");
    cleanup();
    m.admitted = true;
    m.terms = [mkTerm("t9", { session_id: "s-first" })];
    show(<WaysLine origin={mkWay()} />);
    expect(screen.getByTestId("ways-open").getAttribute("href")).toContain("t9");
  });

  it("after a step back it is a sentence, and the earlier way is the link", () => {
    show(<WaysLine origin={mkWay({ kind: "back" })} />);
    expect(screen.getByTestId("ways-line").textContent).toContain("Went back to before message 12");
    expect(screen.getByTestId("ways-open").textContent).toBe("Earlier way");
  });

  it("is no link when the other side is gone", () => {
    show(<WaysLine origin={mkWay({ captured: false })} />);
    expect(screen.getByTestId("ways-line").textContent).toContain("The other way is no longer saved");
    expect(screen.queryByRole("link")).toBeNull();
  });
});

describe("the block of a page", () => {
  it("is not there for a session that stands alone", () => {
    block({});
    expect(screen.queryByTestId("ways-block")).toBeNull();
  });

  it("does not say which of two that begin the same came first", () => {
    block({ origin: mkWay({ kind: "same" }) });
    expect(screen.getByTestId("ways-item").textContent).toBe("Reader fontssame beginning");
  });

  it("names five sessions and says how many more there are", () => {
    block({ ways: Array.from({ length: 7 }, (_, i) => mkWay({ session_id: `s-${i}`, title: `Way ${i}` })) });
    expect(screen.getAllByTestId("ways-item")).toHaveLength(5);
    fireEvent.click(screen.getByRole("button", { name: "and 2 more" }));
    expect(screen.getAllByTestId("ways-item")).toHaveLength(7);
    expect(screen.queryByTestId("ways-rest")).toBeNull();
  });

  it("a side question is folded and is none of the ways", () => {
    block({ ways: [mkWay({ session_id: "q", kind: "question", title: "What is a serif" })] });
    const folded = screen.getByTestId<HTMLDetailsElement>("ways-questions");
    expect(folded.open).toBe(false);
    expect(folded.querySelector("summary")?.textContent).toBe("1 side question");
    expect(wayRows({ harness: "claude", ways: [mkWay({ kind: "question" })] })).toEqual([]);
  });

  it("says what is not known, not saved, and gone, with a link only where there is something to open", () => {
    m.admitted = true;
    block({
      ways: [
        mkWay({ session_id: "s-a", title: "A", left_at: {} }),
        mkWay({ session_id: undefined, title: undefined, term: "t5", captured: false }),
        mkWay({ session_id: "s-c", title: "C", captured: false }),
      ],
    });
    const [unknown, waiting, gone] = screen.getAllByTestId("ways-item");
    expect(unknown.textContent).toContain("point not known");
    expect(waiting.textContent).toContain("not saved yet");
    expect(within(waiting).getByRole("link").getAttribute("href")).toContain("t5");
    expect(gone.textContent).toContain("The other way is no longer saved");
    expect(within(gone).queryByRole("link")).toBeNull();
  });

  it("says what it shares, and the files changed in both ways with their names behind a press", () => {
    block({ origin: mkWay(), shared: { session_id: "s-first", title: "Reader fonts", answers: 87 }, changed_in_both: ["a.css", "b.css"] });
    expect(screen.getByTestId("ways-shared").textContent).toBe('Includes 87 answers shared with "Reader fonts".');
    const both = screen.getByTestId<HTMLDetailsElement>("ways-both");
    expect(both.open).toBe(false);
    expect(both.querySelector("summary")?.textContent).toBe("2 files changed in both ways");
    expect(both.textContent).toContain("b.css");
    expect(both.textContent).toContain("Changes made by commands are not counted.");
  });

  it("one that the tool made is not told as the reader's", () => {
    show(<WaysBlock of={{ harness: "omp", origin: mkWay({ by: "tool" }) }} nowMs={2_000_000} />);
    expect(screen.getByTestId("ways-this").textContent).toContain("Made by omp's own command.");
    expect(screen.getByTestId("ways-this").textContent).not.toContain("you");
  });
});

describe("the line in a conversation", () => {
  const point = (o: Parameters<typeof mkWay>[0] = {}, origin = false): WayPoint => ({ turn_id: "t1", origin, way: mkWay(o) });
  const line = (points: WayPoint[], open = false): void => show(<ConvWayLine line={{ key: "ways:t1", points }} open={open} onShow={() => {}} />);

  it("one press goes to the other way", () => {
    line([point({ session_id: "s-2", title: "Reader fonts, way 2" })]);
    expect(screen.getByTestId("convview-way").textContent).toBe('Another way starts here: "Reader fonts, way 2"Open');
    expect(screen.getByTestId("convview-way-open").getAttribute("href")).toBe("/sessions/s-2");
  });

  it("several of one place are one line until they are shown", () => {
    const three = ["a", "b", "c"].map((id) => point({ session_id: id, title: id }));
    line(three);
    expect(screen.queryAllByTestId("convview-way")).toHaveLength(0);
    expect(screen.getByTestId("convview-ways").textContent).toBe("3 other ways start hereShow");
    cleanup();
    line(three, true);
    expect(screen.getAllByTestId("convview-way")).toHaveLength(3);
    expect(screen.getByTestId("convview-ways-show").getAttribute("aria-expanded")).toBe("true");
  });

  it("one that is not saved yet goes to its terminal, one that is gone has no button", () => {
    m.admitted = true;
    line([point({ session_id: undefined, title: undefined, term: "t7", captured: false })]);
    expect(screen.getByTestId("convview-way").textContent).toContain("not saved yet");
    expect(screen.getByTestId("convview-way-open").getAttribute("href")).toContain("t7");
    cleanup();
    line([point({ captured: false }, true)]);
    expect(screen.getByTestId("convview-way").textContent).toContain("The other way is no longer saved");
    expect(screen.queryByTestId("convview-way-open")).toBeNull();
  });
});
