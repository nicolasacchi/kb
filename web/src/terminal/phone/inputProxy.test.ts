// PHIN0 - the input proxy's pure parts: the diff, the pref and the state machine.
// Node environment: the core never touches the DOM.

import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_VARIANT,
  ENTER_PAIR_MS,
  PHONE_DIRECT_KEY,
  PHONE_VARIANT_KEY,
  SENTINEL,
  attrsFor,
  createProxyCore,
  diffValue,
  effectiveVariant,
  kbdPlatform,
  encodeDiff,
  escapeCtl,
  phoneDirectEnabled,
  readVariant,
  writeVariant,
  type DebugEvent,
  type ProxyVariant,
} from "./inputProxy";
import { agentKeysNow } from "../harnessCaps";
import { createStickyMods } from "./stickyMods";
import { createDirectLine } from "./directLine";
import type { ConfirmFn } from "./driveApi";
import { lineFact } from "./lineFact";

describe("diffValue / encodeDiff golden table", () => {
  const rows: Array<[string, string, string, number, string]> = [
    // [name, prev, next, del, ins]
    ["append", "hel", "hello", 0, "lo"],
    ["from empty", "", "a", 0, "a"],
    ["GBoard word replace helo -> hello", "helo", "hello", 1, "lo"],
    ["GBoard word replace wor -> world", "wor", "world", 0, "ld"],
    ["GBoard replace worl -> world keeps the prefix", "worl", "world", 0, "d"],
    ["backspace", "hello", "hell", 1, ""],
    ["clear", "abc", "", 3, ""],
    ["empty to emoji", "", "😀", 0, "😀"],
    ["deleting an emoji is ONE delete, not two", "😀", "", 1, ""],
    ["emoji after text", "a😀", "a", 1, ""],
    ["an emoji of two code points is one letter", "ab\u2764\ufe0f", "ab", 1, ""],
    ["a family of emoji is one letter", "ab\u{1f468}\u200d\u{1f469}", "ab", 1, ""],
    ["two different emoji never split a surrogate pair", "😀", "😁", 1, "😁"],
    ["precomposed e-acute vs e", "café", "cafe", 1, "e"],
    ["decomposed e + accent is one letter", "café", "café", 1, "é"],
    ["CJK replace", "你好", "你们", 1, "们"],
    ["CJK append", "你", "你好", 0, "好"],
    ["no change", "same", "same", 0, ""],
  ];
  for (const [name, prev, next, del, ins] of rows) {
    it(name, () => {
      expect(diffValue(prev, next)).toEqual({ del, ins });
    });
  }

  it("encodes DEL then the text, newlines as Enter", () => {
    expect(encodeDiff({ del: 0, ins: "a\nb" })).toBe("a\rb");
    expect(encodeDiff({ del: 0, ins: "a\r\nb" })).toBe("a\rb");
    expect(encodeDiff({ del: 2, ins: "xy" })).toBe("\x7f\x7fxy");
    expect(encodeDiff(diffValue("😀", ""))).toBe("\x7f");
    expect(encodeDiff(diffValue("helo", "hello"))).toBe("\x7flo");
  });

  it("escapes controls for display and never leaves a raw one", () => {
    const s = escapeCtl("a\r\n\t\x1b\x7f\x03\u200b\\");
    expect(s).toBe("a\\r\\n\\t\\e\\x7f\\x03\\u200b\\\\");
    // eslint-disable-next-line no-control-regex
    expect(/[\x00-\x1f\x7f]/.test(s)).toBe(false);
  });
});

function fakeStorage(init: Record<string, string> = {}, opts: { throws?: boolean } = {}) {
  const m = new Map(Object.entries(init));
  const calls: string[] = [];
  const guard = (): void => {
    if (opts.throws) throw new Error("denied");
  };
  return {
    m,
    calls,
    s: {
      getItem: (k: string) => {
        calls.push(`get ${k}`);
        guard();
        return m.get(k) ?? null;
      },
      setItem: (k: string, v: string) => {
        calls.push(`set ${k}`);
        guard();
        m.set(k, v);
      },
      removeItem: (k: string) => {
        calls.push(`remove ${k}`);
        guard();
        m.delete(k);
      },
    },
  };
}

describe("phoneDirectEnabled (default on, opt-out)", () => {
  it("?direct=1 is on and clears a remembered opt-out", () => {
    const f = fakeStorage({ [PHONE_DIRECT_KEY]: "0" });
    expect(phoneDirectEnabled("?direct=1", f.s)).toBe(true);
    expect(f.m.has(PHONE_DIRECT_KEY)).toBe(false);
  });
  it("?direct=0 is off and remembers the opt-out as 0", () => {
    const f = fakeStorage();
    expect(phoneDirectEnabled("?direct=0", f.s)).toBe(false);
    expect(f.m.get(PHONE_DIRECT_KEY)).toBe("0");
  });
  it("without a query: absent is on, a stored 0 is off, anything else (legacy 1) is on", () => {
    expect(phoneDirectEnabled("", fakeStorage().s)).toBe(true);
    expect(phoneDirectEnabled("?x=1", fakeStorage().s)).toBe(true);
    expect(phoneDirectEnabled("", fakeStorage({ [PHONE_DIRECT_KEY]: "0" }).s)).toBe(false);
    expect(phoneDirectEnabled("", fakeStorage({ [PHONE_DIRECT_KEY]: "1" }).s)).toBe(true);
    expect(phoneDirectEnabled("?direct=maybe", fakeStorage({ [PHONE_DIRECT_KEY]: "0" }).s)).toBe(false);
    expect(phoneDirectEnabled("?direct=maybe", fakeStorage().s)).toBe(true);
  });
  it("a plain read writes nothing", () => {
    const f = fakeStorage();
    expect(phoneDirectEnabled("", f.s)).toBe(true);
    expect(f.calls.every((c) => c.startsWith("get"))).toBe(true);
  });
  it("a null or throwing storage is on; an explicit ?direct=0 still turns this page off", () => {
    expect(phoneDirectEnabled("", null)).toBe(true);
    expect(phoneDirectEnabled("", fakeStorage({ [PHONE_DIRECT_KEY]: "0" }, { throws: true }).s)).toBe(true);
    expect(phoneDirectEnabled("?direct=0", null)).toBe(false);
    expect(phoneDirectEnabled("?direct=0", fakeStorage({}, { throws: true }).s)).toBe(false);
    expect(phoneDirectEnabled("?direct=1", null)).toBe(true);
  });
});

describe("variant persistence", () => {
  it("round-trips and falls back to the default on garbage", () => {
    const f = fakeStorage();
    const v: ProxyVariant = { send: "deferred", sentinel: "zwsp", attrs: "input-url" };
    writeVariant(f.s, v);
    expect(readVariant(f.s)).toEqual(v);
    f.m.set(PHONE_VARIANT_KEY, "{not json");
    expect(readVariant(f.s)).toEqual(DEFAULT_VARIANT);
    f.m.set(PHONE_VARIANT_KEY, JSON.stringify({ send: "x", sentinel: "none", attrs: "textarea" }));
    expect(readVariant(f.s)).toEqual(DEFAULT_VARIANT);
    expect(readVariant(null)).toEqual(DEFAULT_VARIANT);
  });
  it("attribute sets: every set carries the no-assist attributes; nofill adds the manager opt-outs", () => {
    for (const k of ["textarea", "input-text", "input-url", "textarea-nofill"] as const) {
      const { attrs } = attrsFor(k);
      expect(attrs).toMatchObject({
        autocapitalize: "off",
        autocorrect: "off",
        spellcheck: "false",
        autocomplete: "off",
        enterkeyhint: "enter",
        inputmode: "text",
      });
    }
    expect(attrsFor("input-url")).toMatchObject({ tag: "input", attrs: { type: "url" } });
    expect(attrsFor("input-text")).toMatchObject({ tag: "input", attrs: { type: "text" } });
    expect(attrsFor("textarea").attrs.name).toBeUndefined();
    expect(attrsFor("textarea-nofill").attrs).toMatchObject({ name: "kb-term-proxy", "data-lpignore": "true", "data-1p-ignore": "true" });
  });
});

/** A core wired to a fake element value and a recording socket. */
function rig(variant: ProxyVariant = DEFAULT_VARIANT, opts: { accept?: () => boolean; hold?: (d: string) => boolean; onNotice?: (m: string) => void } = {}) {
  const sent: string[] = [];
  const log: DebugEvent[] = [];
  const sets: string[] = [];
  let clock = 0;
  const core = createProxyCore({
    send: (d) => {
      if (opts.accept && !opts.accept()) return false;
      sent.push(d);
      return true;
    },
    variant,
    ...(opts.hold ? { hold: opts.hold } : {}),
    log: (e) => log.push(e),
    setValue: (v) => sets.push(v),
    now: () => clock,
    ...(opts.onNotice ? { onNotice: opts.onNotice } : {}),
  });
  const input = (value: string, inputType = "insertText", isComposing = false) =>
    core.onInput({ value, inputType, data: null, isComposing });
  const key = (k: string, extra: Partial<{ keyCode: number; ctrlKey: boolean; isComposing: boolean }> = {}) =>
    core.onKeyDown({ key: k, keyCode: 0, ctrlKey: false, altKey: false, metaKey: false, isComposing: false, ...extra });
  return { core, sent, log, sets, input, key, tick: (ms: number) => (clock += ms) };
}

describe("core: every vs deferred across a composition", () => {
  const compose = (r: ReturnType<typeof rig>) => {
    r.core.onCompositionStart();
    r.input("h", "insertCompositionText", true);
    r.input("he", "insertCompositionText", true);
    r.input("hel", "insertCompositionText", true);
    const during = [...r.sent];
    r.core.onCompositionEnd({ data: "hel", value: "hel" });
    return during;
  };

  it("every: each interim goes out as it is typed, nothing doubles at compositionend", () => {
    const r = rig({ send: "every", sentinel: "none", attrs: "textarea" });
    expect(compose(r)).toEqual(["h", "e", "l"]);
    expect(r.sent.join("")).toBe("hel");
    // the word stays in the element: the keyboard may still put another one in its place
    expect(r.sets).toEqual([]);
  });

  it("deferred: nothing goes out until compositionend, then exactly one diff", () => {
    const r = rig({ send: "deferred", sentinel: "none", attrs: "textarea" });
    expect(compose(r)).toEqual([]);
    expect(r.sent).toEqual(["hel"]);
    expect(r.log.filter((e) => e.bytes === "interim")).toHaveLength(3);
  });

  it("a GBoard word swap in every mode is DEL + text and the terminal ends with the word", () => {
    const r = rig();
    r.core.onCompositionStart();
    r.input("helo", "insertCompositionText", true);
    r.input("hello", "insertReplacementText", true);
    expect(r.sent).toEqual(["helo", "\x7flo"]);
    r.core.onCompositionEnd({ data: "hello", value: "hello" });
    expect(r.sent).toHaveLength(2);
  });

  it("a non-composing input is diffed and stays in the element", () => {
    const r = rig();
    r.input("a");
    expect(r.sent).toEqual(["a"]);
    expect(r.sets).toEqual([]);
    r.input("ab");
    expect(r.sent).toEqual(["a", "b"]);
  });

  it("none: the value is never reset while composing", () => {
    const r = rig();
    r.core.onCompositionStart();
    r.input("a", "insertCompositionText", true);
    r.input("ab", "insertCompositionText", true);
    expect(r.sets).toEqual([]);
  });
});

describe("core: sentinel", () => {
  const z: ProxyVariant = { send: "every", sentinel: "zwsp", attrs: "textarea" };

  it("starts from two zero-width spaces", () => {
    expect(rig(z).core.initialValue).toBe(SENTINEL);
    expect(rig().core.initialValue).toBe("");
  });

  it("losing a sentinel char sends exactly one DEL and the sentinel is restored", () => {
    const r = rig(z);
    r.input(SENTINEL.slice(1), "deleteContentBackward");
    expect(r.sent).toEqual(["\x7f"]);
    expect(r.sets).toEqual([SENTINEL]);
    r.input(SENTINEL.slice(1), "deleteContentBackward");
    expect(r.sent).toEqual(["\x7f", "\x7f"]);
  });

  it("typed text after the sentinel is sent without the sentinel", () => {
    const r = rig(z);
    r.input(`${SENTINEL}a`);
    expect(r.sent).toEqual(["a"]);
    expect(r.sets).toEqual([]);
  });

  it("the sentinel is never restored inside a composition, only after it", () => {
    const r = rig(z);
    r.core.onCompositionStart();
    r.input(`${SENTINEL}he`, "insertCompositionText", true);
    r.input(SENTINEL.slice(1), "deleteCompositionText", true);
    expect(r.sets).toEqual([]);
    expect(r.sent).toEqual(["he", "\x7f\x7f\x7f"]);
    r.core.onCompositionEnd({ data: "", value: SENTINEL.slice(1) });
    expect(r.sets).toEqual([SENTINEL]);
  });
});

describe("core: Enter and the key table", () => {
  it("beforeinput insertLineBreak is prevented and sends one \\r", () => {
    const r = rig();
    expect(r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: false })).toBe(true);
    expect(r.core.onBeforeInput({ inputType: "insertParagraph", data: null, isComposing: false })).toBe(true);
    expect(r.sent).toEqual(["\r", "\r"]);
  });

  it("a keydown Enter plus the beforeinput of the same press sends exactly one \\r", () => {
    const r = rig();
    expect(r.key("Enter", { keyCode: 13 })).toBe(true);
    r.tick(5);
    r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: false });
    expect(r.sent).toEqual(["\r"]);
    // the next press, well after, is its own
    r.tick(ENTER_PAIR_MS + 10);
    r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: false });
    expect(r.sent).toEqual(["\r", "\r"]);
  });

  it("a keydown 229 (an IME key) is left to the input events and sends nothing", () => {
    const r = rig();
    expect(r.key("Enter", { keyCode: 229 })).toBe(false);
    expect(r.key("Backspace", { isComposing: true })).toBe(false);
    expect(r.sent).toEqual([]);
  });

  it("maps the non-IME keys", () => {
    const r = rig();
    for (const k of ["Backspace", "Tab", "Escape", "ArrowUp", "ArrowDown", "ArrowRight", "ArrowLeft"]) {
      expect(r.key(k, { keyCode: 1 })).toBe(true);
    }
    expect(r.sent).toEqual(["\x7f", "\t", "\x1b", "\x1b[A", "\x1b[B", "\x1b[C", "\x1b[D"]);
    expect(r.key("c", { ctrlKey: true })).toBe(true);
    expect(r.key("Z", { ctrlKey: true })).toBe(true);
    expect(r.sent.slice(-2)).toEqual(["\x03", "\x1a"]);
    expect(r.key("a")).toBe(false);
    expect(r.sent).toHaveLength(9);
  });

  it("Backspace on an empty value is ours to send; with text it is the diff's", () => {
    const r = rig();
    expect(r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: false })).toBe(true);
    expect(r.sent).toEqual(["\x7f"]);
    r.core.onCompositionStart();
    r.input("ab", "insertCompositionText", true);
    // mid-composition the delete belongs to the IME and the diff
    expect(r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: true })).toBe(false);
    r.core.onCompositionEnd({ data: "ab", value: "ab" });
    // the word is still there: the browser deletes in it, and the diff sends the byte
    expect(r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: false })).toBe(false);
    r.input("a", "deleteContentBackward");
    r.input("", "deleteContentBackward");
    expect(r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: false })).toBe(true);
    expect(r.sent).toEqual(["\x7f", "ab", "\x7f", "\x7f", "\x7f"]);
  });
});

describe("core: paste", () => {
  it("PHINPREF: a multi-line paste without bracketed paste is ONE flat line, never a bare CR, and says so", () => {
    const onNotice = vi.fn();
    const r = rig(DEFAULT_VARIANT, { onNotice });
    expect(r.core.onPaste("a\nb\r\nc\n", false)).toBe(true);
    expect(r.sent).toEqual(["a b c"]);
    expect(r.sent.join("")).not.toContain("\r");
    expect(onNotice).toHaveBeenCalledTimes(1);
    expect(onNotice.mock.calls[0][0]).toMatch(/bracketed paste/);
  });
  it("PHINPREF: a single-line paste is unchanged and silent", () => {
    const onNotice = vi.fn();
    const r = rig(DEFAULT_VARIANT, { onNotice });
    r.core.onPaste("just one line", false);
    expect(r.sent).toEqual(["just one line"]);
    expect(onNotice).not.toHaveBeenCalled();
  });
  it("PHINPREF: a paste of only a newline sends nothing", () => {
    const r = rig();
    r.core.onPaste("\n", false);
    expect(r.sent).toEqual([]);
  });
  it("wraps in bracketed paste (CR bodies, no notice) only when the terminal asked for it", () => {
    const onNotice = vi.fn();
    const r = rig(DEFAULT_VARIANT, { onNotice });
    r.core.onPaste("x\ny", true);
    expect(r.sent).toEqual(["\x1b[200~x\ry\x1b[201~"]);
    expect(onNotice).not.toHaveBeenCalled();
  });
});

describe("core: a refused send", () => {
  it("logs dropped, keeps the mirror, and the next diff resends what was lost", () => {
    let ok = false;
    const r = rig(DEFAULT_VARIANT, { accept: () => ok });
    r.input("a");
    expect(r.sent).toEqual([]);
    expect(r.log.at(-1)?.bytes).toBe("dropped");
    expect(r.sets).toEqual([]);
    ok = true;
    r.input("ab");
    expect(r.sent).toEqual(["ab"]);
  });

  it("text somebody keeps for later is typed: a word that grows letter by letter comes once, and nothing of it is sent again", () => {
    let ok = false;
    const kept: string[] = [];
    const r = rig(DEFAULT_VARIANT, { accept: () => ok, hold: (d) => kept.push(d) > 0 });
    r.core.onCompositionStart();
    for (const v of ["h", "he", "hel"]) r.input(v, "insertCompositionText", true);
    r.core.onCompositionEnd({ data: "hel", value: "hel" });
    expect(kept).toEqual(["h", "e", "l"]);
    expect(r.log.map((e) => e.bytes)).toContain("held");
    r.key("Enter");
    expect(kept.at(-1)).toBe("\r");
    ok = true;
    r.input("p");
    expect(r.sent).toEqual(["p"]);
  });
});

describe("core: typed text is never persisted", () => {
  it("touches no storage and no console while typing, pasting and composing", () => {
    const getItem = vi.fn();
    const setItem = vi.fn();
    const store = { getItem, setItem, removeItem: vi.fn() };
    vi.stubGlobal("localStorage", store);
    vi.stubGlobal("sessionStorage", store);
    const spies = (["log", "info", "warn", "error", "debug"] as const).map((m) => vi.spyOn(console, m).mockImplementation(() => {}));
    try {
      const r = rig({ send: "every", sentinel: "zwsp", attrs: "textarea" });
      r.core.onCompositionStart();
      r.input(`${SENTINEL}hunter2`, "insertCompositionText", true);
      r.core.onCompositionEnd({ data: "hunter2", value: `${SENTINEL}hunter2` });
      r.core.onPaste("s3cret\n", true);
      r.key("Enter", { keyCode: 13 });
      expect(r.sent.join("")).toContain("hunter2");
    } finally {
      for (const s of spies) {
        expect(s).not.toHaveBeenCalled();
        s.mockRestore();
      }
      vi.unstubAllGlobals();
    }
    expect(getItem).not.toHaveBeenCalled();
    expect(setItem).not.toHaveBeenCalled();
  });

  it("the log holds escaped text only", () => {
    const r = rig();
    r.core.onPaste("a\rb\x1b", false);
    for (const e of r.log) {
      // eslint-disable-next-line no-control-regex
      expect(/[\x00-\x1f\x7f]/.test(`${e.data}${e.bytes}`)).toBe(false);
    }
  });
});

// PHIN1 - the two PHIN0 review carries in the pure core.
/** A core with a live element value, a selection flag and a copy spy. */
function rig1(variant: ProxyVariant = DEFAULT_VARIANT, selection = false) {
  const sent: string[] = [];
  const log: DebugEvent[] = [];
  const el = { value: variant.sentinel === "zwsp" ? SENTINEL : "" };
  const copy = vi.fn();
  let clock = 0;
  const core = createProxyCore({
    send: (d) => {
      sent.push(d);
      return true;
    },
    variant,
    log: (e) => log.push(e),
    setValue: (v) => {
      el.value = v;
    },
    getValue: () => el.value,
    hasSelection: () => selection,
    copy,
    now: () => clock,
  });
  const rest = el.value;
  const input = (text: string, isComposing = true) => {
    el.value = rest + text;
    core.onInput({ value: el.value, inputType: "insertCompositionText", data: null, isComposing });
  };
  const key = (k: string, extra: Partial<{ ctrlKey: boolean; metaKey: boolean; shiftKey: boolean }> = {}) =>
    core.onKeyDown({ key: k, keyCode: 0, ctrlKey: false, altKey: false, metaKey: false, isComposing: false, ...extra });
  return { core, sent, log, el, rest, copy, input, key, tick: (ms: number) => (clock += ms) };
}

describe("PHIN1 core: Enter during a composition", () => {
  const combos: ProxyVariant[] = [];
  for (const send of ["every", "deferred"] as const) {
    for (const sentinel of ["none", "zwsp"] as const) combos.push({ send, sentinel, attrs: "textarea" });
  }
  for (const v of combos) {
    it(`${v.send} / ${v.sentinel}: the composed text goes out before the carriage return, and compositionend adds nothing`, () => {
      const r = rig1(v);
      r.core.onCompositionStart();
      r.input("world");
      const handled = r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: true });
      expect(handled).toBe(true);
      expect(r.sent).toEqual(["world", "\r"]);
      r.core.onCompositionEnd({ data: "world", value: r.el.value });
      expect(r.sent).toEqual(["world", "\r"]);
      expect(r.core.composing).toBe(false);
    });
  }

  it("Enter outside a composition is unchanged: one carriage return, nothing flushed", () => {
    const r = rig1();
    r.input("ab", false);
    expect(r.sent).toEqual(["ab"]);
    r.core.onBeforeInput({ inputType: "insertParagraph", data: null, isComposing: false });
    expect(r.sent).toEqual(["ab", "\r"]);
  });

  it("the keydown + beforeinput Enter pair still sends a single carriage return", () => {
    const r = rig1();
    expect(r.key("Enter")).toBe(true);
    r.tick(10);
    r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: false });
    expect(r.sent).toEqual(["\r"]);
  });

  it("without getValue the old behaviour holds (the carriage return alone)", () => {
    const sent: string[] = [];
    const core = createProxyCore({
      send: (d) => {
        sent.push(d);
        return true;
      },
      variant: { ...DEFAULT_VARIANT, send: "deferred" },
    });
    core.onCompositionStart();
    core.onInput({ value: "hi", inputType: "insertCompositionText", data: null, isComposing: true });
    core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: true });
    expect(sent).toEqual(["\r"]);
  });
});

describe("PHIN1 core: physical Ctrl/Cmd+C and +V", () => {
  it("Ctrl+C with no selection stays ^C", () => {
    const r = rig1(DEFAULT_VARIANT, false);
    expect(r.key("c", { ctrlKey: true })).toBe(true);
    expect(r.sent).toEqual(["\x03"]);
    expect(r.copy).not.toHaveBeenCalled();
  });

  it("Ctrl+C with a selection copies, sends nothing and consumes the key", () => {
    const r = rig1(DEFAULT_VARIANT, true);
    expect(r.key("c", { ctrlKey: true })).toBe(true);
    expect(r.sent).toEqual([]);
    expect(r.copy).toHaveBeenCalledTimes(1);
  });

  it("Cmd+C with a selection and Ctrl+Shift+C always copy", () => {
    const r = rig1(DEFAULT_VARIANT, true);
    expect(r.key("c", { metaKey: true })).toBe(true);
    const r2 = rig1(DEFAULT_VARIANT, false);
    expect(r2.key("C", { ctrlKey: true, shiftKey: true })).toBe(true);
    expect(r.copy).toHaveBeenCalledTimes(1);
    expect(r2.copy).toHaveBeenCalledTimes(1);
    expect(r.sent).toEqual([]);
    expect(r2.sent).toEqual([]);
  });

  for (const [name, k, mods] of [
    ["Ctrl+V", "v", { ctrlKey: true }],
    ["Cmd+V", "v", { metaKey: true }],
    ["Ctrl+Shift+V", "V", { ctrlKey: true, shiftKey: true }],
  ] as const) {
    it(`${name} sends nothing and is NOT consumed, so the paste event still reaches onPaste`, () => {
      const r = rig1();
      expect(r.key(k, mods)).toBe(false);
      expect(r.sent).toEqual([]);
      expect(r.core.onPaste("pasted", false)).toBe(true);
      expect(r.sent).toEqual(["pasted"]);
    });
  }

  it("other Ctrl letters still map to their control bytes", () => {
    const r = rig1();
    r.key("d", { ctrlKey: true });
    r.key("a", { ctrlKey: true });
    expect(r.sent).toEqual(["\x04", "\x01"]);
  });
});

// PHIN2 - sticky Ctrl on the soft keyboard path and the typed /bg guard.
function rig2(opts: { harness?: string; confirm?: ConfirmFn | null } = {}) {
  const sent: string[] = [];
  let clock = 0;
  const mods = createStickyMods(() => clock);
  const line = createDirectLine();
  line.configure(opts.harness ?? "omp", opts.confirm ?? null);
  const core = createProxyCore({
    send: (d) => {
      sent.push(d);
      return true;
    },
    variant: DEFAULT_VARIANT,
    setValue: () => undefined,
    now: () => clock,
    mods,
    line,
  });
  const type = (value: string, inputType = "insertText", isComposing = false) =>
    core.onInput({ value, inputType, data: null, isComposing });
  const key = (k: string) =>
    core.onKeyDown({ key: k, keyCode: 0, ctrlKey: false, altKey: false, metaKey: false, isComposing: false });
  return { core, sent, mods, line, type, key, tick: (ms: number) => (clock += ms) };
}

describe("TERMLEFT: the proxy feeds the line fact and never guards the hardware Left", () => {
  it("a typed character sets the fact; ArrowLeft still emits ESC [ D with no confirm", () => {
    const confirm = vi.fn(async () => true);
    const r = rig2({ harness: "claude", confirm });
    r.line.configure("claude", confirm, "tl-proxy");
    lineFact.clear("tl-proxy");
    expect(lineFact.get("tl-proxy")).toBe(false);
    expect(r.key("ArrowLeft")).toBe(true);
    expect(r.sent).toEqual(["\x1b[D"]);
    expect(lineFact.get("tl-proxy")).toBe(false);
    r.type("a");
    expect(lineFact.get("tl-proxy")).toBe(true);
    r.key("ArrowLeft");
    expect(r.sent).toEqual(["\x1b[D", "a", "\x1b[D"]);
    expect(confirm).not.toHaveBeenCalled();
    lineFact.clear("tl-proxy");
  });
});

describe("PHIN2 core: sticky Ctrl", () => {
  it("armed + c sends ^C and the latch is off afterwards", () => {
    const r = rig2();
    r.mods.tap();
    r.type("c");
    expect(r.sent).toEqual(["\x03"]);
    expect(r.mods.getState()).toBe("off");
    r.type("c");
    expect(r.sent).toEqual(["\x03", "c"]);
  });

  it("locked persists across three characters", () => {
    const r = rig2();
    r.mods.tap();
    r.tick(100);
    r.mods.tap();
    for (const ch of ["a", "e", "k"]) r.type(ch);
    expect(r.sent).toEqual(["\x01", "\x05", "\x0b"]);
    expect(r.mods.getState()).toBe("locked");
  });

  it("armed + composition: the composed text goes out plain FIRST, the latch stays armed, compositionend sends no control byte", () => {
    const r = rig2();
    r.mods.tap();
    r.core.onCompositionStart();
    r.type("ab", "insertCompositionText", true);
    expect(r.sent).toEqual(["ab"]);
    expect(r.mods.getState()).toBe("armed");
    r.core.onCompositionEnd({ data: "ab", value: "ab" });
    expect(r.sent).toEqual(["ab"]);
    expect(r.mods.getState()).toBe("armed");
    r.type("abc");
    expect(r.sent).toEqual(["ab", "\x03"]);
    expect(r.mods.getState()).toBe("off");
  });

  it("a character with no control form still consumes the latch", () => {
    const r = rig2();
    r.mods.tap();
    r.type("5");
    expect(r.sent).toEqual(["5"]);
    expect(r.mods.getState()).toBe("off");
  });

  it("a deletion alone does not consume the latch", () => {
    const r = rig2();
    r.mods.tap();
    r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: false });
    expect(r.mods.getState()).toBe("armed");
  });

  it("armed + a hardware arrow sends the Ctrl+arrow form", () => {
    const r = rig2();
    r.mods.tap();
    r.key("ArrowUp");
    expect(r.sent).toEqual(["\x1b[1;5A"]);
    expect(r.mods.getState()).toBe("off");
  });
});

describe("PHIN2 core: the typed /bg guard", () => {
  const defer = () => {
    let resolve!: (v: boolean) => void;
    const p = new Promise<boolean>((res) => (resolve = res));
    return { p, resolve };
  };
  const flushP = async () => {
    for (let i = 0; i < 4; i += 1) await Promise.resolve();
  };

  it("claude: /bg + Enter holds the CR until confirmed, ignores a second Enter while pending", async () => {
    const d = defer();
    const confirm = vi.fn(() => d.p);
    const r = rig2({ harness: "claude", confirm });
    r.type("/bg");
    expect(r.sent).toEqual(["/bg"]);
    r.key("Enter");
    r.key("Enter");
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(r.sent).toEqual(["/bg"]);
    d.resolve(true);
    await flushP();
    expect(r.sent).toEqual(["/bg", "\r"]);
    expect(r.line.text()).toBe("");
  });

  it("declined or no confirm host drops the CR and keeps the typed text", async () => {
    const no = rig2({ harness: "claude", confirm: vi.fn(async () => false) });
    no.type("/bg");
    no.key("Enter");
    await flushP();
    expect(no.sent).toEqual(["/bg"]);
    expect(no.line.text()).toBe("/bg");
    const none = rig2({ harness: "claude", confirm: null });
    none.type("/bg");
    none.key("Enter");
    await flushP();
    expect(none.sent).toEqual(["/bg"]);
  });

  it("omp sends the CR at once and an ordinary claude line is not asked", () => {
    const confirm = vi.fn(async () => true);
    const omp = rig2({ harness: "omp", confirm });
    omp.type("/bg");
    omp.key("Enter");
    expect(omp.sent).toEqual(["/bg", "\r"]);
    const cl = rig2({ harness: "claude", confirm });
    cl.type("hello");
    cl.key("Enter");
    expect(cl.sent).toEqual(["hello", "\r"]);
    expect(confirm).not.toHaveBeenCalled();
  });

  it("the mirror follows Backspace and Ctrl-C resets it", () => {
    const confirm = vi.fn(async () => true);
    const r = rig2({ harness: "claude", confirm });
    r.type("/bgx");
    // the browser deletes in the element, whichever event the keyboard sends first
    expect(r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: false })).toBe(false);
    r.type("/bg", "deleteContentBackward");
    expect(r.line.text()).toBe("/bg");
    expect(r.key("Backspace")).toBe(false);
    r.type("/b", "deleteContentBackward");
    expect(r.line.text()).toBe("/b");
    r.type("/bg");
    expect(r.line.text()).toBe("/bg");
    r.core.onKeyDown({ key: "c", keyCode: 0, ctrlKey: true, altKey: false, metaKey: false, isComposing: false });
    expect(r.line.text()).toBe("");
  });

  it("a blur reset clears the mirror, but not while a confirm is pending", async () => {
    const d = defer();
    const r = rig2({ harness: "claude", confirm: vi.fn(() => d.p) });
    r.type("/bg");
    r.core.reset();
    expect(r.line.text()).toBe("");
    r.type("/bg");
    r.key("Enter");
    r.core.reset();
    expect(r.line.text()).toBe("/bg");
    d.resolve(false);
    await flushP();
    expect(r.line.text()).toBe("/bg");
  });
});

describe("KBDSUGG: the password attribute set and the platform split", () => {
  const PW: ProxyVariant = { send: "every", sentinel: "none", attrs: "input-password" };

  it("attrsFor(input-password): a nameless password input with the manager opt-outs", () => {
    const a = attrsFor("input-password");
    expect(a.tag).toBe("input");
    expect(a.attrs).toMatchObject({
      type: "password",
      autocomplete: "new-password",
      autocapitalize: "off",
      autocorrect: "off",
      spellcheck: "false",
      "data-lpignore": "true",
      "data-1p-ignore": "true",
      "data-bwignore": "true",
      "data-form-type": "other",
    });
    expect(a.attrs.name).toBeUndefined();
    expect(a.attrs.id).toBeUndefined();
  });

  it("the new value round-trips through the stored variant; unknown values still fall back", () => {
    const f = fakeStorage();
    writeVariant(f.s, PW);
    expect(readVariant(f.s)).toEqual(PW);
    f.m.set(PHONE_VARIANT_KEY, JSON.stringify({ send: "every", sentinel: "none", attrs: "input-secret" }));
    expect(readVariant(f.s)).toEqual(DEFAULT_VARIANT);
  });

  it("kbdPlatform", () => {
    expect(kbdPlatform({ userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 7) Chrome/120" })).toBe("android");
    expect(kbdPlatform({ userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)" })).toBe("ios");
    expect(kbdPlatform({ userAgent: "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X)" })).toBe("ios");
    expect(kbdPlatform({ userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X)", platform: "MacIntel", maxTouchPoints: 5 })).toBe("ios");
    expect(kbdPlatform({ userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X)", platform: "MacIntel", maxTouchPoints: 0 })).toBe("other");
    expect(kbdPlatform({ userAgent: "Mozilla/5.0 (X11; Linux x86_64)" })).toBe("other");
    expect(kbdPlatform({})).toBe("other");
  });

  it("effectiveVariant: password only for Off on Android, otherwise the same object", () => {
    const v = DEFAULT_VARIANT;
    expect(effectiveVariant(v, true, "android")).toEqual({ ...v, attrs: "input-password" });
    expect(effectiveVariant(v, true, "android")).not.toBe(v);
    expect(effectiveVariant(v, false, "android")).toBe(v);
    expect(effectiveVariant(v, true, "ios")).toBe(v);
    expect(effectiveVariant(v, true, "other")).toBe(v);
    expect(effectiveVariant(v, false, "other")).toBe(v);
  });

  it("core behaviour that is independent of the attribute set (a single-line stream): insertText, empty Backspace, Enter dedupe, paste, sentinel", () => {
    const r = rig(PW);
    r.input("a");
    r.input("b");
    expect(r.sent).toEqual(["a", "b"]);
    // the field goes back to rest after every flushed input
    expect(r.sets).toEqual(["", ""]);
    // Backspace on an empty field: no input event follows, the byte is the core's
    expect(r.core.onBeforeInput({ inputType: "deleteContentBackward", data: null, isComposing: false })).toBe(true);
    expect(r.sent.at(-1)).toBe("\x7f");
    // Enter as keydown, then the duplicate beforeinput
    expect(r.key("Enter")).toBe(true);
    expect(r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: false })).toBe(true);
    expect(r.sent.filter((d) => d === "\r")).toHaveLength(1);
    // paste is flattened without bracketed paste
    expect(r.core.onPaste("one\ntwo\n", false)).toBe(true);
    expect(r.sent.at(-1)).toBe("one two");
  });

  it("core behaviour independent of the attribute set, zwsp sentinel: restored and never typed", () => {
    const r = rig({ ...PW, sentinel: "zwsp" });
    expect(r.core.initialValue).toBe(SENTINEL);
    r.input(SENTINEL.slice(1), "deleteContentBackward");
    expect(r.sent).toEqual(["\x7f"]);
    expect(r.sets).toEqual([SENTINEL]);
    r.input(`${SENTINEL}x`);
    expect(r.sent).toEqual(["\x7f", "x"]);
    expect(r.sets).toEqual([SENTINEL, SENTINEL]);
  });
});

describe("text of several lines from the keyboard's clipboard strip", () => {
  /** A core whose element really changes: `insert` is what the browser does with a text that comes at the caret. */
  function strip(opts: { bracketed?: () => boolean; variant?: ProxyVariant; accept?: () => boolean } = {}) {
    const sent: string[] = [];
    const notices: string[] = [];
    const mods = createStickyMods(() => 0);
    const el = { value: "" };
    const core = createProxyCore({
      send: (d) => {
        if (opts.accept && !opts.accept()) return false;
        sent.push(d);
        return true;
      },
      variant: opts.variant ?? DEFAULT_VARIANT,
      setValue: (v) => {
        el.value = v;
      },
      mods,
      onNotice: (m) => notices.push(m),
      ...(opts.bracketed ? { bracketed: opts.bracketed } : {}),
    });
    el.value = core.initialValue;
    const insert = (text: string, isComposing = false): void => {
      el.value += text;
      core.onInput({ value: el.value, inputType: "insertText", data: text, isComposing });
    };
    return { core, sent, notices, mods, el, insert };
  }

  it("goes as one paste where the program takes one, and the next key brings nothing of it again", () => {
    const r = strip({ bracketed: () => true });
    r.insert("one\ntwo\r\nthree\n");
    expect(r.sent).toEqual(["\x1b[200~one\rtwo\rthree\r\x1b[201~"]);
    expect(r.notices).toEqual([]);
    expect(r.el.value).toBe("");
    r.insert("x");
    expect(r.sent.slice(1)).toEqual(["x"]);
  });

  it("goes as one line elsewhere, never as an Enter, and says so; also when nobody can tell", () => {
    for (const bracketed of [() => false, undefined]) {
      const r = strip({ bracketed });
      r.insert("one\n  two\n");
      expect(r.sent).toEqual(["one two"]);
      expect(r.notices).toHaveLength(1);
      r.insert("x");
      expect(r.sent).toEqual(["one two", "x"]);
    }
  });

  it("the resting value of the sentinel variant is no part of it", () => {
    const r = strip({ bracketed: () => true, variant: { send: "every", sentinel: "zwsp", attrs: "textarea" } });
    r.insert("one\ntwo");
    expect(r.sent).toEqual(["\x1b[200~one\rtwo\x1b[201~"]);
    expect(r.el.value).toBe(SENTINEL);
  });

  it("a line break alone, or at the end of one line, is still Enter", () => {
    const r = strip({ bracketed: () => true });
    r.insert("\n");
    r.insert("word\n");
    r.insert("word\r\n");
    r.insert("\n\n");
    expect(r.sent).toEqual(["\r", "word\r", "word\r", "\r\r"]);
    expect(r.notices).toEqual([]);
  });

  it("a composition and a latched Ctrl keep their own way", () => {
    const composed = strip({ bracketed: () => true });
    composed.core.onCompositionStart();
    composed.insert("one\ntwo", true);
    expect(composed.sent).toEqual(["one\rtwo"]);
    const ctrl = strip({ bracketed: () => true });
    ctrl.mods.tap();
    ctrl.insert("c\nd");
    expect(ctrl.sent).toEqual(["\x03\rd"]);
  });

  it("one that was not sent comes again with the next key, once", () => {
    let live = false;
    const r = strip({ bracketed: () => true, accept: () => live });
    r.insert("one\ntwo");
    expect(r.sent).toEqual([]);
    live = true;
    r.insert("x");
    expect(r.sent).toEqual(["\x1b[200~one\rtwox\x1b[201~"]);
  });
});

describe("the agent's own chords from a hardware keyboard", () => {
  function chordRig(harness: string, alt = false) {
    const sent: string[] = [];
    let clock = 1000;
    const line = createDirectLine();
    const core = createProxyCore({
      send: (d) => {
        sent.push(d);
        return true;
      },
      variant: DEFAULT_VARIANT,
      line,
      now: () => clock,
      agentKeys: () => agentKeysNow(harness, undefined, alt),
    });
    const key = (k: string, mods: { ctrlKey?: boolean; shiftKey?: boolean; altKey?: boolean } = { ctrlKey: true }) =>
      core.onKeyDown({ key: k, keyCode: 0, ctrlKey: false, altKey: false, metaKey: false, isComposing: false, ...mods });
    return { core, sent, line, key, tick: (ms: number) => (clock += ms) };
  }

  it("omp gets the bytes the desktop sends", () => {
    const r = chordRig("omp");
    expect(r.key("Enter")).toBe(true);
    expect(r.key("Backspace")).toBe(true);
    expect(r.key("O", { ctrlKey: true, shiftKey: true })).toBe(true);
    expect(r.key("P", { ctrlKey: true, shiftKey: true })).toBe(true);
    expect(r.sent).toEqual(["\x1b[13;5u", "\x1b[127;5u", "\x1b[111;6u", "\x1b[112;6u"]);
  });

  it("Ctrl+Enter is a plain Enter for every other program, and for one that lies over omp", () => {
    for (const r of [chordRig("claude"), chordRig("shell"), chordRig("omp", true)]) {
      r.key("Enter");
      r.key("Backspace");
      expect(r.sent).toEqual(["\r", "\x7f"]);
    }
  });

  it("a plain Enter and a plain Ctrl letter stay what they were for omp", () => {
    const r = chordRig("omp");
    r.key("Enter", {});
    r.key("o");
    expect(r.sent).toEqual(["\r", "\x0f"]);
  });

  it("Ctrl+Enter sends the typed line, so the mirror of it is empty, and the line break the keyboard adds is the same press", () => {
    const r = chordRig("omp");
    r.core.onInput({ value: "hi", inputType: "insertText", data: "hi", isComposing: false });
    expect(r.line.text()).toBe("hi");
    r.key("Enter");
    expect(r.line.text()).toBe("");
    r.tick(20);
    expect(r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: false })).toBe(true);
    expect(r.sent).toEqual(["hi", "\x1b[13;5u"]);
  });
});

describe("the keyboard puts another word in the place of the one before the caret", () => {
  /** What a browser does: the text it changes is the element's, and a key it is left with changes it too. */
  function field(opts: { variant?: ProxyVariant; accept?: () => boolean; hold?: (d: string) => boolean } = {}) {
    const sent: string[] = [];
    const el = { value: "" };
    const mods = createStickyMods(() => 0);
    const line = createDirectLine();
    const core = createProxyCore({
      send: (d) => {
        if (opts.accept && !opts.accept()) return false;
        sent.push(d);
        return true;
      },
      ...(opts.hold ? { hold: opts.hold } : {}),
      variant: opts.variant ?? DEFAULT_VARIANT,
      setValue: (v) => {
        el.value = v;
      },
      getValue: () => el.value,
      mods,
      line,
    });
    el.value = core.initialValue;
    const now = (value: string, inputType: string): void => {
      el.value = value;
      core.onInput({ value, inputType, data: null, isComposing: core.composing });
    };
    const type = (text: string): void => {
      for (const ch of text) now(el.value + ch, "insertText");
    };
    /** The last `n` characters are replaced; fewer when the element has fewer, as in a browser. */
    const replace = (n: number, text: string): void => now(el.value.slice(0, Math.max(0, el.value.length - n)) + text, "insertReplacementText");
    const key = (k: string): void => {
      const took = core.onKeyDown({ key: k, keyCode: 0, ctrlKey: false, altKey: false, metaKey: false, isComposing: false });
      if (!took && k === "Backspace") now(el.value.slice(0, -1), "deleteContentBackward");
    };
    /** What a line editor shows after all that was sent. */
    const shown = (): string => {
      const out: string[] = [];
      for (const ch of sent.join("")) {
        if (ch === "\x7f") out.pop();
        else out.push(ch);
      }
      return out.join("");
    };
    return { core, sent, el, mods, line, type, replace, key, shown };
  }

  it("the same letter with an accent takes the place of the plain one", () => {
    const r = field();
    r.type("e");
    r.replace(1, "è");
    expect(r.sent).toEqual(["e", "\x7fè"]);
    expect(r.shown()).toBe("è");
  });

  it("a word that begins otherwise, after other words, and one that only goes on", () => {
    const r = field();
    r.type("vado perche");
    r.replace(6, "perché ");
    expect(r.shown()).toBe("vado perché ");
    r.type("piu");
    r.replace(3, "Più ");
    r.type("ta");
    r.replace(2, "tardi ");
    expect(r.shown()).toBe("vado perché Più tardi ");
  });

  it("with the sentinel, and for a word that was composed", () => {
    const z = field({ variant: { send: "every", sentinel: "zwsp", attrs: "textarea" } });
    z.type("e");
    z.replace(1, "è");
    expect(z.shown()).toBe("è");
    const c = field();
    c.core.onCompositionStart();
    c.type("cosi");
    c.core.onCompositionEnd({ data: "cosi", value: c.el.value });
    c.replace(4, "così");
    expect(c.shown()).toBe("così");
  });

  it("Backspace takes one letter at a time, in the word and beyond it", () => {
    const r = field();
    r.type("ab");
    for (let i = 0; i < 3; i += 1) r.key("Backspace");
    expect(r.sent).toEqual(["a", "b", "\x7f", "\x7f", "\x7f"]);
    expect(r.el.value).toBe("");
  });

  it("nothing of it is left after an Enter, a key that moves, a paste or a latched Ctrl", () => {
    for (const leave of [
      (r: ReturnType<typeof field>) => r.key("Enter"),
      (r: ReturnType<typeof field>) => r.key("ArrowLeft"),
      (r: ReturnType<typeof field>) => r.key("Tab"),
      (r: ReturnType<typeof field>) => void r.core.onPaste("x", false),
      (r: ReturnType<typeof field>) => r.line.elsewhere(),
      (r: ReturnType<typeof field>) => {
        r.mods.tap();
        r.type("c");
      },
    ]) {
      const r = field();
      r.type("word");
      leave(r);
      expect(r.el.value).toBe("");
      const before = r.sent.length;
      r.type("n");
      expect(r.sent.slice(before)).toEqual(["n"]);
    }
  });

  it("a message sent beside the field ends the word too", () => {
    const r = field();
    r.line.configure("omp", null, "beside-1");
    r.type("word");
    lineFact.moved("beside-1");
    expect(r.el.value).toBe("");
    lineFact.clear("beside-1");
  });

  it("an Enter inside a composition leaves the element alone until the composition ends", () => {
    const r = field();
    r.line.configure("omp", null, "beside-2");
    r.core.onCompositionStart();
    r.type("ciao");
    r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: true });
    expect(r.el.value).toBe("ciao");
    r.core.onCompositionEnd({ data: "ciao", value: r.el.value });
    expect(r.el.value).toBe("");
    expect(r.sent.join("")).toBe("ciao\r");
    lineFact.clear("beside-2");
  });

  it("text that could not be sent is not lost by a key that could", () => {
    let live = true;
    const r = field({ accept: () => live });
    r.type("a");
    live = false;
    r.type("b");
    live = true;
    r.key("Tab");
    r.type("c");
    expect(r.sent).toEqual(["a", "\t", "bc"]);
  });

  it("text that was kept while the connection was away is not taken for text the program has", () => {
    let live = false;
    const r = field({ accept: () => live, hold: () => true });
    r.type("e");
    live = true;
    r.line.elsewhere();
    r.replace(1, "è");
    expect(r.sent).toEqual(["è"]);
  });

  it("an Enter that waited for an answer does not spoil the next word", async () => {
    let yes!: (v: boolean) => void;
    const r = field();
    r.line.configure("claude", () => new Promise<boolean>((res) => (yes = res)), "beside-3");
    r.core.onCompositionStart();
    r.type("/bg");
    r.core.onBeforeInput({ inputType: "insertLineBreak", data: null, isComposing: true });
    // The dialog takes the focus.
    r.core.reset();
    yes(true);
    await Promise.resolve();
    await Promise.resolve();
    const before = r.sent.length;
    r.type("e");
    r.replace(1, "è");
    expect(r.sent.slice(before)).toEqual(["e", "\x7fè"]);
    lineFact.clear("beside-3");
  });

  it("a long line does not stay for ever: dropped at a space, and at the latest at 400 characters", () => {
    const r = field();
    r.type("x".repeat(130));
    expect(r.el.value).toHaveLength(130);
    r.type(" ");
    expect(r.el.value).toBe("");
    r.type("y".repeat(401));
    expect(r.el.value).toBe("");
    expect(r.shown()).toBe(`${"x".repeat(130)} ${"y".repeat(401)}`);
  });

  it("the password field keeps nothing", () => {
    const r = field({ variant: { ...DEFAULT_VARIANT, attrs: "input-password" } });
    r.type("a");
    expect(r.el.value).toBe("");
  });
});
