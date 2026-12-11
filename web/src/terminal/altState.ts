// ALTSCREEN1 - what the program in the pane has asked of the terminal, read from
// the stream itself. xterm keeps its mouse-tracking mode private, so this module
// watches the DECSET/DECRST sequences (`CSI ? Pm h|l`) through the parser and
// keeps a tiny per-terminal record: is the alternate screen up, which mouse
// protocol is on, and is the SGR encoding on.
//
// Module-local state keyed by the terminal object (a WeakMap), never TanStack
// (#23: terminal bytes and what they imply stay out of the query cache). The
// module is structural: it imports nothing from `@xterm/*` (the static-import
// ratchet), a fake terminal in a test is a plain object.
//
// The handlers return false, so xterm still acts on every sequence. One thing
// xterm does NOT do on its own is clear mouse tracking when the program leaves
// the alternate screen: a program that died without resetting its modes would
// leave the main screen in mouse mode (the wheel then sends reports to nobody
// and scroll-back is dead). On `?47l/?1047l/?1049l` this module writes the mouse
// resets once the current chunk is parsed, unless the program re-enabled mouse
// tracking in the same chunk.

export type MouseMode = "none" | "x10" | "vt200" | "drag" | "any";

export interface AltState {
  /** The alternate screen is up. */
  alt: boolean;
  /** The strongest mouse protocol the program has enabled (x10 < vt200 < drag < any). */
  mouse: MouseMode;
  /** SGR (`?1006`) encoding on: reports are `CSI < b ; c ; r M|m`. */
  sgr: boolean;
}

export const NO_ALT: Readonly<AltState> = Object.freeze({ alt: false, mouse: "none", sgr: false });

type Params = (number | number[])[];
interface CsiId {
  prefix?: string;
  intermediates?: string;
  final: string;
}

/** The slice of xterm's Terminal this module touches. */
export interface AltTerm {
  readonly parser: {
    registerCsiHandler(id: CsiId, cb: (params: Params) => boolean | Promise<boolean>): { dispose(): void };
  };
  write(data: string): void;
  /** Present on a real terminal: the authoritative "which screen" answer. */
  readonly buffer?: { readonly active: { readonly type: string } };
}

export interface AltHandle {
  get(): AltState;
  /** A full terminal reset (the session's `reset` frame) clears the record. */
  reset(): void;
  dispose(): void;
}

const MOUSE_MODES: Readonly<Record<number, MouseMode>> = { 9: "x10", 1000: "vt200", 1002: "drag", 1003: "any" };
const MOUSE_RANK: Readonly<Record<MouseMode, number>> = { none: 0, x10: 1, vt200: 2, drag: 3, any: 4 };
const ALT_MODES: ReadonlySet<number> = new Set([47, 1047, 1049]);

/** The sequence that clears every mouse protocol and the SGR encoding in xterm. */
export const MOUSE_RESET = "\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l";

const tracked = new WeakMap<object, AltState>();

/** The record for `term`; `NO_ALT` for a terminal nobody attached (tests, fakes). */
export function altStateOf(term: object | null | undefined): AltState {
  if (!term) return NO_ALT;
  const s = tracked.get(term);
  if (!s) return NO_ALT;
  const t = (term as Partial<AltTerm>).buffer?.active.type;
  // The buffer is the authority on WHICH SCREEN; the parser record only adds the modes.
  return t === undefined ? { ...s } : { ...s, alt: t === "alternate" };
}

/** Flat numeric params of one DECSET/DECRST sequence. */
function modesOf(params: Params): number[] {
  const out: number[] = [];
  for (const p of params) {
    if (Array.isArray(p)) out.push(...p);
    else out.push(p);
  }
  return out;
}

export function attachAltState(term: AltTerm, onChange?: (s: AltState) => void): AltHandle {
  const state: AltState = { alt: false, mouse: "none", sgr: false };
  tracked.set(term, state);
  let pendingClear = false;
  let last = "";
  /** Tell the caller when what it shows could differ (not on every sequence). */
  const changed = (): void => {
    if (!onChange) return;
    const sig = `${state.alt ? 1 : 0}${state.mouse}${state.sgr ? 1 : 0}`;
    if (sig === last) return;
    last = sig;
    onChange(altStateOf(term));
  };

  const flush = (): void => {
    if (!pendingClear) return;
    pendingClear = false;
    const onAlt = term.buffer ? term.buffer.active.type === "alternate" : state.alt;
    if (onAlt) return;
    if (state.mouse === "none" && !state.sgr) return;
    state.mouse = "none";
    state.sgr = false;
    // Written after the chunk that carried `?1049l` (never re-entrantly from the handler).
    term.write(MOUSE_RESET);
    changed();
  };

  const set = (params: Params): boolean => {
    for (const m of modesOf(params)) {
      if (ALT_MODES.has(m)) state.alt = true;
      else if (m in MOUSE_MODES) {
        const next = MOUSE_MODES[m] as MouseMode;
        // xterm replaces the protocol; the last enable wins.
        state.mouse = next;
        pendingClear = false;
      } else if (m === 1006) state.sgr = true;
    }
    changed();
    return false;
  };

  const reset = (params: Params): boolean => {
    for (const m of modesOf(params)) {
      if (ALT_MODES.has(m)) {
        state.alt = false;
        pendingClear = true;
        queueMicrotask(flush);
      } else if (m in MOUSE_MODES) state.mouse = "none";
      else if (m === 1006) state.sgr = false;
    }
    changed();
    return false;
  };

  // A fake terminal in a test may have a parser with no CSI hook: then there is nothing to track.
  const canHook = typeof term.parser?.registerCsiHandler === "function";
  const subs = canHook
    ? [
        term.parser.registerCsiHandler({ prefix: "?", final: "h" }, set),
        term.parser.registerCsiHandler({ prefix: "?", final: "l" }, reset),
      ]
    : [];

  return {
    get: () => altStateOf(term),
    reset: () => {
      state.alt = false;
      state.mouse = "none";
      state.sgr = false;
      pendingClear = false;
      changed();
    },
    dispose: () => {
      for (const s of subs) s.dispose();
      tracked.delete(term);
    },
  };
}

/** Rank helper: does the program want wheel reports at all? */
export function wantsWheelReports(s: AltState): boolean {
  return s.mouse !== "none" && MOUSE_RANK[s.mouse] >= MOUSE_RANK.vt200;
}

const clamp = (n: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, Math.trunc(n)));

/**
 * One SGR wheel report (press only), at a 1-based cell. Button 64 is up, 65
 * down. `cols`/`rows` clamp the cell into the grid.
 */
export function sgrWheel(up: boolean, col: number, row: number, cols: number, rows: number): string {
  return `\x1b[<${up ? 64 : 65};${clamp(col, 1, Math.max(1, cols))};${clamp(row, 1, Math.max(1, rows))}M`;
}

/** A left click: press then release at a 1-based cell. */
export function sgrClick(col: number, row: number, cols: number, rows: number): string {
  const c = clamp(col, 1, Math.max(1, cols));
  const r = clamp(row, 1, Math.max(1, rows));
  return `\x1b[<0;${c};${r}M\x1b[<0;${c};${r}m`;
}

export const PGUP = "\x1b[5~";
export const PGDN = "\x1b[6~";
