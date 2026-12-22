// @vitest-environment jsdom
//
// TERMUI — what the phone title bar calls the terminal: its automatic name when it has one, else its
// project, else the harness; and what is left for the second line.
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { PhoneTitleBar } from "./PhoneTitleBar";
import { statusChips } from "../statusChips";

afterEach(cleanup);

const base = { phase: "live", mode: "watch" as const, onMode: () => {}, moreOpen: false, onMore: () => {} };
const text = (c: HTMLElement, id: string): string => c.querySelector(`[data-testid="${id}"]`)!.textContent ?? "";

describe("PhoneTitleBar name", () => {
  const chips = statusChips({ model: "opus" });

  it("the automatic name takes the project's place: the harness stays on the second line, the project is nowhere", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="claude" project="demo" name="Fix the login form" chips={chips} />);
    expect(text(container, "kb-term-phone-title")).toBe("Fix the login form");
    expect(text(container, "kb-term-phone-line")).toBe("claude \u00b7 opus");
    expect(container.textContent).not.toContain("demo");
  });

  it("without a name the title is the project, as before", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="claude" project="demo" chips={chips} />);
    expect(text(container, "kb-term-phone-title")).toBe("demo");
    expect(text(container, "kb-term-phone-line")).toBe("claude \u00b7 opus");
  });

  it("a name without a project still leaves the harness on the second line", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="omp" name="Write the tests" chips={chips} />);
    expect(text(container, "kb-term-phone-title")).toBe("Write the tests");
    expect(text(container, "kb-term-phone-line")).toBe("omp \u00b7 opus");
  });

  it("with neither, the title IS the harness and the second line does not repeat it", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="omp" chips={chips} />);
    expect(text(container, "kb-term-phone-title")).toBe("omp");
    expect(text(container, "kb-term-phone-line")).toBe("opus");
  });

  it("an empty name is no name", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="claude" project="demo" name="" chips={[]} />);
    expect(text(container, "kb-term-phone-title")).toBe("demo");
  });

  it("the title is one element whose direction follows its text (a right-to-left name keeps its beginning)", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="claude" name="\u0625\u0639\u0627\u062f\u0629 \u062a\u0635\u0645\u064a\u0645" chips={[]} />);
    const titles = container.querySelectorAll('[data-testid="kb-term-phone-title"]');
    expect(titles).toHaveLength(1);
    expect(titles[0]!.getAttribute("dir")).toBe("auto");
    expect(titles[0]!.className).toBe("kb-term-phone__title");
  });
});
