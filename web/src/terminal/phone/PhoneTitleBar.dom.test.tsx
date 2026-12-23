// @vitest-environment jsdom
//
// TERMUI — what the phone title bar calls the terminal: its automatic name when it has one, else its
// project, else the harness; and what is left for the second line.
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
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

describe("PhoneTitleBar keyboard", () => {
  const press = (el: Element): KeyboardEvent => {
    const ev = new KeyboardEvent("keydown", { key: "F6", bubbles: true, cancelable: true });
    el.dispatchEvent(ev);
    return ev;
  };

  /** xterm's own textarea as the phone layout leaves it: before the proxy in the document, read-only, no input mode. */
  const xterm = (
    <div className="xterm">
      <textarea className="xterm-helper-textarea" readOnly inputMode="none" />
    </div>
  );

  it("F6 on the bar gives the keyboard to the direct-typing proxy, not to xterm's read-only textarea before it", () => {
    const { container } = render(
      <div data-testid="kb-terminal">
        <PhoneTitleBar {...base} harness="claude" chips={[]} />
        {xterm}
        <textarea data-kb-term-input="" />
      </div>,
    );
    const more = container.querySelector<HTMLElement>('[data-testid="kb-term-phone-more"]')!;
    more.focus();
    expect(press(more).defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(container.querySelector("[data-kb-term-input]"));
  });

  it("with direct typing off there is nothing to type into: F6 is left alone and the focus stays on the bar", () => {
    const { container } = render(
      <div data-testid="kb-terminal">
        <PhoneTitleBar {...base} harness="claude" chips={[]} />
        {xterm}
      </div>,
    );
    const more = container.querySelector<HTMLElement>('[data-testid="kb-term-phone-more"]')!;
    more.focus();
    expect(press(more).defaultPrevented).toBe(false);
    expect(document.activeElement).toBe(more);
  });
});

describe("PhoneTitleBar reading slot", () => {
  const ids = (c: HTMLElement): string[] => [...c.querySelectorAll<HTMLElement>("button")].map((b) => b.dataset.testid ?? "");
  const bar = { ...base, harness: "claude", chips: [], switcher: <button data-testid="sw" />, onClose: () => {} };

  it("is one button of four either way: Conversation where there is one, else Read mode", () => {
    const a = render(<PhoneTitleBar {...bar} />);
    expect(ids(a.container)).toEqual(["sw", "kb-term-phone-mode", "kb-term-phone-more", "kb-term-close"]);
    a.unmount();
    const toggle = vi.fn();
    const b = render(<PhoneTitleBar {...bar} conversation={{ open: true, toggle }} />);
    expect(ids(b.container)).toEqual(["sw", "kb-term-phone-conv-btn", "kb-term-phone-more", "kb-term-close"]);
    const icon = b.container.querySelector<HTMLElement>('[data-testid="kb-term-phone-conv-btn"]')!;
    expect(icon.getAttribute("aria-label")).toBe("Conversation");
    expect(icon.getAttribute("aria-pressed")).toBe("true");
    icon.click();
    expect(toggle).toHaveBeenCalledTimes(1);
  });
});
