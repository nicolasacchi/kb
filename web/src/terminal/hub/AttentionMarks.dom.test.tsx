// @vitest-environment jsdom
//
// PHUIHUB — the attention marks: desktop keeps its "? asks" / "+ finished" text, a
// phone uses the shared AttentionMark icons (which name themselves).
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import { AttentionMarks } from "./AttentionMarks";
import { __resetMarks, setMarks } from "../notify/attention";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  __resetMarks();
});

const both = { t1: { asks: true, finishedUnseen: true } };

describe("AttentionMarks", () => {
  it("renders nothing without a mark", () => {
    const { container } = render(<AttentionMarks termId="t1" />);
    expect(container.innerHTML).toBe("");
  });

  it("desktop: the text marks, unchanged", () => {
    act(() => setMarks(both));
    const { container } = render(<AttentionMarks termId="t1" />);
    expect(container.querySelector('[data-testid="mark-asks"]')!.textContent).toBe("? asks");
    expect(container.querySelector('[data-testid="mark-finished"]')!.textContent).toBe("+ finished");
    expect(container.querySelector(".kb-attmark")).toBeNull();
  });

  it("phone: AttentionMark icons with their own accessible names, no text marks", () => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: true,
      media: q,
      addEventListener() {},
      removeEventListener() {},
    }));
    act(() => setMarks(both));
    const { container } = render(<AttentionMarks termId="t1" />);
    expect(container.querySelector('[data-testid="mark-asks"] .kb-attmark--asks')!.getAttribute("aria-label")).toBe("needs you");
    expect(container.querySelector('[data-testid="mark-finished"] .kb-attmark--finished')!.getAttribute("aria-label")).toBe("finished");
    expect(container.textContent).toBe("");
  });
});
