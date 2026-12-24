// kb-term tap: tmux control-mode line decoder. Zero dependencies.
//
// Control mode (`tmux -C attach`) is a line protocol on stdout. The tap's input
// is a stream of arbitrary chunks; this decoder splits them into lines and
// classifies each line. `%output` values carry octal escapes (`\033` is ESC,
// `\134` is a backslash); every other byte >= 0x20 appears raw (UTF-8 passes
// through untouched). Everything decoded here is still stripped by the query
// stripper downstream (pipeline.ts), so a malformed escape is not a query risk:
// the backslash is emitted literally and stats.badEscapes is counted.
//
// Rules (brief T3, spec 3):
//  * Lines end at `\n` ONLY. tmux escapes control characters inside `%output`
//    values, so a raw `\r` or `\n` inside a value never occurs. Exactly one
//    trailing `\r` is stripped from non-`%output` control lines.
//  * `%output %P <value>`: the value is everything after the single space
//    following the pane id. Octal escapes decode; a backslash not followed by
//    three octal digits (or an over-range escape above \377, which is not a
//    byte) is literal (stats.badEscapes++).
//  * `%extended-output %P <age> ... : <value>`: the value is the data after the
//    first ` : `; the age parses after the pane id. Missing ` : ` (or a
//    non-integer age) counts stats.malformed++ and yields 'other'.
//  * Reply blocks: after `%begin t n f`, every line until the matching
//    `%end`/`%error t n f` (same t and n) is a raw 'reply', even one that
//    starts with `%output`. An unmatched `%end`/`%error` outside a block
//    yields 'other'.
//  * Oversize guard: a line longer than 4 MiB is discarded to the next `\n`
//    with stats.oversizeLines++.
//  * `data` and reply lines are fresh arrays. No per-byte allocation.

export type CtlEvent =
  | { kind: 'output'; pane: string; data: Uint8Array }
  | { kind: 'extended-output'; pane: string; ageMs: number; data: Uint8Array }
  | { kind: 'pause'; pane: string }
  | { kind: 'continue'; pane: string }
  | { kind: 'exit'; reason: string }
  | { kind: 'begin' | 'end' | 'error'; time: string; num: string; flags: string }
  | { kind: 'reply'; line: Uint8Array }
  | { kind: 'other'; line: string };

const BS = 0x5c; // backslash
const LINE_MAX = 4 * 1024 * 1024;
const NL = 0x0a;
const CR = 0x0d;
const SP = 0x20;
const COLON = 0x3a;

const OUTPUT = '%output ';
const EXTENDED_OUTPUT = '%extended-output ';

const isOctal = (b: number): boolean => b >= 0x30 && b <= 0x37;

/** Octal-unescape a control-mode value (fresh output array). */
export function decodeValue(v: Uint8Array): Uint8Array {
  return decodeValueCounted(v).data;
}

function decodeValueCounted(v: Uint8Array): { data: Uint8Array; bad: number } {
  let bad = 0;
  const out = new Uint8Array(v.length);
  let o = 0;
  for (let i = 0; i < v.length; i++) {
    const b = v[i];
    if (b !== BS) { out[o++] = b; continue; }
    if (i + 3 < v.length && isOctal(v[i + 1]) && isOctal(v[i + 2]) && isOctal(v[i + 3])) {
      const val = ((v[i + 1] - 0x30) << 6) | ((v[i + 2] - 0x30) << 3) | (v[i + 3] - 0x30);
      if (val <= 0xff) { out[o++] = val; i += 3; }
      else { bad++; out[o++] = b; }   // >\377 is not a byte: backslash literal, counted
    } else {
      bad++;          // malformed escape: emit the backslash literally
      out[o++] = b;
    }
  }
  return { data: out.slice(0, o), bad };
}

/** bytes [from, to) as a string, one character per byte */
const latin1 = (b: Uint8Array, from: number, to: number): string => {
  let s = '';
  for (let i = from; i < to; i += 8192) s += String.fromCharCode(...b.subarray(i, Math.min(to, i + 8192)));
  return s;
};

/** Whether the line starts with an ASCII prefix, without making a string of it. */
const hasPrefix = (b: Uint8Array, prefix: string): boolean => {
  if (b.length < prefix.length) return false;
  for (let i = 0; i < prefix.length; i++) if (b[i] !== prefix.charCodeAt(i)) return false;
  return true;
};

/** Index of the first ` : `, or -1. */
const separatorIndex = (b: Uint8Array): number => {
  let i = b.indexOf(SP);
  while (i !== -1 && !(b[i + 1] === COLON && b[i + 2] === SP)) i = b.indexOf(SP, i + 1);
  return i;
};

export class ControlDecoder {
  stats: { oversizeLines: number; badEscapes: number; malformed: number } = {
    oversizeLines: 0, badEscapes: 0, malformed: 0,
  };
  /** Between pushes buf[0, len) is the start of a line that has no \n yet. */
  private buf = new Uint8Array(4096);
  private len = 0;
  private discarding = false; // inside an oversize line, dropping to the next \n
  private block: { time: string; num: string } | null = null;

  push(chunk: Uint8Array): CtlEvent[] {
    const events: CtlEvent[] = [];
    const carried = this.len;
    const total = carried + chunk.length;
    if (total > this.buf.length) {
      const nb = new Uint8Array(Math.max(this.buf.length * 2, total));
      nb.set(this.buf.subarray(0, carried)); this.buf = nb;
    }
    this.buf.set(chunk, carried);
    // Only the live region is searched: the buffer is reused, so bytes past
    // `total` are stale.
    const live = this.buf.subarray(0, total);
    let start = 0;           // start of the current line
    let from = carried;      // the carried bytes hold no \n
    for (;;) {
      const nl = live.indexOf(NL, from);
      if (nl === -1) {
        if (!this.discarding && total - start > LINE_MAX) {
          // oversize line: discard it (to the next \n) and count it once
          this.stats.oversizeLines++;
          this.discarding = true;
        }
        if (this.discarding) start = total;
        break;
      }
      if (this.discarding) this.discarding = false;   // dropped through its \n: resync
      else if (nl - start > LINE_MAX) this.stats.oversizeLines++;
      else this.handleLine(live.subarray(start, nl), events);
      start = nl + 1;
      from = start;
    }
    // One move per push, however many lines it held.
    if (start > 0 && start < total) this.buf.copyWithin(0, start, total);
    this.len = total - start;
    return events;
  }

  /** `raw` is a view of the reused buffer: whatever an event keeps is copied. */
  private handleLine(raw: Uint8Array, events: CtlEvent[]): void {
    if (this.block) {
      // Inside a %begin..%end/%error block every line is raw reply text, except
      // the matching %end / %error that closes the block.
      if (hasPrefix(raw, '%end') || hasPrefix(raw, '%error')) {
        const line = latin1(raw, 0, raw.length);
        const m = splitTokens(line);
        if (m && m[1] === this.block.time && m[2] === this.block.num) {
          const kind: 'end' | 'error' = line.startsWith('%end') ? 'end' : 'error';
          this.block = null;
          events.push({ kind, time: m[1], num: m[2], flags: m[3] ?? '' });
          return;
        }
      }
      // raw reply bytes (line content without the \n); nothing is stripped
      events.push({ kind: 'reply', line: raw.slice() });
      return;
    }
    // Where the line ends once its one trailing \r is off. Output lines can be
    // long, so only their header fields become strings; the other lines are short.
    const lineEnd = raw[raw.length - 1] === CR ? raw.length - 1 : raw.length;

    if (hasPrefix(raw, OUTPUT)) {
      // %output %P <value>: value = everything after the single space after the pane id.
      // CR handling: per spec rule 1 a trailing \r is stripped only from
      // non-%output control lines, so %output values keep a trailing raw \r byte
      // verbatim — tmux escapes a real CR inside values as \015, so a raw \r
      // here is payload, not line framing.
      const sp = raw.indexOf(SP, OUTPUT.length);
      if (sp < 0) { events.push({ kind: 'other', line: latin1(raw, 0, lineEnd) }); return; }
      const pane = latin1(raw, OUTPUT.length, sp);
      const { data, bad } = decodeValueCounted(raw.subarray(sp + 1));
      this.stats.badEscapes += bad;
      events.push({ kind: 'output', pane, data });
      return;
    }
    if (hasPrefix(raw, EXTENDED_OUTPUT)) {
      const sp = raw.indexOf(SP, EXTENDED_OUTPUT.length);
      if (sp < 0) { this.stats.malformed++; events.push({ kind: 'other', line: latin1(raw, 0, lineEnd) }); return; }
      const pane = latin1(raw, EXTENDED_OUTPUT.length, sp);
      const ageSp = raw.indexOf(SP, sp + 1);
      const ageTok = latin1(raw, sp + 1, ageSp < 0 ? lineEnd : ageSp);
      // Number('') === 0, so an empty age token must be rejected explicitly;
      // a non-numeric token yields NaN, which is not an integer.
      const ageMs = Number(ageTok);
      const sep = separatorIndex(raw);
      if (sep < 0 || ageTok === '' || !Number.isInteger(ageMs)) {
        this.stats.malformed++;
        events.push({ kind: 'other', line: latin1(raw, 0, lineEnd) });
        return;
      }
      // Extended-output is not %output, so spec rule 1 applies: strip one
      // trailing raw \r (CRLF framing) from the value. %output keeps it (see
      // the comment on the %output branch above).
      const { data, bad } = decodeValueCounted(raw.subarray(sep + 3, lineEnd));
      this.stats.badEscapes += bad;
      events.push({ kind: 'extended-output', pane, ageMs, data });
      return;
    }
    const line = latin1(raw, 0, lineEnd);
    if (!line.startsWith('%')) { events.push({ kind: 'other', line }); return; }
    if (line.startsWith('%pause ') || line.startsWith('%continue ')) {
      const kind: 'pause' | 'continue' = line.startsWith('%pause') ? 'pause' : 'continue';
      const m = splitTokens(line);
      const pane = m && m.length > 1 ? m[1] : '';
      events.push(kind === 'pause' ? { kind, pane } : { kind, pane });
      return;
    }
    if (line === '%exit' || line.startsWith('%exit ')) {
      const reason = line === '%exit' ? '' : line.slice('%exit'.length).trim();
      events.push({ kind: 'exit', reason });
      return;
    }
    if (line.startsWith('%end') || line.startsWith('%error')) {
      events.push({ kind: 'other', line });   // unmatched outside a block
      return;
    }
    if (line.startsWith('%begin')) {
      const m = splitTokens(line);
      if (!m || m.length < 4) { events.push({ kind: 'other', line }); return; }
      this.block = { time: m[1], num: m[2] };
      events.push({ kind: 'begin', time: m[1], num: m[2], flags: m[3] });
      return;
    }
    events.push({ kind: 'other', line });
  }
}

/** whitespace-separated tokens (control lines are ASCII structure). */
function splitTokens(line: string): string[] | null {
  const t = line.trim().split(/\s+/).filter(x => x.length > 0);
  return t.length === 0 ? null : t;
}
