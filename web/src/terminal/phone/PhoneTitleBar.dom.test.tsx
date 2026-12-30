// @vitest-environment jsdom
//
// TERMUI — what the phone title bar calls the terminal: its automatic name when it has one, else its
// project, else the harness; and what is left for the second line.
import { cleanup, render, within } from "@testing-library/react";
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

  it("a plan that is nearly or wholly used says so there too, after a session that is not saved", () => {
    const limit = { id: "limit" as const, level: "used-up" as const, label: "Claude limit used up, resets at 14:30", title: "synthetic" };
    const { container, rerender } = render(<PhoneTitleBar {...base} harness="claude" project="demo" chips={[limit, ...chips]} />);
    expect(text(container, "kb-term-phone-line")).toBe("claude \u00b7 Claude limit used up, resets at 14:30");
    const unsaved = statusChips({ save: { state: "behind", copy: true } });
    rerender(<PhoneTitleBar {...base} harness="claude" project="demo" chips={[...unsaved, limit]} />);
    expect(text(container, "kb-term-phone-line")).toBe("claude \u00b7 Not saved");
  });

  it("a session that is not saved says so on the second line, in the model's place", () => {
    const warned = statusChips({ model: "opus", save: { state: "behind", copy: true } });
    const { container } = render(<PhoneTitleBar {...base} harness="omp" project="demo" chips={warned} />);
    expect(text(container, "kb-term-phone-line")).toBe("omp \u00b7 Not saved");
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

describe("PhoneTitleBar state mark", () => {
  it("is the ended mark only for a terminal that ended: a login that lapsed says nothing about the terminal", () => {
    for (const [phase, ended] of [["ended", true], ["expired", false], ["blocked", false], ["reconnecting", false]] as const) {
      const { container, unmount } = render(<PhoneTitleBar {...base} phase={phase} harness="claude" needsYou working chips={[]} />);
      const mark = container.querySelector('[data-testid="kb-term-state"] [data-state]')!;
      expect(mark.getAttribute("data-state") === "ended", phase).toBe(ended);
      expect(mark.getAttribute("data-state"), phase).not.toBe("needs");
      unmount();
    }
  });
});

describe("PhoneTitleBar without a connection", () => {
  const chips = statusChips({ model: "opus" });
  const line = (c: HTMLElement): string => text(c, "kb-term-phone-line");

  it("says the connection's word in the model's place, and names no idle state", () => {
    for (const [phase, caption, word] of [
      ["reconnecting", "reconnecting in 3s", "reconnecting"],
      ["expired", "signed out, reload", "signed out"],
      ["blocked", "blocked: terminal not found", "not found"],
    ] as const) {
      const { container, unmount } = render(<PhoneTitleBar {...base} phase={phase} caption={caption} harness="claude" project="demo" chips={chips} />);
      expect(line(container), phase).toBe(`${word} \u00b7 claude`);
      expect(within(container).queryByRole("img", { name: "idle" }), phase).toBeNull();
      expect(container.querySelector('[data-testid="kb-term-state"] [data-state]')!.getAttribute("aria-hidden")).toBe("true");
      unmount();
    }
  });

  it("a live terminal keeps its named mark and its model", () => {
    const { container } = render(<PhoneTitleBar {...base} harness="claude" project="demo" chips={chips} />);
    expect(line(container)).toBe("claude \u00b7 opus");
    expect(within(container).getByRole("img", { name: "idle" })).toBeTruthy();
  });
});

describe("PhoneTitleBar and the terminal's row", () => {
  it("shows the row's state like every other surface: a program that ended before the page opened reads ended", () => {
    for (const run of ["ended", "stalled", "starting", "working"] as const) {
      const { container, unmount } = render(<PhoneTitleBar {...base} phase="live" harness="claude" run={run} chips={[]} />);
      expect(container.querySelector('[data-testid="kb-term-state"] [data-state]')!.getAttribute("data-state")).toBe(run);
      unmount();
    }
  });
});

describe("PhoneTitleBar heading", () => {
  it("the name is the page's one level-one heading, whatever it falls back to, and the name block stays a button", () => {
    for (const [given, shown] of [
      [{ name: "Fix the login form", project: "demo" }, "Fix the login form"],
      [{ project: "demo" }, "demo"],
      [{}, "claude"],
    ] as const) {
      const { container, unmount } = render(<PhoneTitleBar {...base} harness="claude" {...given} chips={[]} />);
      const heads = within(container).getAllByRole("heading");
      expect(heads).toHaveLength(1);
      expect(within(container).getByRole("heading", { level: 1, name: shown })).toBe(heads[0]);
      // A button's content has no roles: inside it, the heading would not be one.
      expect(heads[0]!.closest('[role="button"]')).toBeNull();
      const block = within(heads[0]!).getByRole("button");
      expect(block.dataset.testid).toBe("kb-term-phone-name");
      expect(block.textContent).toContain(shown);
      unmount();
    }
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
