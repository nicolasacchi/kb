// @vitest-environment jsdom
// A conversation that was found: the same row for Claude Code and for omp, and its one way to go on.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import type { FoundConversation } from "../../api/generated/FoundConversation";

const m = vi.hoisted(() => ({ identity: null as { terminal_admitted: boolean } | null }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));

import ConversationCard, { AboutCard } from "./ConversationCard";

const LINES = [
  { who: "agent", turn: "t-000000000001", at_unix: 1_700_000_000, text: "It was the disk, not the net." },
  { who: "you", turn: "t-000000000002", at_unix: 1_700_000_000, text: "is the disk full" },
  { who: "tool", turn: "t-000000000003", at_unix: 1_699_000_000, text: "disk 98%" },
];
const talk = (more: object = {}) =>
  ({
    session_id: "sid-1",
    kb: "sessions",
    title: "The slow search",
    project: "kb",
    harness: "claude",
    at_unix: 1_700_000_000,
    ended_unix: 1_700_000_000,
    how: "message",
    lines: LINES,
    ...more,
  }) as unknown as FoundConversation;
type Lines = "one" | "folded" | "all";
const show = (t: FoundConversation, lines?: Lines) =>
  render(
    <MemoryRouter>
      <ConversationCard talk={t} lines={lines} query="disk" nowMs={1_700_100_000_000} />
    </MemoryRouter>,
  );
const hrefs = () => screen.getAllByRole("link").map((l) => l.getAttribute("href"));

afterEach(() => {
  cleanup();
  m.identity = null;
});

describe("ConversationCard", () => {
  it("opens at its best line, which says who said it", () => {
    show(talk(), "one");
    expect(hrefs()).toEqual(["/sessions/sid-1#t-000000000001"]);
    expect(document.querySelector(".kb-search-card__snippet")?.textContent).toBe("agent: It was the disk, not the net.");
    expect(document.querySelector("mark")?.textContent).toBe("disk");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("each further line opens its own message", () => {
    show(talk());
    expect(hrefs()).toEqual(["/sessions/sid-1#t-000000000001", "/sessions/sid-1#t-000000000002", "/sessions/sid-1#t-000000000003"]);
    expect(screen.getByRole("link", { name: /^you: is the disk full/ })).toBeTruthy();
  });

  it("on a phone the further lines wait behind one button and open in place", () => {
    show(talk(), "folded");
    expect(screen.getAllByRole("link")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "2 more lines" }));
    expect(screen.getAllByRole("link")).toHaveLength(3);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("one that was not read in time says so, and opens at its start", () => {
    show(talk({ lines: [], how: null }));
    expect(screen.getByText("Not read in time. It may hold these words.")).toBeTruthy();
    expect(hrefs()).toEqual(["/sessions/sid-1"]);
  });

  it("opens it with the way back to this very search", () => {
    const Page = () => <output data-testid="page">{JSON.stringify(useLocation().state)}</output>;
    render(
      <MemoryRouter initialEntries={["/search?q=disk&kb=notes"]}>
        <Routes>
          <Route path="/search" element={<ConversationCard talk={talk()} query="disk" nowMs={1_700_100_000_000} />} />
          <Route path="/sessions/:sid" element={<Page />} />
        </Routes>
      </MemoryRouter>,
    );
    fireEvent.click(screen.getByRole("link", { name: "Open the conversation The slow search" }));
    expect(JSON.parse(screen.getByTestId("page").textContent ?? "")).toEqual({ from: "/search?q=disk&kb=notes" });
  });

  it("names the tool in both cases", () => {
    show(talk());
    expect(document.querySelector(".kb-search-card__facts")?.textContent).toContain("Claude");
    cleanup();
    show(talk({ harness: "omp" }));
    expect(document.querySelector(".kb-search-card__facts")?.textContent?.toLowerCase()).toContain("omp");
  });

  it("offers to go on only to who may use a terminal", () => {
    show(talk());
    expect(screen.queryByTestId("continue-in-terminal")).toBeNull();
    cleanup();
    m.identity = { terminal_admitted: true };
    show(talk());
    expect(screen.getByTestId("continue-in-terminal").textContent).toBe("Go on");
  });

  it("a line the conversation went back from says so", () => {
    show(talk({ lines: [{ ...LINES[1], left_behind: true }, LINES[2]] }));
    expect(document.querySelector(".kb-search-card__snippet")?.textContent).toBe("you · left behind: is the disk full");
    expect(document.querySelector(".kb-search-card__line")?.textContent).toMatch(/^tool: disk 98%/);
  });

  it("a line of a helper has the helper's name in front, never 'you'", () => {
    show(talk({ lines: [{ ...LINES[1], helper: "find the cause", helper_session: "sid-2" }] }));
    expect(document.querySelector(".kb-search-card__snippet")?.textContent).toBe("find the cause: is the disk full");
    expect(hrefs()).toEqual(["/sessions/sid-2#t-000000000002"]);
  });
});

describe("AboutCard", () => {
  it("opens the conversation, at no message: none holds the words", () => {
    render(
      <MemoryRouter>
        <AboutCard
          about={{ session_id: "sid-3", kb: "sessions", title: "The shed", project: "kb", harness: "omp", at_unix: 1_700_000_000, text: "Which paint lasts." }}
          query="disk"
          nowMs={1_700_100_000_000}
        />
      </MemoryRouter>,
    );
    expect(screen.getByRole("link", { name: "Open the conversation The shed" }).getAttribute("href")).toBe("/sessions/sid-3");
  });
});
