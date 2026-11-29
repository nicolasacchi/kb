// @vitest-environment jsdom
//
// MAXTERMS - the "N of M terminals" caption and the at-cap note.
import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { setTermsLimit } from "../../api/terms";
import { TermLimitNote } from "./TermLimitNote";

afterEach(() => {
  cleanup();
  setTermsLimit(null);
});

describe("TermLimitNote", () => {
  it("renders nothing when the daemon reports no limit", () => {
    const hub = render(<TermLimitNote variant="hub" />);
    expect(hub.container.innerHTML).toBe("");
    const launch = render(<TermLimitNote variant="launch" />);
    expect(launch.container.innerHTML).toBe("");
  });

  it("below the cap shows a quiet count and no status role", () => {
    setTermsLimit({ max: 8, live: 2 });
    render(<TermLimitNote variant="hub" />);
    expect(screen.getByTestId("hub-limit").textContent).toBe("2 of 8 terminals");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("at the cap says why and what to do", () => {
    setTermsLimit({ max: 3, live: 3 });
    render(<TermLimitNote variant="launch" />);
    const note = screen.getByTestId("launch-cap-note");
    expect(note.getAttribute("role")).toBe("status");
    expect(note.textContent).toBe("3 of 3 terminals. Launching is paused: end one to start another.");
  });

  it("max_terms = 0 reads as disabled launching", () => {
    setTermsLimit({ max: 0, live: 0 });
    render(<TermLimitNote variant="hub" />);
    expect(screen.getByTestId("hub-limit").textContent).toBe(
      "Terminal launching is disabled on this daemon (max_terms = 0).",
    );
  });

  it("follows a limit update", () => {
    setTermsLimit({ max: 2, live: 1 });
    render(<TermLimitNote variant="hub" />);
    expect(screen.getByTestId("hub-limit").textContent).toBe("1 of 2 terminals");
    act(() => setTermsLimit({ max: 2, live: 2 }));
    expect(screen.getByRole("status").textContent).toContain("2 of 2 terminals");
  });
});
