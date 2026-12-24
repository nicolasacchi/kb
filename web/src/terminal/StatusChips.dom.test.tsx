// @vitest-environment jsdom
//
// BHEAD — the status chips say what they are in text, not only in a pointer's tooltip, and a
// branch name sets its own direction.
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { StatusChips } from "./StatusChips";
import { RENDERER_CHIP, statusChips } from "./statusChips";

afterEach(cleanup);

const chip = (id: string): HTMLElement => screen.getByTestId("kb-term-status-chips").querySelector<HTMLElement>(`[data-chip="${id}"]`)!;

describe("StatusChips", () => {
  it("renders nothing without chips", () => {
    const { container } = render(<StatusChips chips={[]} />);
    expect(container.firstChild).toBeNull();
  });

  it("each chip shows its value and carries what it is and where it came from as hidden text after it", () => {
    const chips = [RENDERER_CHIP, ...statusChips({ model: "opus", context_pct: 42, cost_usd: 1.5, permission_mode: "plan", branch: "main" })];
    render(<StatusChips chips={chips} />);
    expect(screen.getByTestId("kb-term-status-chips").querySelectorAll("li")).toHaveLength(chips.length);
    for (const c of chips) {
      const li = chip(c.id);
      // The value is the chip's own first text; the tooltip stays for a pointer.
      expect(li.firstChild?.nodeType).toBe(Node.TEXT_NODE);
      expect(li.firstChild?.textContent).toBe(c.label);
      expect(li.title).toBe(c.title);
      const hidden = li.querySelector(".kb-term__sr");
      expect(hidden?.textContent, c.id).toBe(`, ${c.title}`);
      expect(li.textContent).toBe(`${c.label}, ${c.title}`);
    }
    expect(chip("mode").textContent).toContain("Permission mode");
    expect(chip("context").textContent).toContain("harness hook");
  });

  it("only the branch chip sets its own direction", () => {
    render(<StatusChips chips={statusChips({ model: "opus", branch: "فرع-رئيسي" })} />);
    expect(chip("branch").getAttribute("dir")).toBe("auto");
    expect(chip("branch").firstChild?.textContent).toBe("فرع-رئيسي");
    expect(chip("model").getAttribute("dir")).toBeNull();
  });
});
