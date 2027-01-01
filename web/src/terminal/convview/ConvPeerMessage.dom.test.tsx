// @vitest-environment jsdom
// PEERMSG - a message between two sessions: one line that opens, plain text, and a link only to a session kb is sure of.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Item } from "../../api/generated/Item";
import { ItemLine } from "../../components/reader/LiveTailPanel";
import { ConvPhoneContext } from "./ConvIcon";
import { ConvViewList } from "./ConvViewList";
import { DEFAULT_KIND_STATES, groupTurns } from "./convKinds";
import { EMPTY_CTX } from "./convLinks";
import { mkTurn } from "./convTurnsFixture.testutil";

const ID = "11111111-2222-4333-8444-555555555555";
const message = (over: Partial<Extract<Item, { item: "PeerMessage" }>> = {}): Item => ({
  item: "PeerMessage",
  sent: false,
  name: "Garden path",
  text: "The path is open.\n<img src=x> **now**",
  at: "2026-01-02T10:05:00.000Z",
  msg_id: ID,
  ...over,
});

let other: { session_id: string; title: string } | null = null;
const asked: unknown[] = [];

beforeEach(() => {
  other = null;
  asked.length = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      asked.push([new URL(url, "http://x").pathname, JSON.parse(String(init.body))]);
      return { ok: true, status: 200, json: async () => ({ session: other }) };
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function show(el: ReactElement): void {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>{el}</MemoryRouter>
    </QueryClientProvider>,
  );
}

function talk(items: Item[], phone = false): void {
  const turns = [mkTurn(0), mkTurn(1, { role: "assistant", items })];
  show(
    <ConvPhoneContext.Provider value={phone}>
      <ConvViewList
        blocks={groupTurns(turns).blocks}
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
    </ConvPhoneContext.Provider>,
  );
}

describe("in a conversation", () => {
  it("is one line; a press shows the whole text, as text, and the way to the other session", async () => {
    other = { session_id: "sid-path", title: "Open the path" };
    talk([message()]);
    const line = screen.getByTestId("convview-fold");
    expect(line.textContent).toContain("Message from Garden path: The path is open.");
    expect(asked).toEqual([]);

    fireEvent.click(line);
    const opened = screen.getAllByTestId("convview-item").at(-1)!;
    expect(opened.getAttribute("data-kb-kind")).toBe("peer");
    expect(opened.textContent).toContain("<img src=x> **now**");
    expect(opened.querySelector("img, strong")).toBeNull();
    const link = await screen.findByTestId("peer-open");
    expect(link.getAttribute("href")).toBe("/sessions/sid-path");
    expect(asked).toEqual([["/api/sessions/other-end", { msg_id: ID, sent: false, at_unix: 1_767_348_300, name: "Garden path" }]]);

    fireEvent.click(screen.getByTestId("convview-itemfold"));
    expect(screen.getByTestId("convview-fold").textContent).toContain("Message from Garden path");
  });

  it("has no link when kb does not know the other session, and asks nothing without an id", async () => {
    talk([message(), message({ sent: true, name: null, msg_id: null })]);
    for (const line of screen.getAllByTestId("convview-fold")) fireEvent.click(line);
    await waitFor(() => expect(asked).toHaveLength(1));
    expect(screen.queryByTestId("peer-open")).toBeNull();
    expect(screen.getByText("Message to another session")).toBeTruthy();
  });

  it("keeps its own line on the phone, between the steps", () => {
    const step: Item = { item: "KbCommand", verb: "find", args: "x", result_view: null };
    talk([step, step, message(), step, step], true);
    const lines = screen.getAllByTestId("convview-fold").map((l) => l.textContent);
    expect(lines).toHaveLength(3);
    expect(lines[1]).toContain("Message from Garden path");
  });
});

describe("in the live tail", () => {
  it("is one line that opens to the whole text and the link", async () => {
    other = { session_id: "sid-path", title: "Open the path" };
    show(<ItemLine item={message({ sent: true })} />);
    const box = document.querySelector("details") as HTMLDetailsElement;
    expect(box.textContent).toContain("Message to Garden path");
    expect(asked).toEqual([]);
    box.open = true;
    fireEvent(box, new Event("toggle"));
    expect((await screen.findByTestId("peer-open")).getAttribute("href")).toBe("/sessions/sid-path");
    expect(box.querySelector(".kb-livetail__prose")?.textContent).toContain("**now**");
  });
});
