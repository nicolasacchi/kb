// kb-term tap: withhold/route stage (stage 6, after T4 graphics extraction,
// before ring/twin numbering). A state machine that walks sequences byte by
// byte and copies the text between them in whole spans; the machine state
// persists across chunks and joins (it sits upstream of ring/twin, so a join
// never splits it) and there are no timers.
//
// On the main screen the tap withholds viewer-hostile sequences from the
// shared stream:
//   - mouse enables (CSI ? Pm h for the mouse modes below)
//   - kitty keyboard push/pop/set (CSI > Pn u, CSI < Pn u, CSI = ... u)
//   - OSC 52 clipboard sets (rerouted as side events, never in the ring)
// On the alt screen everything passes. Resets pass. The twin is fed the
// post-withhold stream, so a viewer (or the twin's serialized mode tail)
// can never be switched into a mouse mode that eats wheel scrolling.
//
// Held-back bytes are bounded: CSI <= 64 B; an OSC is decided within 3
// bytes ("52;" prefix), so at most 3 OSC bytes are ever held before the
// sequence either streams verbatim or is collected as OSC 52. Over-cap
// CSI passes verbatim, EXCEPT OSC 52 whose payload never enters the ring
// path (streamed through the router) and is dropped entirely above 1 MiB.
//
// Alt state seeding and the alt-exit mouse reset (FSR2). The alt flag starts
// false and is otherwise learned only from the stream, so a tap that is
// (re)started while the pane is ALREADY on the alternate screen would strip
// the app's next mouse enable as a main-screen one: `setAlt` lets the
// caller seed it from tmux's own `alternate_on`. With `resetMouseOnAltExit`
// a leave-alt sequence (?1049/?1047/?47 l) is followed by the mouse resets,
// so an app that exits or crashes WITHOUT resetting its mouse modes cannot
// leave the shared viewers in a mouse mode on the main screen (the wheel
// would stop scrolling the scroll-back). Off by default: the viewers' tap
// turns it on; the exhaustive split tests keep their byte-exact output.
//
// Also tracked here (it sees every CSI): the alt screen (CSI ? 1049/1047/47
// h|l) and synchronized output (CSI ?2026h/l), which T7 joins use as the
// quiescent-point signal. The bytes of a synchronized frame are NOT held
// back: they pass to the ring, the twin and the live viewers as they arrive,
// and only the flag tracks the frame. A frame the producer leaves open is
// bounded by the caller (viewers.ts SYNC_STALL_MS: no producer byte for that
// long), which ends it through `endStalledSync`; the clock stays outside
// this stage.

import { GrowBuf } from './graphics.ts';

export interface ClipboardEvent {
  /** Ring head at the moment of removal: the offset the event applies at. */
  offset: number;
  data_b64: string;
}

interface PushCtx {
  out: GrowBuf;
  clipboards: ClipboardEvent[];
  headAtStart: number;
}

export interface WithholdResult {
  /** Safe to keep: fresh bytes, or the pushed chunk itself when nothing in it
   * needed judging. Never a view of a buffer this stage reuses. */
  bytes: Uint8Array;
  clipboards: ClipboardEvent[];
}

const ESC = 0x1b;
const BEL = 0x07;
const CAN = 0x18;
const SUB = 0x1a;
const BS = 0x5c;

const CSI_CAP = 64;
const OSC52_CAP = 1024 * 1024;

const MOUSE_MODES = new Set([9, 1000, 1001, 1002, 1003, 1005, 1006, 1015, 1016]);
const ALT_MODES = new Set([47, 1047, 1049]);
const SYNC_MODE = 2026;

const OSC52 = '52;';

type State = 'ground' | 'esc' | 'escOpen' | 'csi' | 'csiOvercap' | 'osc' | 'oscEsc' | 'str' | 'strEsc';

export interface WithholderOpts {
  /** Initial alternate-screen state (default false). */
  alt?: boolean;
  /** Emit the mouse resets after a leave-alt sequence (default false). */
  resetMouseOnAltExit?: boolean;
}

/** CSI ? 1000;1002;1003;1005;1006;1015;1016 l, the reset a leave-alt appends. */
const MOUSE_RESET = [ESC, 0x5b, 0x3f, ...Array.from('1000;1002;1003;1005;1006;1015;1016l', (ch) => ch.charCodeAt(0))];

/** CSI ? 2026 l, the frame end `endStalledSync` emits. */
const SYNC_END = [ESC, 0x5b, 0x3f, ...Array.from(`${SYNC_MODE}l`, (ch) => ch.charCodeAt(0))];

export class Withholder {
  private readonly resetMouseOnAltExit: boolean;

  constructor(opts: WithholderOpts = {}) {
    this.altScreen = opts.alt ?? false;
    this.resetMouseOnAltExit = opts.resetMouseOnAltExit ?? false;
  }

  /** Seed (or correct) the alternate-screen flag from outside the stream. */
  setAlt(on: boolean): void {
    this.altScreen = on;
  }

  private state: State = 'ground';
  private csi: number[] = [];
  private readonly osc = new GrowBuf();
  /** Output of the push in progress; results carry a copy of it. */
  private readonly out = new GrowBuf();
  /** 0 = undecided, 1 = OSC 52 (collecting), 2 = other (streaming verbatim), 3 = OSC 52 over cap (dropping). */
  private oscKind = 0;
  private altScreen = false;
  private syncModeOn = false;

  /** Whether the machine is currently inside the alt screen. */
  get alt(): boolean {
    return this.altScreen;
  }

  /** Synchronized output (?2026h) currently active on the source stream. */
  get syncOn(): boolean {
    return this.syncModeOn;
  }

  /** Held-back bytes not yet decided/emitted: <= CSI_CAP, or an OSC prefix of <= 3 bytes. */
  pending(): number {
    return this.csi.length + this.osc.length + (this.state === 'esc' || this.state === 'oscEsc' || this.state === 'strEsc' ? 1 : 0);
  }

  /**
   * End a synchronized frame its producer left open. The caller decides
   * WHEN (it owns the clock and the stall bound) and must emit the returned
   * `CSI ? 2026 l` as the next bytes of the shared stream: the receivers
   * (twin and viewers) got the frame's `h`, so only a reset in the stream
   * lets them leave the mode. Nothing else is owed, since a frame's bytes
   * are never held back.
   *
   * Returns no bytes and leaves the frame open when sync is off, or while
   * part of an unfinished sequence is already out (a forwarded string, a
   * streamed OSC, an over-cap CSI, an escape waiting for its final byte): a
   * reset spliced there would corrupt it. A held escape is no obstacle, none
   * of its bytes are out yet, so the reset lands ahead of it and the escape
   * is still judged whole. Characters are not tracked here: the caller knows
   * when the stream ends on part of a UTF-8 character.
   *
   * `resent`: the caller cancels the unfinished sequence ahead of the reset
   * and sends its bytes again after it. The reset is then safe anywhere, and
   * this machine goes on inside the sequence, as the receivers do.
   *
   * Afterwards the machine is in the ordinary sync-off state: the
   * producer's own late `l` passes like any redundant reset (once, never a
   * replay) and its next `h` opens a new frame.
   */
  endStalledSync(resent = false): Uint8Array {
    if (!this.syncModeOn || (!resent && this.midEmittedSequence())) return new Uint8Array(0);
    this.syncModeOn = false;
    return Uint8Array.from(SYNC_END);
  }

  /** Whether the emitted stream currently ends inside an unfinished sequence.
   * This machine saw every emitted byte and is never reset, so the answer
   * holds across a reseed (the join gate's ground tracker is reset there). */
  private midEmittedSequence(): boolean {
    switch (this.state) {
      case 'escOpen':
      case 'csiOvercap':
      case 'str':
      case 'strEsc':
        return true;
      case 'osc':
      case 'oscEsc':
        return this.oscKind === 2;
      default:
        return false;
    }
  }

  /**
   * Push one chunk. `headAtStart` is the ring head before this chunk's
   * emitted bytes land; each clipboard offset is headAtStart + emitted bytes
   * at the moment of removal (the queue-time offset the viewer applies at).
   *
   * A chunk of plain text comes back as the same array, so the caller must
   * hand over chunks it does not write to again.
   */
  push(chunk: Uint8Array, headAtStart = 0): WithholdResult {
    const clipboards: ClipboardEvent[] = [];
    if (this.state === 'ground' && chunk.indexOf(ESC) === -1) return { bytes: chunk, clipboards };
    const out = this.out;
    out.reset();
    const ctx: PushCtx = { out, clipboards, headAtStart };
    let i = 0;
    while (i < chunk.length) {
      if (this.state === 'ground') {
        // Only an ESC leaves ground. Every other byte passes, controls and
        // high bytes included, so the text before it is copied at once.
        const esc = chunk.indexOf(ESC, i);
        const end = esc === -1 ? chunk.length : esc;
        if (end > i) out.pushBytes(chunk.subarray(i, end));
        if (esc === -1) break;
        this.state = 'esc'; // held: the escape completes before anything emits
        i = esc + 1;
        continue;
      }
      const reprocess = this.feedByte(chunk[i], ctx);
      if (reprocess) {
        // byte consumed as an ESC aborted by a new ESC: the byte is the start
        // of the new escape; re-feed it in the esc state without advancing.
        this.state = 'esc';
        this.csi = [];
        this.osc.reset();
        this.oscKind = 0;
        continue;
      }
      i++;
    }
    return { bytes: out.copy(), clipboards };
  }

  /**
   * End of stream: emit held bytes verbatim (best effort; production calls
   * this only at tap shutdown). Partial sequences are not interpreted.
   * Over-cap CSI has already streamed out, so it adds nothing; a partial
   * OSC 52 (still held in full) goes out verbatim like any undecided OSC.
   */
  flush(): WithholdResult {
    const out = this.out;
    out.reset();
    if (this.state === 'esc' || this.state === 'oscEsc' || this.state === 'strEsc') out.push(ESC);
    else if (this.state === 'csi') {
      out.pushBytes([ESC, 0x5b]);
      out.pushBytes(this.csi);
    } else if (this.state === 'osc' && (this.oscKind === 0 || this.oscKind === 1)) {
      out.pushBytes([ESC, 0x5d]);
      out.pushBytes(this.osc.view());
    }
    this.state = 'ground';
    this.csi = [];
    this.osc.reset();
    this.oscKind = 0;
    return { bytes: out.copy(), clipboards: [] };
  }

  /**
   * Feed one byte of a sequence (`push` handles ground itself). Returns true
   * when the byte must be re-fed in the esc state (it aborted the escape in
   * progress and starts a new one).
   */
  private feedByte(c: number, ctx: PushCtx): boolean {
    const { out } = ctx;
    switch (this.state) {
      case 'esc': {
        // The ESC byte is held, never emitted until its sequence decides.
        if (c === ESC) {
          // ESC aborts the held ESC: the first drops, this one re-arms.
          this.state = 'esc';
          return false;
        }
        if (c === 0x5b) {
          this.state = 'csi';
          this.csi = [];
          return false;
        }
        if (c === 0x5d) {
          this.state = 'osc';
          this.osc.reset();
          this.oscKind = 0;
          return false;
        }
        if (c === 0x50 || c === 0x5f || c === 0x58 || c === 0x5e) {
          this.state = 'str';
          out.push(ESC);
          out.push(c);
          return false;
        }
        if (c === CAN || c === SUB) {
          this.state = 'ground';
          out.push(c);
          return false;
        }
        if (c < 0x20) {
          // C0 after a lone ESC: the ESC aborts; the C0 executes.
          this.state = 'ground';
          out.push(c);
          return false;
        }
        // Single-byte escape or nF-style escape: the whole 2 bytes pass. An
        // intermediate (or DEL, which a parser ignores) leaves the receiver
        // inside the escape: `escOpen` remembers that and changes no output
        // byte.
        this.state = (c >= 0x20 && c <= 0x2f) || c === 0x7f ? 'escOpen' : 'ground';
        out.push(ESC);
        out.push(c);
        return false;
      }
      case 'escOpen': {
        // Same bytes out as in ground (an ESC is held, the rest passes). The
        // state ends on CAN/SUB or on the first byte from 0x30 up (DEL
        // aside); C0 bytes and further intermediates keep it open. After an
        // intermediate that is exactly where the receiver's escape ends.
        // After ESC DEL it is only close: the receiver still sits at the
        // start of an escape, where `[`, `]` or `P` would open a sequence
        // that this state reads as a final byte. In the tap that pair does
        // not arrive: the query stripper emits a DEL ahead of the escape it
        // holds.
        if (c === ESC) {
          this.state = 'esc';
          return false;
        }
        out.push(c);
        if (c === CAN || c === SUB || (c >= 0x30 && c !== 0x7f)) this.state = 'ground';
        return false;
      }
      case 'csi': {
        if (c === ESC) {
          this.state = 'esc';
          this.csi = [];
          return true; // byte was the ESC: reprocess as escape initiator
        }
        if (c === CAN || c === SUB) {
          this.state = 'ground';
          this.csi = [];
          out.push(c);
          return false;
        }
        if (c < 0x20) {
          out.push(c); // C0 executes in place; CSI continues
          return false;
        }
        if (c >= 0x40 && c <= 0x7e) {
          this.finishCsi(c, ctx);
          this.state = 'ground';
          this.csi = [];
          return false;
        }
        this.csi.push(c);
        if (this.csi.length > CSI_CAP) {
          // Over-cap CSI passes verbatim.
          out.pushBytes([ESC, 0x5b]);
          out.pushBytes(this.csi);
          this.csi = [];
          this.state = 'csiOvercap';
        }
        return false;
      }
      case 'csiOvercap': {
        if (c === ESC) {
          this.state = 'esc';
          return true;
        }
        if (c === CAN || c === SUB) {
          this.state = 'ground';
          out.push(c);
          return false;
        }
        out.push(c);
        if (c >= 0x40 && c <= 0x7e) this.state = 'ground';
        return false;
      }
      case 'osc': {
        if (c === BEL) {
          const kind = this.oscKind;
          const verbatim = this.finishOsc(ctx);
          // A BEL that belongs to a withheld OSC goes with it; streamed
          // (kind 2) and verbatim ones keep their terminator byte.
          if (kind === 2 || verbatim) out.push(BEL);
          this.state = 'ground';
          this.osc.reset();
          this.oscKind = 0;
          return false;
        }
        if (c === ESC) {
          this.state = 'oscEsc';
          return false;
        }
        if (c === CAN || c === SUB) {
          this.state = 'ground';
          this.osc.reset();
          this.oscKind = 0;
          out.push(c);
          return false;
        }
        if (c < 0x20) {
          // Ignored C0 inside OSC (matches the strip judgement window).
          return false;
        }
        if (this.oscKind === 2) {
          out.push(c); // decided: other OSC, streaming verbatim
          return false;
        }
        if (this.oscKind === 3) {
          return false; // OSC 52 over cap: drop entirely until terminator
        }
        this.osc.push(c);
        if (this.oscKind === 0) {
          const s = String.fromCharCode(...this.osc.view());
          if (s === OSC52) {
            this.oscKind = 1;
          } else if (!OSC52.startsWith(s)) {
            this.oscKind = 2;
            out.pushBytes([ESC, 0x5d]);
            out.pushBytes(this.osc.view());
            this.osc.reset();
          }
          return false;
        }
        // oscKind === 1: OSC 52 collecting.
        if (this.osc.length > OSC52_CAP) {
          this.oscKind = 3;
          this.osc.reset();
        }
        return false;
      }
      case 'oscEsc': {
        if (c === BS) {
          const kind = this.oscKind;
          const verbatim = this.finishOsc(ctx);
          // The ST belongs to the OSC: streamed/verbatim OSCs carry it out,
          // withheld ones take it with them.
          if (kind === 2 || verbatim) out.pushBytes([ESC, BS]);
          this.state = 'ground';
          this.osc.reset();
          this.oscKind = 0;
          return false;
        }
        // Non-ST ESC aborted the OSC. A forwarded (streamed) OSC needs a
        // CAN so the receiver leaves it; a withheld one's partial drops.
        if (this.oscKind === 2) out.push(CAN);
        this.state = 'esc';
        this.osc.reset();
        this.oscKind = 0;
        return true; // reprocess c in the esc state
      }
      case 'str': {
        if (c === ESC) {
          this.state = 'strEsc';
          return false;
        }
        if (c === CAN || c === SUB) {
          this.state = 'ground';
          out.push(c);
          return false;
        }
        out.push(c);
        return false;
      }
      case 'strEsc': {
        if (c === BS) {
          out.pushBytes([ESC, BS]);
          this.state = 'ground';
          return false;
        }
        // Forwarded DCS/APC/SOS/PM aborted by an ESC: CAN terminates the
        // string, then the byte is reprocessed as the new escape's input.
        this.state = 'esc';
        out.push(CAN);
        return true;
      }
    }
    return false;
  }

  private finishCsi(final: number, ctx: PushCtx): void {
    const body = this.csi;
    const prefix = body.length > 0 && (body[0] === 0x3f || body[0] === 0x3e || body[0] === 0x3c || body[0] === 0x3d) ? body[0] : 0;
    const start = prefix ? 1 : 0;
    // Params run until the first intermediate byte (0x20-0x2F); the rest of
    // the body (intermediates) is left out of the NUMERIC parse.
    let paramsEnd = body.length;
    for (let i = start; i < body.length; i++) {
      if (body[i] >= 0x20 && body[i] <= 0x2f) {
        paramsEnd = i;
        break;
      }
    }
    const paramStr = String.fromCharCode(...body.slice(start, paramsEnd));
    const tokens = paramStr === '' ? [] : paramStr.split(';');
    const nums = tokens.map((t) => Number(t));
    const hasMode = (set: Set<number>) => nums.some((n) => set.has(n));

    // Track alt screen + sync mode from the source stream (main and alt).
    const wasAlt = this.altScreen;
    if (prefix === 0x3f && (final === 0x68 || final === 0x6c)) {
      if (hasMode(ALT_MODES)) this.altScreen = final === 0x68;
      if (hasMode(new Set([SYNC_MODE]))) this.syncModeOn = final === 0x68;
    }
    const leftAlt = wasAlt && !this.altScreen;

    const emit = () => {
      ctx.out.push(ESC);
      ctx.out.push(0x5b);
      ctx.out.pushBytes(body);
      ctx.out.push(final);
      if (leftAlt && this.resetMouseOnAltExit) ctx.out.pushBytes(MOUSE_RESET);
    };

    if (this.altScreen) {
      emit();
      return;
    }

    // Main screen: mouse enables off; kitty keyboard push/pop/set off.
    if (prefix === 0x3f && final === 0x68) {
      const kept = nums.filter((n) => !MOUSE_MODES.has(n));
      if (kept.length !== nums.length) {
        // Rebuild only when every param token is numeric, else keep verbatim.
        if (tokens.every((t) => t !== '' && Number.isInteger(Number(t)))) {
          if (kept.length === 0) return; // drop the sequence entirely
          ctx.out.pushBytes([ESC, 0x5b, 0x3f]);
          for (const ch of `${kept.join(';')}h`) ctx.out.push(ch.charCodeAt(0));
          return;
        }
        emit();
        return;
      }
    }
    if ((prefix === 0x3e || prefix === 0x3c || prefix === 0x3d) && final === 0x75) {
      return; // kitty keyboard push/pop/set: withheld
    }
    emit();
  }

  private finishOsc(ctx: PushCtx): boolean {
    // Only called at a terminator. Returns whether the OSC body went out
    // verbatim into the shared stream (the terminator then goes out too).
    const held = this.osc.view();
    if (this.oscKind === 1) {
      // Chunked: a near-cap OSC 52 body is ~1 MiB, over the spread-argument
      // limit, so the byte->string conversion cannot use a single spread.
      let raw = '';
      for (let i = 0; i < held.length; i += 0x4000) {
        raw += String.fromCharCode(...held.subarray(i, i + 0x4000));
      }
      const body = raw.slice(OSC52.length);
      const sep = body.indexOf(';');
      if (sep >= 0) {
        ctx.clipboards.push({ offset: ctx.headAtStart + ctx.out.length, data_b64: body.slice(sep + 1) });
        return false;
      }
      // "52;" without a payload separator is not a set: pass it verbatim.
      ctx.out.pushBytes([ESC, 0x5d]);
      ctx.out.pushBytes(held);
      return true;
    }
    if (this.oscKind === 0) {
      // Undecided held bytes (a prefix of "52;", e.g. "5") pass verbatim.
      ctx.out.pushBytes([ESC, 0x5d]);
      ctx.out.pushBytes(held);
      return true;
    }
    return false;
  }
}
