// @vitest-environment jsdom
// What the panel's tabs with two lists share: the switch, what is new, and a list that stands still while he reads.
import { useState, type ReactElement } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ListSwitch, NewDot, NewLine, SwitchedList } from "./ListSwitch";
import { listLeft, markSeen, moveSeen, rememberList, seenAt, useNewRows } from "./seenRows";

interface Row {
  id: string;
  at: number;
  word?: string;
}
const keyOf = (r: Row): string => r.id;
const atOf = (r: Row): number => r.at;
const T0 = 1_000_000;

beforeEach(() => {
  localStorage.clear();
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(T0);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function Tab({ rows, start = "one" }: { rows: Row[] | undefined; start?: "one" | "two" }): ReactElement {
  const [list, setList] = useState<"one" | "two">(start);
  const news = useNewRows({ topic: "t", termId: "term1", rows, keyOf, atOf, shown: list === "one" });
  return (
    <>
      <ListSwitch idBase="x" label="Lists" active={list} onChoose={setList} choices={[{ id: "one", label: "For you", fresh: news.fresh }, { id: "two", label: "You sent", total: 5 }]} />
      <SwitchedList idBase="x" active={list}>
        {list === "one" ? (
          <>
            <NewLine waiting={news.waiting} onShow={news.show}>
              Newest first
            </NewLine>
            <ul>
              {news.rows.map((r) => (
                <li key={r.id}>
                  {news.isNew(r) ? <NewDot /> : null}
                  {r.word ?? r.id}
                </li>
              ))}
            </ul>
          </>
        ) : (
          "other"
        )}
      </SwitchedList>
    </>
  );
}
const items = (): string[] => screen.queryAllByRole("listitem").map((l) => (l.querySelector('[aria-label="New"]') ? "*" : "") + (l.textContent ?? ""));
const names = (): (string | null)[] => screen.getAllByRole("tab").map((t) => t.getAttribute("aria-label"));

describe("the switch", () => {
  it("names its lists with their numbers, and the arrows move between them", () => {
    render(<Tab rows={[]} />);
    expect(names()).toEqual(["For you", "You sent, 5"]);
    const [one, two] = screen.getAllByRole("tab");
    one.focus();
    fireEvent.keyDown(one, { key: "ArrowRight" });
    expect(document.activeElement).toBe(two);
    expect(two.getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tabpanel").getAttribute("aria-labelledby")).toBe(two.id);
    expect([one.tabIndex, two.tabIndex]).toEqual([-1, 0]);
    // With a modifier it is somebody else's key.
    fireEvent.keyDown(two, { key: "ArrowLeft", altKey: true });
    expect(two.getAttribute("aria-selected")).toBe("true");
  });

  it("keeps the place of the number while there is none, and says 99+ for many", () => {
    const { container, rerender } = render(<ListSwitch idBase="x" label="Lists" active="a" onChoose={() => {}} choices={[{ id: "a", label: "A", fresh: 0 }]} />);
    expect(container.querySelector(".kb-rlist__num")?.textContent).toBe("");
    rerender(<ListSwitch idBase="x" label="Lists" active="a" onChoose={() => {}} choices={[{ id: "a", label: "A", fresh: 120 }]} />);
    expect(container.querySelector(".kb-rlist__num")?.textContent).toBe("99+");
    expect(screen.getByRole("tab").getAttribute("aria-label")).toBe("A, 120 new");
  });
});

describe("what is new", () => {
  it("nothing from before this browser kept it is new", () => {
    render(<Tab start="two" rows={[{ id: "old", at: T0 - 1 }]} />);
    expect(names()[0]).toBe("For you");
  });

  it("the number goes when the list was on the page, the dots stay until he leaves the tab", () => {
    seenAt("t", "term1");
    const rows = [{ id: "b", at: T0 + 2 }, { id: "a", at: T0 + 1 }, { id: "old", at: T0 - 5 }];
    const first = render(<Tab start="two" rows={rows} />);
    expect(names()[0]).toBe("For you, 2 new");
    fireEvent.click(screen.getAllByRole("tab")[0]);
    expect(items()).toEqual(["*b", "*a", "old"]);
    expect(names()[0]).toBe("For you");
    fireEvent.click(screen.getAllByRole("tab")[1]);
    fireEvent.click(screen.getAllByRole("tab")[0]);
    expect(items()).toEqual(["*b", "*a", "old"]);
    first.unmount();
    render(<Tab rows={rows} />);
    expect(items()).toEqual(["b", "a", "old"]);
  });

  it("while he looks nothing moves: what comes waits, what changes changes in place, what is gone stays", () => {
    const view = render(<Tab rows={[{ id: "a", at: 1 }, { id: "b", at: 2 }]} />);
    view.rerender(<Tab rows={[{ id: "c", at: T0 + 9 }, { id: "a", at: 1, word: "a changed" }]} />);
    expect(items()).toEqual(["a changed", "b"]);
    expect(names()[0]).toBe("For you, 1 new");
    expect(seenAt("t", "term1")).toBe(T0);
    fireEvent.click(screen.getByRole("button", { name: "1 new. Show" }));
    expect(items()).toEqual(["*c", "a changed"]);
    expect(names()[0]).toBe("For you");
    expect(seenAt("t", "term1")).toBe(T0 + 9);
  });

  it("the first rows of an empty list come in by themselves", () => {
    const view = render(<Tab rows={undefined} />);
    view.rerender(<Tab rows={[]} />);
    view.rerender(<Tab rows={[{ id: "a", at: T0 + 1 }]} />);
    expect(items()).toEqual(["*a"]);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("a page nobody can look at has seen nothing", () => {
    const state = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    render(<Tab rows={[{ id: "a", at: T0 + 1 }]} />);
    expect(seenAt("t", "term1")).toBe(T0);
    state.mockReturnValue("visible");
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(seenAt("t", "term1")).toBe(T0 + 1);
    state.mockRestore();
  });
});

describe("what is kept", () => {
  it("a mark never goes back, and a restarted terminal has what the old one had", () => {
    markSeen("t", "term1", T0 + 5);
    markSeen("t", "term1", T0 + 3);
    rememberList("files", "term1", "sent");
    moveSeen("term1", "term2");
    expect(seenAt("t", "term2")).toBe(T0 + 5);
    expect(listLeft("files", "term2")).toBe("sent");
    expect(listLeft("files", "term3")).toBeNull();
  });

  it("without storage nothing is new", () => {
    const get = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("no storage");
    });
    render(<Tab start="two" rows={[{ id: "a", at: T0 + 1 }]} />);
    expect(names()[0]).toBe("For you");
    get.mockRestore();
  });
});
