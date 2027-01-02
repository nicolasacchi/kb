// PHIN0 - the phone's direct-typing input proxy, as a DOM-free state machine.
//
// A kb-owned element's value is diffed against a mirror and the delta goes out
// through the same WS input frames the desktop uses (`{"t":"input","data"}`).
// Nothing here touches the DOM, a socket or storage with typed text: the
// element, the send function and the log sink are all injected, so the golden
// tests run in node. Typed text lives only in memory (the mirror and the
// bounded debug ring the component keeps); the sole persisted value is the
// variant choice.

import { NO_AGENT_KEYS, agentKeyBytes, type AgentKeys } from "../agentKeys";
import { letters } from "../browser/typed";
import { clipboardAction } from "../input";
import type { ConfirmFn } from "./driveApi";
import { initialInputText } from "../initialInput";
import { createDirectLine, type DirectLine } from "./directLine";
import { applyCtrl, type StickyMods } from "./stickyMods";
import { PHONE_DIRECT_KEY } from "./directSeed";

/** The three switchable axes the operator uses to find what works on a given IME. */
export interface ProxyVariant {
  /** `every`: diff on every input event (composition included). `deferred`: interim text is only shown, one diff at compositionend. */
  send: "every" | "deferred";
  /** `zwsp`: the value holds two zero-width spaces so Backspace on an empty field is an event. */
  sentinel: "none" | "zwsp";
  attrs: "textarea" | "input-text" | "input-url" | "textarea-nofill" | "input-password";
}

export const DEFAULT_VARIANT: ProxyVariant = { send: "every", sentinel: "none", attrs: "textarea" };

export const VARIANT_OPTIONS = {
  send: ["every", "deferred"],
  sentinel: ["none", "zwsp"],
  attrs: ["textarea", "input-text", "input-url", "textarea-nofill", "input-password"],
} as const;

export { PHONE_DIRECT_KEY };
export const PHONE_VARIANT_KEY = "kb.term.phoneVariant";

/** Two zero-width spaces: one can be deleted without leaving the field empty. */
export const SENTINEL = "\u200b\u200b";
const ZWSP = "\u200b";

type StorageLike = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/**
 * The direct-typing pref (default ON, opt-out): a stored "0" is OFF, anything
 * else (absent, legacy "1") is ON. `?direct=0` turns it off (and remembers
 * "0"); `?direct=1` turns it on (and clears a remembered "0"). A missing or
 * throwing storage never turns it off by itself; an explicit `?direct=0`
 * still disables it for this page.
 */
export function phoneDirectEnabled(search: string, storage: StorageLike | null): boolean {
  let q: string | null = null;
  try {
    q = new URLSearchParams(search).get("direct");
  } catch {
    q = null;
  }
  if (q === "1") {
    try {
      storage?.removeItem(PHONE_DIRECT_KEY);
    } catch {
      // the stale opt-out just stays
    }
    return true;
  }
  if (q === "0") {
    try {
      storage?.setItem(PHONE_DIRECT_KEY, "0");
    } catch {
      // the opt-out is just not remembered
    }
    return false;
  }
  try {
    return storage?.getItem(PHONE_DIRECT_KEY) !== "0";
  } catch {
    return true;
  }
}

/** The debug strip's switch (`?inputdebug=1`); never persisted. */
export function inputDebugEnabled(search: string): boolean {
  try {
    return new URLSearchParams(search).get("inputdebug") === "1";
  } catch {
    return false;
  }
}

function isVariant(v: unknown): v is ProxyVariant {
  if (typeof v !== "object" || v === null) return false;
  const o = v as Record<string, unknown>;
  return (
    (VARIANT_OPTIONS.send as readonly unknown[]).includes(o.send) &&
    (VARIANT_OPTIONS.sentinel as readonly unknown[]).includes(o.sentinel) &&
    (VARIANT_OPTIONS.attrs as readonly unknown[]).includes(o.attrs)
  );
}

/** The remembered variant, or the default when absent, malformed or unreadable. */
export function readVariant(storage: StorageLike | null): ProxyVariant {
  try {
    const raw = storage?.getItem(PHONE_VARIANT_KEY);
    if (!raw) return DEFAULT_VARIANT;
    const v: unknown = JSON.parse(raw);
    return isVariant(v) ? { send: v.send, sentinel: v.sentinel, attrs: v.attrs } : DEFAULT_VARIANT;
  } catch {
    return DEFAULT_VARIANT;
  }
}

export function writeVariant(storage: StorageLike | null, v: ProxyVariant): void {
  try {
    storage?.setItem(PHONE_VARIANT_KEY, JSON.stringify(v));
  } catch {
    // not remembered
  }
}

/** The element attributes of one attribute set. */
export function attrsFor(kind: ProxyVariant["attrs"]): { tag: "textarea" | "input"; attrs: Record<string, string> } {
  const base: Record<string, string> = {
    autocapitalize: "off",
    autocorrect: "off",
    spellcheck: "false",
    autocomplete: "off",
    enterkeyhint: "enter",
    inputmode: "text",
  };
  if (kind === "input-text") return { tag: "input", attrs: { ...base, type: "text" } };
  if (kind === "input-url") return { tag: "input", attrs: { ...base, type: "url" } };
  if (kind === "textarea-nofill") {
    return { tag: "textarea", attrs: { ...base, name: "kb-term-proxy", "data-lpignore": "true", "data-1p-ignore": "true" } };
  }
  if (kind === "input-password") {
    // The web twin of Android's visible-password / no-suggestions input type: Gboard shows no
    // suggestion strip and does no autocorrect for it. No name or id, so nothing looks like a
    // credential field; the data-* hints ask the common password managers to stay out.
    return {
      tag: "input",
      attrs: {
        ...base,
        type: "password",
        autocomplete: "new-password",
        "data-lpignore": "true",
        "data-1p-ignore": "true",
        "data-bwignore": "true",
        "data-form-type": "other",
      },
    };
  }
  return { tag: "textarea", attrs: base };
}

export type KbdPlatform = "android" | "ios" | "other";

/** Which soft keyboard family the browser is on (pure: the navigator is passed in). */
export function kbdPlatform(nav: { userAgent?: string; platform?: string; maxTouchPoints?: number }): KbdPlatform {
  const ua = nav.userAgent ?? "";
  if (/Android/.test(ua)) return "android";
  if (/iPhone|iPad|iPod/.test(ua)) return "ios";
  // iPadOS reports a desktop Mac user agent; only touch points tell it apart.
  if (nav.platform === "MacIntel" && (nav.maxTouchPoints ?? 0) > 1) return "ios";
  return "other";
}

/**
 * The variant the element actually uses: the stored one, unless the operator turned keyboard
 * suggestions off AND this is Android (the only platform where the password input type helps
 * and costs nothing visible). Anywhere else the stored variant comes back as the same object.
 */
export function effectiveVariant(v: ProxyVariant, suggestionsOff: boolean, p: KbdPlatform): ProxyVariant {
  if (suggestionsOff && p === "android") return { ...v, attrs: "input-password" };
  return v;
}

/**
 * What changed between two values, in letters as a person counts them: `del`
 * is how many of `prev` come after the common start, `ins` is the rest of
 * `next`. An emoji of several code points is one letter: a program takes it
 * away with one DEL, and a second one would take the letter before it.
 */
export function diffValue(prev: string, next: string): { del: number; ins: string } {
  const a = letters(prev);
  const b = letters(next);
  let i = 0;
  const n = Math.min(a.length, b.length);
  while (i < n && a[i] === b[i]) i += 1;
  return { del: a.length - i, ins: b.slice(i).join("") };
}

/** Normalise typed newlines to the Enter key's byte. */
export function newlinesToCr(s: string): string {
  return s.replace(/\r\n|\n/g, "\r");
}

/** DELs for the removed letters, then the inserted text (newlines as Enter). */
export function encodeDiff(d: { del: number; ins: string }): string {
  return "\x7f".repeat(d.del) + newlinesToCr(d.ins);
}

/**
 * An inserted text of several lines: a line break and something visible, more than the one break at its end (a
 * keyboard may commit a word and Enter together). Nobody types that in one go: it comes from the clipboard strip
 * of the keyboard, which fires no paste event.
 */
export function isLinesInsert(ins: string): boolean {
  const body = ins.replace(/(?:\r\n|\r|\n)$/, "");
  return /[\r\n]/.test(body) && /\S/.test(body);
}

/** Control characters shown as visible escapes (the debug strip never holds a raw control). */
export function escapeCtl(s: string): string {
  let out = "";
  for (const ch of s) {
    const c = ch.codePointAt(0) ?? 0;
    if (ch === "\\") out += "\\\\";
    else if (c === 0x0d) out += "\\r";
    else if (c === 0x0a) out += "\\n";
    else if (c === 0x09) out += "\\t";
    else if (c === 0x1b) out += "\\e";
    else if (c === 0x7f) out += "\\x7f";
    else if (c < 0x20) out += `\\x${c.toString(16).padStart(2, "0")}`;
    else if (c === 0x200b) out += "\\u200b";
    else out += ch;
  }
  return out;
}

export interface DebugEvent {
  type: string;
  inputType: string;
  data: string;
  keyCode: number;
  composing: boolean;
  /** What went out for this event (escaped), `dropped` when the socket refused it. */
  bytes: string;
  /** UTF-8 bytes this event sent (0 when nothing went out). */
  n: number;
}

export interface BeforeInputEv {
  inputType: string;
  data: string | null;
  isComposing: boolean;
}
export interface InputEv extends BeforeInputEv {
  /** The element's value after the event. */
  value: string;
}
export interface KeyEv {
  key: string;
  keyCode: number;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  isComposing: boolean;
  /** PHIN1: absent = false (Ctrl+Shift+C / Ctrl+Shift+V are the clipboard chords). */
  shiftKey?: boolean;
}

export interface ProxyCoreOptions {
  /** One WS input frame; false when it was not sent (not live). */
  send: (data: string) => boolean;
  /** What `send` refused: true when somebody took it over (the connection is away and the text is kept), so it counts as typed. */
  hold?: (data: string) => boolean;
  variant: ProxyVariant;
  log?: (e: DebugEvent) => void;
  /** The element's value must become this (sentinel restore / clear). */
  setValue?: (v: string) => void;
  /** Injectable clock for the Enter keydown + beforeinput dedupe. */
  now?: () => number;
  /** PHIN1: the element's current value, so an Enter during a composition can flush the composed text first. */
  getValue?: () => string;
  /** PHIN1: the terminal has a selection (Ctrl/Cmd+C then copies instead of sending ^C). */
  hasSelection?: () => boolean;
  /** PHIN1: copy the terminal selection to the clipboard. */
  copy?: () => void;
  /** PHIN2: the sticky Ctrl latch; applies to the next discrete insertion, never to a composition. */
  mods?: Pick<StickyMods, "consume">;
  /** PHIN2: the typed-line mirror shared with the key bar (default: the core's own, configured from `harness`/`confirm`). */
  line?: DirectLine;
  /** PHIN2: the harness and confirm host the typed `/bg` Enter guard asks (ignored when `line` is given). */
  harness?: string;
  confirm?: ConfirmFn | null;
  /** PHINPREF: a one-line notice for the operator (a multi-line paste was flattened); absent = silent. */
  onNotice?: (msg: string) => void;
  /** The chords the agent on the screen reads in a form of their own (a hardware keyboard), asked at each key; absent = none. */
  agentKeys?: () => AgentKeys;
  /** The program takes a paste as one piece now (bracketed paste). For text of several lines that comes without a paste event; absent = no. */
  bracketed?: () => boolean;
}

/** What the operator is told when a multi-line paste is flattened (no bracketed paste in this pane). */
export const FLATTENED_PASTE_NOTICE = "Pasted as one line: this pane did not enable bracketed paste.";

/**
 * The typed text stays in the element while it may still be changed: a keyboard that offers another word, or the same
 * letter with an accent, puts it in the place of the one before the caret, and what is not there it cannot replace.
 * After so many characters it is dropped at the next space, and at the latest at the second number.
 */
const KEEP_TO_SPACE = 120;
const KEEP_MAX = 400;

/** The window in which a beforeinput Enter after a keydown Enter is the same press. */
export const ENTER_PAIR_MS = 300;

const ARROWS: Record<string, string> = { ArrowUp: "\x1b[A", ArrowDown: "\x1b[B", ArrowRight: "\x1b[C", ArrowLeft: "\x1b[D" };
/** PHIN2: the arrows with the sticky Ctrl latch applied. */
const CTRL_ARROWS: Record<string, string> = { ArrowUp: "\x1b[1;5A", ArrowDown: "\x1b[1;5B", ArrowRight: "\x1b[1;5C", ArrowLeft: "\x1b[1;5D" };

export interface ProxyCore {
  /** The value the element must start with. */
  initialValue: string;
  onBeforeInput(e: BeforeInputEv): boolean;
  onInput(e: InputEv): void;
  onCompositionStart(): void;
  onCompositionEnd(e: { data: string | null; value: string }): void;
  onKeyDown(e: KeyEv): boolean;
  /** Returns true when the event was consumed (the caller prevents default). */
  onPaste(text: string, bracketed: boolean): boolean;
  /** Forget the mirror and put the element back to its resting value. */
  reset(): void;
  readonly composing: boolean;
  /** UTF-8 bytes actually sent so far. */
  readonly sentBytes: number;
}

export function createProxyCore(opts: ProxyCoreOptions): ProxyCore {
  const { variant } = opts;
  const now = opts.now ?? (() => Date.now());
  const rest = variant.sentinel === "zwsp" ? SENTINEL : "";
  let mirror = rest;
  let composing = false;
  /** The text in the element is done with, but a composition still holds it: dropped when that ends. */
  let done = false;
  let enterAt = -Infinity;
  let sentBytes = 0;
  const enc = new TextEncoder();
  const line = opts.line ?? createDirectLine();
  if (!opts.line) line.configure(opts.harness ?? "", opts.confirm ?? null);

  const log = (type: string, inputType: string, data: string | null, keyCode: number, comp: boolean, bytes: string, n = 0): void => {
    opts.log?.({ type, inputType, data: escapeCtl(data ?? ""), keyCode, composing: comp, bytes: escapeCtl(bytes), n });
  };

  /** Send once; a refusal is logged and leaves every mirror untouched. */
  const emit = (
    bytes: string,
    type: string,
    inputType: string,
    data: string | null,
    keyCode: number,
    comp: boolean,
    track: string = bytes,
  ): boolean => {
    if (bytes === "") {
      log(type, inputType, data, keyCode, comp, "");
      return true;
    }
    if (!opts.send(bytes)) {
      if (opts.hold?.(bytes) === true) {
        // The element moves on, or the next letter would bring this text a second time. The line mirror does not:
        // the program has none of it, and an Enter pressed no Enter.
        log(type, inputType, data, keyCode, comp, "held");
        return bytes !== "\r";
      }
      log(type, inputType, data, keyCode, comp, "dropped");
      return false;
    }
    const n = enc.encode(bytes).length;
    sentBytes += n;
    line.feed(track);
    log(type, inputType, data, keyCode, comp, bytes, n);
    return true;
  };

  const settle = (): void => {
    if (composing) return;
    done = false;
    if (opts.setValue) opts.setValue(rest);
    mirror = rest;
  };

  /** After an Enter, a key that moves, a paste: the program's cursor may not stand behind this text any more. */
  const forget = (): void => {
    if (composing || done) done = true;
    // Text that could not be sent yet is in the element and not in the mirror: it stays for the next key.
    else if (mirror !== rest && (opts.getValue?.() ?? mirror) === mirror) settle();
  };
  line.onElsewhere = forget;

  /** Whether the element keeps `next`. Not in the password field: no suggestions there, and nothing should look like a password. */
  const keeps = (next: string, ins: string, ctrl: boolean): boolean =>
    !done &&
    !ctrl &&
    variant.attrs !== "input-password" &&
    next.startsWith(rest) &&
    !/[\r\n]/.test(ins) &&
    next.length <= (/\s$/.test(next) ? KEEP_TO_SPACE : KEEP_MAX);

  /** One paste: bracketed where the program takes it so, else as one line, with a word about it. False when it was not sent. */
  const sendPaste = (text: string, bracketed: boolean, type: string, inputType: string): boolean => {
    // PHINPREF: without bracketed paste a CR in the body is Enter, which would submit line by line.
    // Same rule as the desktop initial-input paste: trailing newline dropped, interior breaks to a space.
    let flattened = false;
    if (!bracketed && /[\r\n]/.test(text)) {
      text = initialInputText(text);
      flattened = true;
    }
    const body = newlinesToCr(text);
    if (body === "") return true;
    if (flattened) opts.onNotice?.(FLATTENED_PASTE_NOTICE);
    return emit(bracketed ? `\x1b[200~${body}\x1b[201~` : body, type, inputType, text, 0, false, body);
  };

  /** Diff the element's value against the mirror and send the delta. */
  const flush = (
    value: string,
    type: string,
    inputType: string,
    data: string | null,
    comp: boolean,
    settleAfter = true,
    ctrlOk = !comp,
  ): void => {
    const next = value;
    const d = diffValue(mirror, next);
    // A zero-width space the user (or the IME) inserted is never typed text.
    const ins = variant.sentinel === "zwsp" ? d.ins.split(ZWSP).join("") : d.ins;
    // PHIN2: Ctrl rides a discrete insertion only; composed text goes out plain and the latch stays armed.
    const ctrl = ctrlOk && ins !== "" && opts.mods?.consume() === true;
    if (type === "input" && !comp && !ctrl && d.del === 0 && isLinesInsert(ins)) {
      // Typed, each line break would be an Enter: several messages instead of one text.
      if (!sendPaste(ins, opts.bracketed?.() === true, type, inputType)) return;
    } else {
      const bytes = "\x7f".repeat(d.del) + (ctrl ? applyCtrl(newlinesToCr(ins)).out : newlinesToCr(ins));
      if (!emit(bytes, type, inputType, data, 0, comp)) return;
    }
    mirror = next;
    if (settleAfter && !composing && !keeps(next, ins, ctrl)) settle();
  };

  /** PHIN2: one Enter through the shared guard (a typed `/bg` on claude asks first). */
  const sendEnter = (type: string, inputType: string, data: string | null, keyCode: number, comp: boolean): void => {
    if (!line.pending) opts.mods?.consume();
    line.enter(() => {
      const ok = emit("\r", type, inputType, data, keyCode, comp);
      // The composition that this Enter cut short still ends by itself, with its text in the element.
      if (comp && mirror !== rest) done = true;
      else forget();
      return ok;
    });
  };

  return {
    initialValue: rest,
    get composing() {
      return composing;
    },
    get sentBytes() {
      return sentBytes;
    },
    onBeforeInput(e) {
      const t = e.inputType;
      if (t === "insertLineBreak" || t === "insertParagraph") {
        if (now() - enterAt <= ENTER_PAIR_MS) {
          enterAt = -Infinity;
          log("beforeinput", t, e.data, 0, e.isComposing, "dup");
          return true;
        }
        const cut = composing || e.isComposing;
        if (cut && opts.getValue) {
          // PHIN1: the composed text goes out BEFORE the carriage return. The composition
          // is over for the diff; the element keeps its value, so the compositionend that
          // follows diffs against an equal mirror and sends nothing.
          composing = false;
          flush(opts.getValue(), "beforeinput", t, e.data, false, false, false);
        }
        sendEnter("beforeinput", t, e.data, 0, cut);
        return true;
      }
      if (t === "deleteContentBackward" && !composing && !e.isComposing && mirror === "") {
        // Nothing to delete locally, so no input event will follow: the byte is ours to send.
        emit("\x7f", "beforeinput", t, e.data, 0, false);
        return true;
      }
      log("beforeinput", t, e.data, 0, e.isComposing, "");
      return false;
    },
    onInput(e) {
      const comp = composing || e.isComposing;
      if (comp && variant.send === "deferred") {
        log("input", e.inputType, e.value, 0, true, "interim");
        return;
      }
      flush(e.value, "input", e.inputType, e.data, comp);
    },
    onCompositionStart() {
      composing = true;
      log("compositionstart", "", "", 0, true, "");
    },
    onCompositionEnd(e) {
      composing = false;
      flush(e.value, "compositionend", "", e.data, false, true, false);
    },
    onKeyDown(e) {
      if (e.keyCode === 229 || e.isComposing || composing) {
        log("keydown", "", e.key, e.keyCode, true, "");
        return false;
      }
      const own = agentKeyBytes({ ...e, shiftKey: e.shiftKey === true }, opts.agentKeys?.() ?? NO_AGENT_KEYS);
      if (own !== null) {
        const enter = e.key === "Enter";
        if (enter) enterAt = now();
        // With Enter the typed line went out, whatever the key's bytes are.
        emit(own, "keydown", "", e.key, e.keyCode, false, enter ? "\r" : own);
        forget();
        return true;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey) {
        // PHIN1: the desktop's clipboard chords. Copy sends nothing; paste is left to the
        // browser's paste event (onPaste), so the key itself must not be consumed.
        const act = clipboardAction(
          { type: "keydown", key: e.key, ctrlKey: e.ctrlKey, metaKey: e.metaKey, shiftKey: e.shiftKey === true, altKey: false },
          opts.hasSelection?.() ?? false,
        );
        if (act === "copy") {
          opts.copy?.();
          log("keydown", "", e.key, e.keyCode, false, "");
          return true;
        }
        if (act === "paste" || e.key.toLowerCase() === "v") {
          log("keydown", "", e.key, e.keyCode, false, "");
          return false;
        }
      }
      let bytes: string | null = null;
      if (e.key === "Enter") {
        enterAt = now();
        sendEnter("keydown", "", e.key, e.keyCode, false);
        return true;
      } else if (e.key === "Backspace") {
        if (!e.ctrlKey && !e.altKey && !e.metaKey && mirror.length > rest.length) {
          // The browser takes the letter out of the element, and the diff sends the byte.
          opts.mods?.consume();
          log("keydown", "", e.key, e.keyCode, false, "");
          return false;
        }
        bytes = "\x7f";
      }
      else if (e.key === "Tab") bytes = "\t";
      else if (e.key === "Escape") bytes = "\x1b";
      else if (ARROWS[e.key] !== undefined && !e.ctrlKey && !e.altKey && !e.metaKey) bytes = ARROWS[e.key] ?? null;
      else if (e.ctrlKey && !e.altKey && !e.metaKey && /^[a-zA-Z]$/.test(e.key)) {
        bytes = String.fromCharCode(e.key.toLowerCase().charCodeAt(0) & 0x1f);
      }
      if (bytes === null) {
        log("keydown", "", e.key, e.keyCode, false, "");
        return false;
      }
      // PHIN2: a latched Ctrl applies to this special key too (arrows take the modified form, the rest go plain).
      if (!e.ctrlKey && !e.altKey && !e.metaKey && opts.mods?.consume() === true) bytes = CTRL_ARROWS[e.key] ?? bytes;
      emit(bytes, "keydown", "", e.key, e.keyCode, false);
      forget();
      return true;
    },
    onPaste(text, bracketed) {
      sendPaste(text, bracketed, "paste", "");
      forget();
      return true;
    },
    reset() {
      composing = false;
      done = false;
      enterAt = -Infinity;
      opts.setValue?.(rest);
      mirror = rest;
      line.reset();
    },
  };
}
