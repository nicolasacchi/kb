// @vitest-environment jsdom
// PHIN0 - the input proxy element and its debug strip in a DOM.

import { act, createElement, type MutableRefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentKeys } from "../agentKeys";
import { fakeDt } from "../upload.testkit";
import { DEBUG_RING, InputDebugStrip, InputProxy, createDebugLog, type ProxyHandle, type ProxyTerm } from "./InputProxy";
import { createStickyMods } from "./stickyMods";
import { fakeTouchScreen, focusLog, pageIs } from "./keyboard.testkit";
import { resetPhoneSuggestForTest, setPhoneSuggestOff } from "./phoneDirectPref";
import { DEFAULT_VARIANT, SENTINEL, type DebugEvent, type ProxyVariant } from "./inputProxy";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;

afterEach(() => {
  vi.unstubAllGlobals();
  window.localStorage.clear();
  resetPhoneSuggestForTest();
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
});

function fakeTerm(opts: { bracketed?: boolean; cursorX?: number; cursorY?: number } = {}): ProxyTerm {
  const element = document.createElement("div");
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  // 40 cols x 10 rows of 10 x 20 px cells, drawn at (30, 50).
  screen.getBoundingClientRect = () =>
    ({ left: 30, top: 50, width: 400, height: 200, right: 430, bottom: 250, x: 30, y: 50, toJSON: () => ({}) }) as DOMRect;
  element.appendChild(screen);
  return {
    cols: 40,
    rows: 10,
    element,
    buffer: { active: { cursorX: opts.cursorX ?? 3, cursorY: opts.cursorY ?? 2 } },
    modes: { bracketedPasteMode: opts.bracketed ?? false },
  };
}

function mount(variant: ProxyVariant, send = vi.fn(() => true), term = fakeTerm(), log?: ReturnType<typeof createDebugLog>, onFiles?: (files: File[]) => void) {
  host = document.createElement("div");
  const viewport = document.createElement("div");
  viewport.getBoundingClientRect = () =>
    ({ left: 10, top: 40, width: 500, height: 300, right: 510, bottom: 340, x: 10, y: 40, toJSON: () => ({}) }) as DOMRect;
  host.appendChild(viewport);
  document.body.appendChild(host);
  root = createRoot(viewport);
  const handleRef: MutableRefObject<ProxyHandle | null> = { current: null };
  act(() => root!.render(createElement(InputProxy, { term, viewport, variant, send, handleRef, log, onFiles })));
  const el = viewport.querySelector("[data-kb-term-input]") as HTMLTextAreaElement | HTMLInputElement;
  return { el, send, viewport, handleRef };
}

const typeValue = (el: HTMLTextAreaElement | HTMLInputElement, v: string, inputType = "insertText") => {
  act(() => {
    el.value = v;
    el.dispatchEvent(new InputEvent("input", { inputType, bubbles: true }));
  });
};

describe("the proxy element", () => {
  const cases: Array<[ProxyVariant["attrs"], string, Record<string, string | null>]> = [
    ["textarea", "TEXTAREA", { autocapitalize: "off", autocorrect: "off", spellcheck: "false", autocomplete: "off", enterkeyhint: "enter", inputmode: "text", name: null }],
    ["input-text", "INPUT", { type: "text", autocapitalize: "off", autocorrect: "off", spellcheck: "false", autocomplete: "off", enterkeyhint: "enter", inputmode: "text" }],
    ["input-url", "INPUT", { type: "url", autocapitalize: "off", autocorrect: "off", spellcheck: "false", autocomplete: "off", enterkeyhint: "enter", inputmode: "text" }],
    ["textarea-nofill", "TEXTAREA", { name: "kb-term-proxy", "data-lpignore": "true", "data-1p-ignore": "true", autocapitalize: "off", autocomplete: "off" }],
  ];
  for (const [attrs, tag, want] of cases) {
    it(`attribute set ${attrs}`, () => {
      const { el } = mount({ ...DEFAULT_VARIANT, attrs });
      expect(el.tagName).toBe(tag);
      for (const [k, v] of Object.entries(want)) expect(el.getAttribute(k)).toBe(v);
    });
  }

  it("is present and painted: never display:none, hidden or off-screen", () => {
    const { el } = mount(DEFAULT_VARIANT);
    expect(el.className).toBe("kb-term-input");
    expect(el.style.display).toBe("");
    expect(el.style.visibility).toBe("");
    expect(parseInt(el.style.left, 10)).toBeGreaterThanOrEqual(0);
    expect(parseInt(el.style.top, 10)).toBeGreaterThanOrEqual(0);
  });

  it("sits on the cursor cell, relative to the viewport", () => {
    const { el } = mount(DEFAULT_VARIANT);
    // screen (30,50) - viewport (10,40) = (20,10); cursor (3,2) x cell 10x20
    expect(el.style.left).toBe("50px");
    expect(el.style.top).toBe("50px");
  });

  it("follows the cursor cell when the viewport or the grid changes size, with nothing written (the soft keyboard)", () => {
    const watched = new Map<Element, () => void>();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(private readonly cb: () => void) {}
        observe(el: Element): void {
          watched.set(el, this.cb);
        }
        disconnect(): void {}
      },
    );
    const term = fakeTerm();
    const { el, viewport } = mount(DEFAULT_VARIANT, undefined, term);
    // The viewport loses the 122 px it was stretched by above the grid.
    viewport.getBoundingClientRect = () => ({ left: 10, top: 45, width: 500, height: 178 }) as DOMRect;
    act(() => watched.get(viewport)?.());
    expect(el.style.top).toBe("45px");
    const screen = term.element!.querySelector<HTMLElement>(".xterm-screen")!;
    screen.getBoundingClientRect = () => ({ left: 30, top: 50, width: 800, height: 400 }) as DOMRect;
    act(() => watched.get(screen)?.());
    expect(el.style.top).toBe("85px");
    expect(el.style.left).toBe("80px");
  });

  it("follows the output once per frame: many writes, one look at the layout", () => {
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frames.push(cb));
    const written: Array<() => void> = [];
    const at = { cursorX: 3, cursorY: 2 };
    const term: ProxyTerm = {
      ...fakeTerm(),
      buffer: { active: at },
      onWriteParsed: (cb) => {
        written.push(cb);
        return { dispose() {} };
      },
    };
    const { el } = mount(DEFAULT_VARIANT, undefined, term);
    const looks = vi.spyOn(term.element!.querySelector<HTMLElement>(".xterm-screen")!, "getBoundingClientRect");
    for (at.cursorX = 4; at.cursorX < 14; at.cursorX += 1) for (const cb of written) cb();
    expect(looks).not.toHaveBeenCalled();
    for (const cb of frames.splice(0)) cb(0);
    expect(looks).toHaveBeenCalledTimes(1);
    // The last position: (30 - 10) + 14 cells of 10 px.
    expect(el.style.left).toBe("160px");
  });

  it("makes a static viewport positioned and gives it back on unmount", () => {
    const { viewport } = mount(DEFAULT_VARIANT);
    expect(viewport.style.position).toBe("relative");
    act(() => root!.unmount());
    root = createRoot(viewport);
    expect(viewport.style.position).toBe("");
  });

  it("zwsp starts holding the sentinel, none starts empty", () => {
    expect(mount({ ...DEFAULT_VARIANT, sentinel: "zwsp" }).el.value).toBe(SENTINEL);
    act(() => root!.unmount());
    host!.remove();
    expect(mount(DEFAULT_VARIANT).el.value).toBe("");
  });

  it("typing goes out as a diff, and the word stays for a keyboard that puts another in its place, until Enter", () => {
    const { el, send } = mount(DEFAULT_VARIANT);
    typeValue(el, "e");
    expect(el.value).toBe("e");
    typeValue(el, "\u00e8", "insertReplacementText");
    expect(send.mock.calls).toEqual([["e"], ["\x7f\u00e8"]]);
    act(() => {
      el.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertLineBreak", cancelable: true, bubbles: true }));
    });
    expect(el.value).toBe("");
  });

  it("Enter (beforeinput) is prevented and sent once", () => {
    const { el, send } = mount(DEFAULT_VARIANT);
    const ev = new InputEvent("beforeinput", { inputType: "insertLineBreak", cancelable: true, bubbles: true });
    act(() => {
      el.dispatchEvent(ev);
    });
    expect(ev.defaultPrevented).toBe(true);
    expect(send.mock.calls).toEqual([["\r"]]);
  });

  it("a keydown Enter then its beforeinput is one \\r", () => {
    const { el, send } = mount(DEFAULT_VARIANT);
    const kd = new KeyboardEvent("keydown", { key: "Enter", keyCode: 13, cancelable: true, bubbles: true } as KeyboardEventInit);
    act(() => {
      el.dispatchEvent(kd);
      el.dispatchEvent(new InputEvent("beforeinput", { inputType: "insertLineBreak", cancelable: true, bubbles: true }));
    });
    expect(kd.defaultPrevented).toBe(true);
    expect(send.mock.calls).toEqual([["\r"]]);
  });

  it("ATTACH: pasted files are handed on and nothing is typed; text beside a picture stays text", () => {
    const onFiles = vi.fn();
    const { el, send } = mount(DEFAULT_VARIANT, vi.fn(() => true), fakeTerm(), undefined, onFiles);
    const paste = (dt: DataTransfer): Event => {
      const ev = new Event("paste", { cancelable: true, bubbles: true });
      Object.defineProperty(ev, "clipboardData", { value: dt });
      act(() => void el.dispatchEvent(ev));
      return ev;
    };
    const png = new File(["x"], "p.png", { type: "image/png" });
    expect(paste(fakeDt({ types: ["Files"], files: [png] })).defaultPrevented).toBe(true);
    expect(onFiles.mock.calls).toEqual([[[png]]]);
    expect(send).not.toHaveBeenCalled();
    paste(fakeDt({ types: ["text/plain", "Files"], files: [png], text: "12.50" }));
    expect(onFiles).toHaveBeenCalledTimes(1);
    expect(send.mock.calls).toEqual([["12.50"]]);
  });

  it("paste sends the text only (bracketed only when the terminal asked for it)", () => {
    const clip = (text: string) => {
      const ev = new Event("paste", { cancelable: true, bubbles: true });
      Object.defineProperty(ev, "clipboardData", { value: { getData: () => text } });
      return ev;
    };
    const a = mount(DEFAULT_VARIANT);
    const ev = clip("x\ny");
    act(() => {
      a.el.dispatchEvent(ev);
    });
    expect(ev.defaultPrevented).toBe(true);
    // PHINPREF: no bracketed paste = one flat line, never a CR that would submit.
    expect(a.send.mock.calls).toEqual([["x y"]]);
    act(() => root!.unmount());
    host!.remove();
    const b = mount(DEFAULT_VARIANT, vi.fn(() => true), fakeTerm({ bracketed: true }));
    act(() => {
      b.el.dispatchEvent(clip("z"));
    });
    expect(b.send.mock.calls).toEqual([["\x1b[200~z\x1b[201~"]]);
  });

  it("several lines from the keyboard's clipboard strip go as one paste where the terminal takes one", () => {
    const { el, send } = mount(DEFAULT_VARIANT, vi.fn(() => true), fakeTerm({ bracketed: true }));
    act(() => {
      el.value += "one\ntwo";
      el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: "one\ntwo" }));
    });
    expect(send.mock.calls).toEqual([["\x1b[200~one\rtwo\x1b[201~"]]);
  });

  it("the handle focuses and blurs the element", () => {
    const { el, handleRef } = mount(DEFAULT_VARIANT);
    act(() => handleRef.current!.focus());
    expect(document.activeElement).toBe(el);
    act(() => handleRef.current!.blur());
    expect(document.activeElement).not.toBe(el);
  });

  it("feeds the debug log when one is given", () => {
    const log = createDebugLog();
    const { el } = mount(DEFAULT_VARIANT, vi.fn(() => true), fakeTerm(), log);
    typeValue(el, "ab");
    expect(log.events().at(-1)).toMatchObject({ type: "input", bytes: "ab", n: 2 });
    expect(log.total()).toBe(2);
  });
});

function ev(i: number, n = 1): DebugEvent {
  return { type: "input", inputType: "insertText", data: `d${i}`, keyCode: 0, composing: false, bytes: `b${i}`, n };
}

describe("the debug strip", () => {
  function strip(log: ReturnType<typeof createDebugLog>, onVariant = vi.fn(), variant = DEFAULT_VARIANT) {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(createElement(InputDebugStrip, { log, variant, onVariant })));
    return { onVariant };
  }
  const q = (s: string) => host!.querySelector(s) as HTMLElement;

  it("the ring keeps the last 20 events and the counter keeps the whole total", () => {
    const log = createDebugLog();
    strip(log);
    act(() => {
      for (let i = 0; i < DEBUG_RING + 5; i += 1) log.push(ev(i, 2));
    });
    const lines = q('[data-testid="kb-term-input-debug-log"]').textContent!.split("\n");
    expect(lines).toHaveLength(20);
    expect(lines[0]).toContain("d5");
    expect(lines[19]).toContain("d24");
    expect(q('[data-testid="kb-term-input-debug-total"]').textContent).toBe("bytes: 50");
  });

  it("a variant axis change reports the whole new variant", () => {
    const { onVariant } = strip(createDebugLog());
    const sel = q('[data-testid="kb-term-input-variant-send"]') as HTMLSelectElement;
    act(() => {
      sel.value = "deferred";
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(onVariant).toHaveBeenCalledWith({ ...DEFAULT_VARIANT, send: "deferred" });
  });

  it("the buttons keep the keyboard up (pointerdown is prevented)", () => {
    strip(createDebugLog());
    const down = new Event("pointerdown", { cancelable: true, bubbles: true });
    act(() => {
      q('[data-testid="kb-term-input-copy"]').dispatchEvent(down);
    });
    expect(down.defaultPrevented).toBe(true);
  });
});

// PHIN1 - focus reporting, composition + Enter and the physical clipboard chords in a DOM.
describe("PHIN1 InputProxy", () => {
  function mountWith(extra: { onFocusChange?: (f: boolean) => void; term?: ProxyTerm; variant?: ProxyVariant }) {
    host = document.createElement("div");
    const viewport = document.createElement("div");
    viewport.getBoundingClientRect = () =>
      ({ left: 10, top: 40, width: 500, height: 300, right: 510, bottom: 340, x: 10, y: 40, toJSON: () => ({}) }) as DOMRect;
    host.appendChild(viewport);
    document.body.appendChild(host);
    root = createRoot(viewport);
    const send = vi.fn(() => true);
    const handleRef: MutableRefObject<ProxyHandle | null> = { current: null };
    act(() =>
      root!.render(
        createElement(InputProxy, {
          term: extra.term ?? fakeTerm(),
          viewport,
          variant: extra.variant ?? DEFAULT_VARIANT,
          send,
          handleRef,
          ...(extra.onFocusChange ? { onFocusChange: extra.onFocusChange } : {}),
        }),
      ),
    );
    const el = viewport.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
    return { el, send };
  }

  const keydown = (el: HTMLElement, init: KeyboardEventInit) => {
    const ev = new KeyboardEvent("keydown", { cancelable: true, bubbles: true, ...init });
    act(() => {
      el.dispatchEvent(ev);
    });
    return ev;
  };

  it("F6 leaves the input for the title bar's More and is not sent; the input says so", () => {
    const { el, send } = mountWith({});
    expect(el.getAttribute("aria-description")).toContain("F6");
    const more = document.createElement("button");
    more.setAttribute("data-testid", "kb-term-phone-more");
    host!.appendChild(more);
    el.focus();
    const ev = keydown(el, { key: "F6", keyCode: 117 });
    expect(ev.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(more);
    expect(send).not.toHaveBeenCalled();
    // A chord with F6 is not the reader's key: the focus stays in the input.
    el.focus();
    keydown(el, { key: "F6", keyCode: 117, shiftKey: true });
    expect(document.activeElement).toBe(el);
  });

  it("reports focus and blur, and false again when it unmounts focused", () => {
    const seen: boolean[] = [];
    const { el } = mountWith({ onFocusChange: (f) => seen.push(f) });
    act(() => el.focus());
    expect(seen).toEqual([true]);
    act(() => el.blur());
    expect(seen).toEqual([true, false]);
    act(() => el.focus());
    act(() => root!.unmount());
    expect(seen).toEqual([true, false, true, false]);
    root = createRoot(host!.firstElementChild as HTMLElement);
  });

  it("a variant change while focused re-reports focus (no focus event follows the re-attach)", () => {
    const seen: boolean[] = [];
    const { el } = mountWith({ onFocusChange: (f) => seen.push(f) });
    act(() => el.focus());
    const viewport = host!.firstElementChild as HTMLElement;
    act(() =>
      root!.render(
        createElement(InputProxy, {
          term: fakeTerm(),
          viewport,
          variant: { ...DEFAULT_VARIANT, send: "deferred" },
          send: () => true,
          handleRef: { current: null },
          onFocusChange: (f: boolean) => seen.push(f),
        }),
      ),
    );
    expect(document.activeElement).toBe(el);
    expect(seen[seen.length - 1]).toBe(true);
  });

  it("Enter during a composition flushes the composed text first, then one carriage return", () => {
    const { el, send } = mountWith({ variant: { ...DEFAULT_VARIANT, send: "deferred" } });
    act(() => {
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      el.value = "world";
      el.dispatchEvent(new InputEvent("input", { inputType: "insertCompositionText", isComposing: true, bubbles: true }));
    });
    expect(send).not.toHaveBeenCalled();
    const enter = new InputEvent("beforeinput", { inputType: "insertLineBreak", isComposing: true, cancelable: true, bubbles: true });
    act(() => {
      el.dispatchEvent(enter);
      el.dispatchEvent(new CompositionEvent("compositionend", { data: "world", bubbles: true }));
    });
    expect(enter.defaultPrevented).toBe(true);
    expect(send.mock.calls.map((c) => (c as unknown as [string])[0])).toEqual(["world", "\r"]);
  });

  it("Ctrl+C with a terminal selection copies it to the clipboard and sends nothing", () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      const term = { ...fakeTerm(), hasSelection: () => true, getSelection: () => "picked" } as ProxyTerm;
      const { el, send } = mountWith({ term });
      const ev = keydown(el, { key: "c", keyCode: 67, ctrlKey: true });
      expect(ev.defaultPrevented).toBe(true);
      expect(writeText).toHaveBeenCalledWith("picked");
      expect(send).not.toHaveBeenCalled();
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("Ctrl+C without a selection is ^C", () => {
    const { el, send } = mountWith({});
    keydown(el, { key: "c", keyCode: 67, ctrlKey: true });
    expect(send).toHaveBeenCalledWith("\x03");
  });

  it("Ctrl+V is not consumed and its paste event types the clipboard text once", () => {
    const { el, send } = mountWith({});
    const ev = keydown(el, { key: "v", keyCode: 86, ctrlKey: true });
    expect(ev.defaultPrevented).toBe(false);
    expect(send).not.toHaveBeenCalled();
    act(() => {
      const paste = new Event("paste", { cancelable: true, bubbles: true });
      Object.defineProperty(paste, "clipboardData", { value: { getData: () => "pasted" } });
      el.dispatchEvent(paste);
    });
    expect(send.mock.calls.map((c) => (c as unknown as [string])[0])).toEqual(["pasted"]);
  });
});

describe("PHONEMIN2: the handle's reset", () => {
  it("puts the resting value back (the sentinel for zwsp) and forgets an unsent composition", () => {
    const { el, send, handleRef } = mount({ ...DEFAULT_VARIANT, sentinel: "zwsp" });
    expect(typeof handleRef.current?.reset).toBe("function");
    act(() => {
      el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
      el.value = `${SENTINEL}half-typed`;
    });
    act(() => handleRef.current!.reset());
    expect(el.value).toBe(SENTINEL);
    expect(send).not.toHaveBeenCalled();
  });

  it("for the no-sentinel variant it empties the element", () => {
    const { el, handleRef } = mount(DEFAULT_VARIANT);
    act(() => {
      el.value = "leftover";
    });
    act(() => handleRef.current!.reset());
    expect(el.value).toBe("");
  });
});

describe("KBDSUGG: the keyboard suggestions pref", () => {
  const ANDROID = { userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 7) Chrome/120", platform: "Linux armv81", maxTouchPoints: 5 };
  const IPHONE = { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)", platform: "iPhone", maxTouchPoints: 5 };
  const current = (): HTMLTextAreaElement | HTMLInputElement =>
    document.querySelector("[data-kb-term-input]") as HTMLTextAreaElement | HTMLInputElement;

  it("Off on Android: a nameless password input; typing sends bytes and the value rests", () => {
    vi.stubGlobal("navigator", ANDROID);
    window.localStorage.setItem("kb.term.phoneSuggest", "off");
    const { el, send } = mount(DEFAULT_VARIANT);
    expect(el.tagName).toBe("INPUT");
    expect(el.getAttribute("type")).toBe("password");
    expect(el.getAttribute("autocomplete")).toBe("new-password");
    expect(el.getAttribute("name")).toBeNull();
    expect(el.getAttribute("id")).toBeNull();
    expect(el.getAttribute("data-testid")).toBe("kb-term-input");
    typeValue(el, "x");
    expect(send).toHaveBeenCalledWith("x");
    expect(el.value).toBe("");
  });

  it("flipping the pref live swaps the element back to a textarea", () => {
    vi.stubGlobal("navigator", ANDROID);
    window.localStorage.setItem("kb.term.phoneSuggest", "off");
    const { send } = mount(DEFAULT_VARIANT);
    expect(current().tagName).toBe("INPUT");
    act(() => setPhoneSuggestOff(false));
    expect(current().tagName).toBe("TEXTAREA");
    typeValue(current(), "y");
    expect(send).toHaveBeenCalledWith("y");
    act(() => setPhoneSuggestOff(true));
    expect(current().tagName).toBe("INPUT");
  });

  it("an iPhone stays a textarea even with a stored off", () => {
    vi.stubGlobal("navigator", IPHONE);
    window.localStorage.setItem("kb.term.phoneSuggest", "off");
    const { el } = mount(DEFAULT_VARIANT);
    expect(el.tagName).toBe("TEXTAREA");
  });

  it("the default (no stored choice) on Android is the unchanged textarea", () => {
    vi.stubGlobal("navigator", ANDROID);
    const { el } = mount(DEFAULT_VARIANT);
    expect(el.tagName).toBe("TEXTAREA");
  });
});

describe("the agent's own chords", () => {
  it("the element asks for them at each key, and keeps the browser from acting on one it took", () => {
    const viewport = document.createElement("div");
    host = document.createElement("div");
    host.appendChild(viewport);
    document.body.appendChild(host);
    root = createRoot(viewport);
    const send = vi.fn(() => true);
    const handleRef: MutableRefObject<ProxyHandle | null> = { current: null };
    const show = (agentKeys?: () => AgentKeys): void =>
      act(() => root!.render(createElement(InputProxy, { term: fakeTerm(), viewport, variant: DEFAULT_VARIANT, send, handleRef, agentKeys })));
    const press = (): boolean => {
      const ev = new KeyboardEvent("keydown", { key: "O", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true });
      act(() => void viewport.querySelector("[data-kb-term-input]")!.dispatchEvent(ev));
      return ev.defaultPrevented;
    };
    show(() => ({ "ctrl+shift+o": "\x1b[111;6u" }));
    expect(press()).toBe(true);
    expect(send.mock.calls).toEqual([["\x1b[111;6u"]]);
    // Another program is on the screen now: the key is what it always was there.
    show();
    send.mockClear();
    press();
    expect(send.mock.calls).toEqual([["\x0f"]]);
  });
});

// jsdom has no soft keyboard: what is tested is the order of blur and focus that a browser acts on.
describe("the soft keyboard comes back", () => {
  let screen: ReturnType<typeof fakeTouchScreen>;
  let clock = 0;
  beforeEach(() => {
    clock = 10_000;
    vi.spyOn(performance, "now").mockImplementation(() => clock);
    screen = fakeTouchScreen();
  });
  afterEach(() => {
    screen.undo();
    vi.restoreAllMocks();
  });

  function live() {
    host = document.createElement("div");
    const viewport = document.createElement("div");
    host.appendChild(viewport);
    document.body.appendChild(host);
    root = createRoot(viewport);
    const handleRef: MutableRefObject<ProxyHandle | null> = { current: null };
    const send = vi.fn(() => true);
    const mods = createStickyMods();
    const onFocusChange = vi.fn();
    act(() => root!.render(createElement(InputProxy, { term: fakeTerm(), viewport, variant: DEFAULT_VARIANT, send, handleRef, mods, onFocusChange })));
    const el = viewport.querySelector("[data-kb-term-input]") as HTMLTextAreaElement;
    return { el, send, mods, onFocusChange, ask: () => act(() => handleRef.current!.focus()) };
  }

  it("asked again while the keyboard is down: blur, then focus, and a latched Ctrl still stands", () => {
    const p = live();
    p.ask();
    screen.keyboard(true);
    screen.keyboard(false); // the system's Back button: the element keeps the focus
    clock += 60_000;
    p.mods.tap();
    p.onFocusChange.mockClear();
    const log = focusLog(p.el);
    p.ask();
    expect(log).toEqual(["blur", "focus"]);
    expect(p.mods.getState()).toBe("armed");
    expect(p.onFocusChange).not.toHaveBeenCalledWith(false);
    // An ordinary blur drops it, as before.
    act(() => p.el.blur());
    expect(p.mods.getState()).toBe("off");
  });

  it("a word being composed is sent once when the keyboard is asked for again", () => {
    const p = live();
    p.ask();
    clock += 60_000;
    act(() => {
      p.el.dispatchEvent(new CompositionEvent("compositionstart"));
      p.el.value += "word";
      p.el.dispatchEvent(new InputEvent("input", { inputType: "insertCompositionText", data: "word", isComposing: true }));
    });
    // A browser ends the composition as it takes the focus away.
    p.el.addEventListener("blur", () => p.el.dispatchEvent(new CompositionEvent("compositionend", { data: "word" })), { once: true, capture: true });
    p.ask();
    expect(p.send.mock.calls.map((c) => (c as unknown[])[0]).join("")).toBe("word");
  });

  it("asked while the keyboard is up: no blur, so it does not flicker", () => {
    const p = live();
    p.ask();
    screen.keyboard(true);
    clock += 60_000;
    const log = focusLog(p.el);
    p.ask();
    expect(log).toEqual([]);
  });

  it("the page goes away: the element lets go, and does not take the focus back by itself", () => {
    const p = live();
    p.ask();
    act(() => pageIs("hidden"));
    expect(document.activeElement).toBe(document.body);
    act(() => pageIs("visible"));
    expect(document.activeElement).toBe(document.body);
    const log = focusLog(p.el);
    p.ask();
    expect(log).toEqual(["focus"]);
  });
});
