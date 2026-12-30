// @vitest-environment jsdom
// A conversation that was found: the same row for Claude Code and for omp, and its one way to go on.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { RecollectSessionOut } from "../../api/generated/RecollectSessionOut";

const m = vi.hoisted(() => ({ identity: null as { terminal_admitted: boolean } | null }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));

import ConversationCard from "./ConversationCard";

const talk = (more: object = {}) =>
  ({
    session_id: "sid-1",
    kb: "sessions",
    display_name: "The slow search",
    started_at: 1_700_000_000,
    harness: "claude",
    project: "kb",
    first_user_prompt: "why is the search slow",
    summary: "They measured **every** corpus and found the disk.",
    ...more,
  }) as unknown as RecollectSessionOut;
const show = (s: RecollectSessionOut, query = "disk") =>
  render(
    <MemoryRouter>
      <ConversationCard session={s} query={query} nowMs={1_700_100_000_000} />
    </MemoryRouter>,
  );

afterEach(() => {
  cleanup();
  m.identity = null;
});

describe("ConversationCard", () => {
  it("leads to the conversation's page and shows the text the words are in", () => {
    show(talk());
    expect(screen.getByRole("link", { name: "Open the conversation The slow search" }).getAttribute("href")).toBe("/sessions/sid-1");
    expect(document.querySelector(".kb-search-card__snippet")?.textContent).toContain("found the disk");
    expect(document.querySelector("mark")?.textContent).toBe("disk");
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

  it("says when the words are of its helper", () => {
    show(talk({ helper_name: "find the cause" }));
    expect(screen.getByText("found in its helper find the cause")).toBeTruthy();
  });
});
