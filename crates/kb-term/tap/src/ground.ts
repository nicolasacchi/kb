// kb-term tap: ground tracker for the quiescent-join rule (T6).
//
// Pure tracker over the POST-transform viewer stream (the bytes the twin
// parses). `atGround()` reports whether the parser sits between
// complete byte sequences: not inside ESC, CSI, OSC, DCS, APC, PM or SOS, and
// not inside an incomplete UTF-8 sequence.
//
// Semantics mirror the xterm.js parser:
// - String states (OSC/DCS/APC/PM/SOS) end on BEL (OSC only), ST (ESC '\'),
//   or CAN/SUB (0x18/0x1A). An ESC inside a string begins a new introducer
//   (xterm.js dispatches the truncated string; so do we -- the ESC simply
//   moves us to the esc state, where the next byte decides CSI/OSC/...).
// - C0 controls inside a CSI/string execute immediately and do not leave the
//   state (except CAN/SUB, which abort to ground). DEL is ignored.
// - C1 single-byte controls (0x80-0x9F standing alone) are NOT treated as
//   introducers: the stream is UTF-8, so such a byte is either a UTF-8
//   continuation or garbage ground. Documented deviation from a C1-aware
//   parser; quiescent points in this project are LF/frame based, never C1.
// - Incomplete UTF-8: a lead byte arms 1-3 continuation bytes. An ESC (or any
//   non-continuation) abandons the partial sequence -- ground can only be
//   reached again via the normal state machine. Pure tracker: no imports,
//   and deliberately independent of the T3 stripper.
//
// Text is not walked byte by byte. In ground state only an ESC changes the
// state, and it also abandons a partial UTF-8 sequence, so everything before
// the next ESC can be skipped. With no ESC left in the chunk, the last few
// bytes alone decide how many continuation bytes are still owed.
type State = 'ground' | 'esc' | 'csi' | 'osc' | 'dcs' | 'apc' | 'pm' | 'sos';

const ESC = 0x1b;
const BEL = 0x07;
const CAN = 0x18;
const SUB = 0x1a;

/** Continuation bytes a UTF-8 lead byte asks for. 0x80..0xBF without a lead,
 * 0xC0, 0xC1, 0xF5..0xFF and ASCII are not leads and ask for none. */
function continuationsAfter(b: number): number {
  if (b >= 0xc2 && b <= 0xdf) return 1;
  if (b >= 0xe0 && b <= 0xef) return 2;
  if (b >= 0xf0 && b <= 0xf4) return 3;
  return 0;
}

/** Continuation bytes still owed after bytes[from..], which holds no ESC,
 * when `owed` were owed before it. The last byte that is not a continuation
 * decides, whatever came before it. No lead asks for more than three, so
 * three continuation bytes at the end settle every sequence. */
function owedAtEnd(bytes: Uint8Array, from: number, owed: number): number {
  let run = 0;
  for (let i = bytes.length - 1; i >= from && run < 3; i--) {
    const b = bytes[i];
    if (b < 0x80 || b > 0xbf) return Math.max(0, continuationsAfter(b) - run);
    run++;
  }
  return Math.max(0, owed - run);
}

export class GroundTracker {
  private state: State = 'ground';
  private utf8Pending = 0;
  private total = 0;

  push(bytes: Uint8Array): void {
    this.total += bytes.length;
    let i = 0;
    while (i < bytes.length) {
      if (this.state !== 'ground') {
        this.step(bytes[i++]);
        continue;
      }
      const esc = bytes.indexOf(ESC, i);
      if (esc === -1) {
        this.utf8Pending = owedAtEnd(bytes, i, this.utf8Pending);
        return;
      }
      this.state = 'esc';
      this.utf8Pending = 0;
      i = esc + 1;
    }
  }

  atGround(): boolean {
    return this.state === 'ground' && this.utf8Pending === 0;
  }

  /** Total bytes pushed so far. */
  offset(): number {
    return this.total;
  }

  /** Forget all tracking: back to ground with zero bytes seen. Reset on a
   * reseed so pre-reset mid-sequence state cannot leak across
   * twin.reset() (the twin starts from the capture, not the old stream). */
  reset(): void {
    this.state = 'ground';
    this.utf8Pending = 0;
    this.total = 0;
  }

  /** One byte inside an escape sequence or a string. Ground is handled in
   * `push`, and no UTF-8 continuation is ever owed outside it. */
  private step(b: number): void {
    switch (this.state) {
      case 'esc': {
        if (b === ESC) return; // re-ESC: another introducer starts
        if (b === 0x5b) { this.state = 'csi'; return; }  // [
        if (b === 0x5d) { this.state = 'osc'; return; }  // ]
        if (b === 0x50) { this.state = 'dcs'; return; }  // P
        if (b === 0x5f) { this.state = 'apc'; return; }  // _
        if (b === 0x58) { this.state = 'sos'; return; }  // X
        if (b === 0x5e) { this.state = 'pm'; return; }   // ^
        if (b === CAN || b === SUB) { this.state = 'ground'; return; }
        // Intermediates (0x20..0x2F, e.g. ESC ( B charset designation) and
        // C0/DEL continue the escape; the final byte 0x30..0x7E ends it.
        if (b < 0x30 || b === 0x7f) return;
        this.state = 'ground';
        return;
      }
      case 'csi': {
        if (b === ESC) { this.state = 'esc'; return; }
        if (b === CAN || b === SUB) { this.state = 'ground'; return; }
        // Params/intermediates 0x20..0x3F stay; final 0x40..0x7E ends.
        if (b >= 0x40 && b <= 0x7e) this.state = 'ground';
        return;
      }
      case 'osc': {
        if (b === BEL || b === CAN || b === SUB) { this.state = 'ground'; return; }
        if (b === ESC) { this.state = 'esc'; return; } // new introducer
        return;
      }
      case 'dcs':
      case 'apc':
      case 'pm':
      case 'sos': {
        if (b === CAN || b === SUB) { this.state = 'ground'; return; }
        if (b === ESC) { this.state = 'esc'; return; } // new introducer (incl. ST)
        return;
      }
    }
  }
}
