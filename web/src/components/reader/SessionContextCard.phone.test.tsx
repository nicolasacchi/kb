// @vitest-environment jsdom
//
// PH2-BAR - on a phone the session identity card collapses to ONE row (toggle,
// harness glyph, name); the outcome preview, chips and the verbs ride the
// expanded part. The collapsed state is the default.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import SessionContextCard from "./SessionContextCard";
import type { SessionRow } from "../../api/sessions";

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => true }));

beforeEach(() => sessionStorage.clear());
afterEach(cleanup);

const session = {
  artifact_id: "art1",
  kb: "mem",
  session_id: "sess-0001-abcdef",
  project_key: "proj",
  harness: "claude",
  display_name: "Ship the export",
  title: "t",
  first_user_prompt: "ship it",
  outcome: "Shipped.",
  commit_count: 2,
  error_count: 0,
  memory_count: 1,
  ended_at: 1,
  substance: "substantive",
} as unknown as SessionRow;

const card = (extra = {}) =>
  render(
    <MemoryRouter>
      <SessionContextCard session={session} newest onJumpToOutcome={() => {}} {...extra} />
    </MemoryRouter>,
  );

describe("SessionContextCard on a phone", () => {
  it("collapsed: one row of toggle, harness and name; nothing else", () => {
    const { container } = card();
    const el = container.querySelector('[data-testid="session-context-card"]')!;
    expect(el.classList.contains("kb-sesctx--phone")).toBe(true);
    const row = el.querySelector(".kb-sesctx__row")!;
    expect(Array.from(row.children).map((c) => c.className.split(" ")[0])).toEqual([
      "kb-sesctx__toggle",
      "kb-sesctx__harness",
      "kb-sesctx__name",
    ]);
    expect(row.querySelector(".kb-sesctx__name")!.textContent).toBe("Ship the export");
    expect(el.querySelector('[data-testid="session-jump-outcome"]')).toBeNull();
  });

  it("expanding reveals the verbs and chips under the row", () => {
    const onJumpToOutcome = vi.fn();
    const { container } = card({ onJumpToOutcome });
    fireEvent.click(container.querySelector('[data-testid="session-context-toggle"]')!);
    expect(container.querySelector('[data-testid="session-context-replay"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="session-context-worklog"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="session-context-presence"]')).not.toBeNull();
    fireEvent.click(container.querySelector('[data-testid="session-jump-outcome"]')!);
    expect(onJumpToOutcome).toHaveBeenCalledTimes(1);
  });
});
