// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { focusBack, focusFirstControl, focusTerminal, inTerminal, isLeaveKey, leaveAgentLarge, leaveTerminal, typingInput } from "./barFocus";

afterEach(() => {
  document.body.innerHTML = "";
});

/** A panel as the page has it: a title bar and the terminal's own input. */
function panel(bar: string, input = '<div class="xterm"><textarea class="xterm-helper-textarea"></textarea></div>'): HTMLElement {
  const el = document.createElement("div");
  el.setAttribute("data-testid", "kb-terminal");
  el.innerHTML = `<div class="kb-term__bar">${bar}</div>${input}`;
  document.body.append(el);
  return el;
}
/** What the phone layout has under its bar: xterm's textarea, which it makes read-only, and after it the direct-typing proxy when there is one. */
const PHONE_XTERM = '<div class="xterm"><textarea class="xterm-helper-textarea" readonly inputmode="none"></textarea></div>';
const PHONE_PROXY = '<textarea data-kb-term-input=""></textarea>';
const at = (root: ParentNode, id: string): HTMLElement => root.querySelector<HTMLElement>(`[data-testid="${id}"]`)!;
const focused = (): string | null => (document.activeElement as HTMLElement | null)?.dataset.testid ?? null;

describe("isLeaveKey", () => {
  it("is F6 alone: a chord with F6, and every other key, stays the program's", () => {
    expect(isLeaveKey({ key: "F6" })).toBe(true);
    for (const mod of ["ctrlKey", "altKey", "metaKey", "shiftKey"] as const) expect(isLeaveKey({ key: "F6", [mod]: true })).toBe(false);
    for (const key of ["F5", "F7", "Tab", "Escape", "6", "f6"]) expect(isLeaveKey({ key })).toBe(false);
  });
});

describe("F6 with an agent open larger over the terminal", () => {
  it("goes from the view to the title bar and back to the view; without one it is the terminal's", () => {
    const p = panel('<button data-testid="a">A</button>');
    const bar = at(p, "a");
    expect(leaveAgentLarge(p, bar)).toBe(false);
    p.insertAdjacentHTML("beforeend", '<div data-testid="agent-large" tabindex="-1"><button data-testid="in">In</button></div>');
    expect(leaveAgentLarge(p, bar)).toBe(true);
    expect(focused()).toBe("agent-large");
    expect(leaveAgentLarge(p, at(p, "in"))).toBe(true);
    expect(focused()).toBe("a");
  });
});

describe("leaving the terminal", () => {
  it("F6 in the terminal gives the focus to the first control of its own title bar that can take it", () => {
    const other = panel('<button data-testid="x-other">Other</button>');
    const p = panel('<span>name</span><button data-testid="a" disabled>A</button><button data-testid="b" tabindex="-1">B</button><button data-testid="c">C</button><button data-testid="d">D</button>');
    const input = p.querySelector<HTMLElement>(".xterm-helper-textarea")!;
    input.focus();
    expect(leaveTerminal(input)).toBe(true);
    expect(document.activeElement).toBe(at(p, "c"));
    expect(other.contains(document.activeElement)).toBe(false);
  });

  it("the phone layout's bar gives More, whatever stands before it", () => {
    const p = panel(
      "",
      `<div class="kb-term-phone__bar"><button data-testid="kb-term-switcher-btn">T</button><button data-testid="kb-term-phone-more">More</button></div>${PHONE_XTERM}${PHONE_PROXY}`,
    );
    expect(leaveTerminal(p.querySelector("[data-kb-term-input]")!)).toBe(true);
    expect(focused()).toBe("kb-term-phone-more");
  });

  it("with the title bar away (the Conversation view is full screen), the view's own bar gives its first control", () => {
    const p = panel(
      '<button data-testid="t1">T</button><button data-testid="kb-term-more">More</button>',
      '<div class="kb-convview"><div class="kb-convview__bar"><button data-testid="r1">Smaller</button><button data-testid="r2">Close</button></div></div>' +
        '<div class="xterm"><textarea class="xterm-helper-textarea"></textarea></div>',
    );
    const input = p.querySelector<HTMLElement>(".xterm-helper-textarea")!;
    input.focus();
    // While the title bar is drawn it is the way out, reader open or not.
    expect(leaveTerminal(input)).toBe(true);
    expect(focused()).toBe("t1");
    // What a bar that is not drawn does in a browser: none of its controls takes the focus.
    for (const b of Array.from(p.querySelectorAll<HTMLElement>(".kb-term__bar button"))) b.focus = () => {};
    input.focus();
    expect(leaveTerminal(input)).toBe(true);
    expect(focused()).toBe("r1");
  });

  it("a bar with nothing that can take the focus reports it, and the focus stays in the terminal", () => {
    const p = panel('<button data-testid="a" disabled>A</button>');
    const input = p.querySelector<HTMLElement>(".xterm-helper-textarea")!;
    input.focus();
    expect(leaveTerminal(input)).toBe(false);
    expect(focusFirstControl(null)).toBe(false);
    expect(document.activeElement).toBe(input);
  });

  it("back: the panel's own terminal input takes the focus, the desktop's or the phone's", () => {
    panel('<button data-testid="x">X</button>');
    const p = panel('<button data-testid="a">A</button>');
    at(p, "a").focus();
    expect(focusTerminal(p)).toBe(true);
    expect(document.activeElement).toBe(p.querySelector(".xterm-helper-textarea"));
    // The phone: xterm's textarea comes first in the document, but it cannot type. The proxy takes the keyboard.
    const phone = panel('<button data-testid="m">M</button>', PHONE_XTERM + PHONE_PROXY);
    expect(focusTerminal(phone)).toBe(true);
    expect(document.activeElement).toBe(phone.querySelector("[data-kb-term-input]"));
  });

  it("the input that can type: the proxy before xterm's textarea, xterm's only while it is not read-only, else none", () => {
    const desk = panel("");
    expect(typingInput(desk)).toBe(desk.querySelector(".xterm-helper-textarea"));
    const direct = panel("", PHONE_XTERM + PHONE_PROXY);
    expect(typingInput(direct)).toBe(direct.querySelector("[data-kb-term-input]"));
    // Direct typing off: the read-only textarea is all there is, and it is not somewhere to type.
    const readOnly = panel('<button data-testid="m">M</button>', PHONE_XTERM);
    expect(typingInput(readOnly)).toBeNull();
    at(readOnly, "m").focus();
    expect(focusTerminal(readOnly)).toBe(false);
    expect(document.activeElement).toBe(at(readOnly, "m"));
    // No panel to look in: the page's.
    expect(typingInput(null)).toBe(direct.querySelector("[data-kb-term-input]"));
  });

  it("a panel with no terminal input has nowhere to go back to, even beside one that has", () => {
    panel('<button data-testid="x">X</button>');
    const p = panel('<button data-testid="a">A</button>', "");
    at(p, "a").focus();
    expect(focusTerminal(p)).toBe(false);
    expect(document.activeElement).toBe(at(p, "a"));
  });

  it("knows the terminal's own input from everything else", () => {
    const p = panel('<button data-testid="a">A</button>');
    expect(inTerminal(p.querySelector(".xterm-helper-textarea"))).toBe(true);
    expect(inTerminal(at(p, "a"))).toBe(false);
    expect(inTerminal(document.body)).toBe(false);
    expect(inTerminal(null)).toBe(false);
    const phone = panel("", '<textarea data-kb-term-input=""></textarea>');
    expect(inTerminal(phone.querySelector("[data-kb-term-input]"))).toBe(true);
  });
});

describe("giving the focus back", () => {
  it("goes to the control that opened the surface when the bar still shows it", () => {
    const p = panel('<button data-testid="kb-term-find-toggle">Find</button><button data-testid="kb-term-more">More</button>');
    expect(focusBack(p, "kb-term-find-toggle")).toBe(true);
    expect(focused()).toBe("kb-term-find-toggle");
  });

  it("goes to More when that control is folded away, disabled, or the surface has no control of its own", () => {
    const folded = panel('<button data-testid="kb-term-more">More</button>');
    expect(focusBack(folded, "kb-term-find-toggle")).toBe(true);
    expect(document.activeElement).toBe(at(folded, "kb-term-more"));
    const off = panel('<button data-testid="kb-term-find-toggle" disabled>Find</button><button data-testid="kb-term-more">More</button>');
    expect(focusBack(off, "kb-term-find-toggle")).toBe(true);
    expect(document.activeElement).toBe(at(off, "kb-term-more"));
    at(off, "kb-term-more").blur();
    expect(focusBack(off, null)).toBe(true);
    expect(document.activeElement).toBe(at(off, "kb-term-more"));
  });

  it("reports a bar with neither, and moves nothing", () => {
    const p = panel('<button data-testid="other">Other</button>');
    at(p, "other").focus();
    expect(focusBack(p, "kb-term-find-toggle")).toBe(false);
    expect(focusBack(null, "kb-term-find-toggle")).toBe(false);
    expect(focused()).toBe("other");
  });
});
