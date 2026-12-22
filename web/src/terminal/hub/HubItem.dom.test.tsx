// @vitest-environment jsdom
//
// TERMUI — one Terminals page row through the real component, on rows joined the
// way the page joins them: an unknown fact renders nothing.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { TermRow } from "../../api/terms";

vi.mock("../ticketStash", () => ({ premintTicket: vi.fn() }));
vi.mock("../peek", () => ({
  usePeekTrigger: () => ({ onPointerEnter() {}, onPointerLeave() {}, onFocus() {}, onBlur() {} }),
}));
vi.mock("./HubRowActions", () => ({ HubRowActions: () => null }));

import { HubItem } from "./HubItem";
import { mkTerm } from "./switchTestKit";
import { joinHub } from "./termHub";

/** What the daemon lists for a terminal whose holder does not answer: every runner fact null. */
function staleWire(id: string): TermRow {
  return JSON.parse(
    `{"id":"${id}","harness":null,"cwd":null,"started_unix":null,"resume_sid":null,"pane_pid":null,"cols":null,"rows":null,"bracket_paste_flag":false,"pane_dead":false,"exit_code":null,"grid_owner":null,"conf_version":0,"anchor_pid":null,"stale":true}`,
  ) as TermRow;
}

function mount(term: TermRow, phone = false): HTMLElement {
  const [row] = joinHub([term], [], { labels: {}, pins: new Set() });
  render(
    <MemoryRouter>
      <ul>
        <HubItem row={row} now={1_000_000_000_000} phone={phone} onBusy={() => {}} />
      </ul>
    </MemoryRouter>,
  );
  return screen.getByTestId("hub-row");
}

afterEach(cleanup);

describe("HubItem", () => {
  it("a terminal with no known harness has no harness chip and no empty piece in its name", () => {
    const row = mount(staleWire("nv1"));
    expect(within(row).queryByTestId("hub-harness")).toBeNull();
    expect(row.querySelector(".kb-hub__harness")).toBeNull();
    expect(row.getAttribute("aria-label")).toBe("ended, nv1, Not answering, Nothing else is known about this terminal");
    expect(within(row).getByTestId("hub-headline").textContent).toBe("Nothing else is known about this terminal");
    // No start time is known either: the facts line has nothing to say about it.
    expect(row.querySelector('[data-fact="started"]')).toBeNull();
  });

  it("the phone card leaves the chip out the same way", () => {
    const row = mount(staleWire("nv1"), true);
    expect(within(row).queryByTestId("hub-harness")).toBeNull();
    expect(row.getAttribute("aria-label")).not.toMatch(/, ,|,\s*$/);
  });

  it("a terminal whose harness is known keeps its chip and its place in the name", () => {
    const row = mount(mkTerm("a", { harness: "codex", cwd: "/w/alpha", stale: true }));
    expect(within(row).getByTestId("hub-harness").textContent).toBe("codex");
    expect(row.getAttribute("aria-label")).toBe("ended, alpha, codex, alpha, Not answering");
  });
});
