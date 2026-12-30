// @vitest-environment jsdom
// SNOOZE - the row action, the chip and Unsnooze as a session's page shows them; names; keyboard.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import SnoozeControl, { SessionSnooze } from "./SnoozeControl";
import { __resetSnoozes, peekSnoozes } from "../lib/snoozeStore";
import type { LiveStatusRow } from "../api/sessions";

const m = vi.hoisted(() => ({ rows: [] as unknown[] }));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: m.rows }) }));

const NOW_SECS = 1_800_000_000;

function row(o: Partial<LiveStatusRow> & Pick<LiveStatusRow, "session_id">): LiveStatusRow {
  return {
    harness: "claude",
    holder: "human",
    state: "waiting",
    source: "hook",
    confidence: "observed",
    since_unix: NOW_SECS - 60,
    since_secs: 60,
    resume: `claude -r ${o.session_id}`,
    blocked: false,
    project: "demo",
    ...o,
  } as LiveStatusRow;
}

beforeEach(() => {
  localStorage.clear();
  __resetSnoozes();
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  __resetSnoozes();
});

function show(rows: LiveStatusRow[]) {
  return render(
    <>
      {rows.map((r) => (
        <SnoozeControl key={r.session_id} row={r} />
      ))}
    </>,
  );
}

const CHIP = /^snoozed until (tomorrow )?\d{2}:\d{2}$/;

describe("SnoozeControl", () => {
  it("a waiting row has a named Snooze button; a working or finished row has none", () => {
    show([
      row({ session_id: "w1" }),
      row({ session_id: "k1", state: "working", holder: "agent", project: "busy" }),
      row({ session_id: "f1", state: "finished", project: "done" }),
    ]);
    expect(screen.getAllByTestId("nowf-snooze")).toHaveLength(1);
    expect(screen.getByRole("button", { name: "Snooze demo" })).toBeTruthy();
  });

  it("opens a menu of the four presets and closes on Escape, returning focus to the button", () => {
    show([row({ session_id: "w1" })]);
    const btn = screen.getByRole("button", { name: "Snooze demo" });
    expect(btn.getAttribute("aria-haspopup")).toBe("menu");
    fireEvent.click(btn);
    const menu = screen.getByRole("menu", { name: "Snooze demo for" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "15 minutes",
      "1 hour",
      "Until tomorrow morning",
      "Until it changes",
    ]);
    fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(btn);
  });

  it("snoozing leaves a 'snoozed until' chip and an Unsnooze button that clears it", () => {
    show([row({ session_id: "w1" })]);
    fireEvent.click(screen.getByRole("button", { name: "Snooze demo" }));
    fireEvent.click(screen.getByTestId("nowf-snooze-15m"));
    expect(peekSnoozes().map((e) => e.sid)).toEqual(["w1"]);
    expect(screen.getByTestId("nowf-snoozed").textContent).toMatch(CHIP);
    expect(screen.queryByTestId("nowf-snooze")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Unsnooze demo" }));
    expect(peekSnoozes()).toEqual([]);
    expect(screen.queryByTestId("nowf-snoozed")).toBeNull();
    expect(screen.getByRole("button", { name: "Snooze demo" })).toBeTruthy();
  });

  it("'Until it changes' says so in the chip", () => {
    show([row({ session_id: "w1" })]);
    fireEvent.click(screen.getByRole("button", { name: "Snooze demo" }));
    fireEvent.click(screen.getByTestId("nowf-snooze-change"));
    expect(screen.getByTestId("nowf-snoozed").textContent).toBe("snoozed until it changes");
  });

  it("a blocked row can be snoozed too", () => {
    show([row({ session_id: "b1", state: "working", holder: "agent", blocked: true, blocked_since_unix: NOW_SECS - 30 })]);
    expect(screen.getByRole("button", { name: "Snooze demo" })).toBeTruthy();
  });
});

describe("SessionSnooze", () => {
  it("finds the session's own live row, and is nothing without one", () => {
    m.rows = [row({ session_id: "w1" })];
    render(<SessionSnooze sid="w1" />);
    fireEvent.click(screen.getByTestId("nowf-snooze"));
    fireEvent.click(screen.getByTestId("nowf-snooze-1h"));
    expect(screen.getByTestId("nowf-snoozed").textContent).toMatch(CHIP);
    fireEvent.click(screen.getByTestId("nowf-unsnooze"));
    expect(screen.queryByTestId("nowf-snoozed")).toBeNull();
    cleanup();
    expect(render(<SessionSnooze sid="other" />).container.innerHTML).toBe("");
  });
});
