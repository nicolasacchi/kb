// @vitest-environment jsdom
//
// TERMUI — the focus hand-off from a Terminals-page row to the same terminal in
// the page that opens, against a bare document.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { focusOpenedTerminal } from "./focusOpened";

/** One row of the opened page's left column. */
function entry(id: string): HTMLAnchorElement {
  const a = document.createElement("a");
  a.href = `/terminals/${id}`;
  a.setAttribute("data-switch-row", "");
  a.dataset.term = id;
  return a;
}
/** MutationObserver callbacks are microtasks. */
const observed = (): Promise<void> => Promise.resolve();

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  // Ends any wait a test left open.
  vi.runOnlyPendingTimers();
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe("focusOpenedTerminal", () => {
  it("focuses the terminal's list row once the opened page shows it", async () => {
    focusOpenedTerminal("t1");
    expect(document.activeElement).toBe(document.body);
    const other = entry("t2");
    const mine = entry("t1");
    document.body.append(other, mine);
    await observed();
    expect(document.activeElement).toBe(mine);
  });

  it("waits through unrelated changes and never focuses another terminal's entry", async () => {
    focusOpenedTerminal("t1");
    document.body.append(document.createElement("div"), entry("t2"));
    await observed();
    expect(document.activeElement).toBe(document.body);
    const mine = entry("t1");
    document.body.append(mine);
    await observed();
    expect(document.activeElement).toBe(mine);
  });

  it("takes nothing from a reader who already put focus somewhere", async () => {
    const button = document.createElement("button");
    document.body.append(button);
    focusOpenedTerminal("t1");
    button.focus();
    const mine = entry("t1");
    document.body.append(mine);
    await observed();
    expect(document.activeElement).toBe(button);
    // And it is over: a later change does not move the focus either.
    button.blur();
    document.body.append(document.createElement("div"));
    await observed();
    expect(document.activeElement).toBe(document.body);
  });

  it("gives up after a few seconds: a column that shows later is left alone", async () => {
    focusOpenedTerminal("t1");
    vi.advanceTimersByTime(4000);
    const mine = entry("t1");
    document.body.append(mine);
    await observed();
    expect(document.activeElement).toBe(document.body);
  });

  it("a second activation replaces the first wait", async () => {
    focusOpenedTerminal("t1");
    focusOpenedTerminal("t2");
    const first = entry("t1");
    document.body.append(first);
    await observed();
    expect(document.activeElement).toBe(document.body);
    const second = entry("t2");
    document.body.append(second);
    await observed();
    expect(document.activeElement).toBe(second);
  });
});
