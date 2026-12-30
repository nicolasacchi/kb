// @vitest-environment jsdom
// The quiet line of a terminal whose tool went to another way by its own command.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => null }));

import type { TermRow } from "../api/terms";
import { mkWay } from "../lib/sessionWays.testutil";
import { mkTerm } from "./hub/switchTestKit";
import { SwitchedWay } from "./SwitchedWay";

const byTool = mkWay({ by: "tool", at_unix: 2_000 });
const mount = (term: TermRow | undefined): void => {
  cleanup();
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter>
        <SwitchedWay term={term} place="over" />
      </MemoryRouter>
    </QueryClientProvider>,
  );
};
const line = (): HTMLElement | null => screen.queryByTestId("switched-way");

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("SwitchedWay", () => {
  it.each(["claude", "omp"])("says where the first one is, the same for %s", (harness) => {
    mount(mkTerm("a", { harness, origin: byTool }));
    expect(screen.getByRole("status").textContent).toBe("This is now another way. The first one is here.");
    expect(screen.getByTestId("switched-way-open").getAttribute("href")).toBe("/sessions/s-first");
  });

  it("in a terminal that was opened with the first one, though the copy has older times", () => {
    const origin = { ...byTool, at_unix: 999 };
    mount(mkTerm("a", { resume_sid: "s-first", session_id: "s-2", origin }));
    expect(line()).not.toBeNull();
    mount(mkTerm("a", { resume_sid: "s-2", session_id: "s-2", origin }));
    expect(line()).toBeNull();
  });

  it("stays closed for this session once it is closed", () => {
    mount(mkTerm("a", { session_id: "s-2", origin: byTool }));
    fireEvent.click(screen.getByRole("button", { name: "Close this line" }));
    expect(line()).toBeNull();
    mount(mkTerm("a", { session_id: "s-2", origin: byTool }));
    expect(line()).toBeNull();
    mount(mkTerm("a", { session_id: "s-3", origin: byTool }));
    expect(line()).not.toBeNull();
  });

  it("is only for what the tool did here, while this terminal ran, with something to open", () => {
    const silent: (TermRow | undefined)[] = [
      undefined,
      mkTerm("a"),
      mkTerm("a", { origin: mkWay({ at_unix: 2_000 }) }),
      mkTerm("a", { origin: { ...byTool, kind: "handover" } }),
      mkTerm("a", { origin: { ...byTool, at_unix: 999 } }),
      mkTerm("a", { origin: { ...byTool, at_unix: undefined } }),
      mkTerm("a", { origin: { ...byTool, captured: false } }),
      mkTerm("a", { origin: byTool, pane_dead: true }),
    ];
    for (const term of silent) {
      mount(term);
      expect(line()).toBeNull();
    }
  });
});
