// @vitest-environment jsdom
// SNOOZE - the row action, the chip and Unsnooze on the Now band and the folder row; names; keyboard.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import LiveSessionRow from "./LiveSessionRow";
import LiveSessionsNowBand from "./LiveSessionsNowBand";
import { conversationKey } from "../hooks/useConversation";
import { NOW_VIEW_KEY } from "../lib/nowViewPref";
import { __resetSnoozes, peekSnoozes } from "../lib/snoozeStore";
import type { ConversationResult, LiveStatusRow } from "../api/sessions";

const NOW_SECS = 1_800_000_000;
const NOW_MS = NOW_SECS * 1000;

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
  localStorage.setItem(NOW_VIEW_KEY, "state");
  __resetSnoozes();
});
afterEach(() => {
  cleanup();
  localStorage.clear();
  __resetSnoozes();
});

function band(rows: LiveStatusRow[]) {
  return render(
    <MemoryRouter>
      <LiveSessionsNowBand rows={rows} now={NOW_MS} />
    </MemoryRouter>,
  );
}

function folderRow(r: LiveStatusRow) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  qc.setQueryData(conversationKey(r.session_id), { kind: "none" } as ConversationResult);
  return render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <ol>
          <LiveSessionRow row={r} now={NOW_MS} terminalAdmitted={false} phone={false} />
        </ol>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const CHIP = /^snoozed until (tomorrow )?\d{2}:\d{2}$/;

describe("SnoozeControl on the Now band", () => {
  it("a waiting row has a named Snooze button; a working or finished row has none", () => {
    band([
      row({ session_id: "w1" }),
      row({ session_id: "k1", state: "working", holder: "agent", project: "busy" }),
      row({ session_id: "f1", state: "finished", project: "done" }),
    ]);
    expect(screen.getAllByTestId("nowf-snooze")).toHaveLength(1);
    expect(screen.getByRole("button", { name: "Snooze demo" })).toBeTruthy();
  });

  it("opens a menu of the four presets and closes on Escape, returning focus to the button", () => {
    band([row({ session_id: "w1" })]);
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

  it("snoozing keeps the row listed with a 'snoozed until' chip and an Unsnooze button that clears it", () => {
    band([row({ session_id: "w1" })]);
    fireEvent.click(screen.getByRole("button", { name: "Snooze demo" }));
    fireEvent.click(screen.getByTestId("nowf-snooze-15m"));
    expect(peekSnoozes().map((e) => e.sid)).toEqual(["w1"]);
    expect(screen.getAllByTestId("now-row")).toHaveLength(1);
    expect(screen.getByTestId("nowf-snoozed").textContent).toMatch(CHIP);
    expect(screen.queryByTestId("nowf-snooze")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Unsnooze demo" }));
    expect(peekSnoozes()).toEqual([]);
    expect(screen.queryByTestId("nowf-snoozed")).toBeNull();
    expect(screen.getByRole("button", { name: "Snooze demo" })).toBeTruthy();
  });

  it("'Until it changes' says so in the chip", () => {
    band([row({ session_id: "w1" })]);
    fireEvent.click(screen.getByRole("button", { name: "Snooze demo" }));
    fireEvent.click(screen.getByTestId("nowf-snooze-change"));
    expect(screen.getByTestId("nowf-snoozed").textContent).toBe("snoozed until it changes");
  });

  it("a blocked row can be snoozed too", () => {
    band([row({ session_id: "b1", state: "working", holder: "agent", blocked: true, blocked_since_unix: NOW_SECS - 30 })]);
    expect(screen.getByRole("button", { name: "Snooze demo" })).toBeTruthy();
  });
});

describe("SnoozeControl on the folder row", () => {
  it("snooze, chip and unsnooze work on the By folder row as well", () => {
    folderRow(row({ session_id: "w1" }));
    fireEvent.click(screen.getByTestId("nowf-snooze"));
    fireEvent.click(screen.getByTestId("nowf-snooze-1h"));
    expect(screen.getByTestId("nowf-row")).toBeTruthy();
    expect(screen.getByTestId("nowf-snoozed").textContent).toMatch(CHIP);
    fireEvent.click(screen.getByTestId("nowf-unsnooze"));
    expect(screen.queryByTestId("nowf-snoozed")).toBeNull();
  });

  it("a finished row has no Snooze button", () => {
    folderRow(row({ session_id: "f1", state: "finished" }));
    expect(screen.queryByTestId("nowf-snooze")).toBeNull();
  });
});
