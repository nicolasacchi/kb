// The mock of one terminal and of the tap in front of it (`docs/kb-term.md`, "Seed, late join,
// resume"): hello, profile, a seed of a chosen size, live bytes under absolute offsets, resume by
// offset with the grid markers in their place, and park and unpark. The frames themselves come
// from the end-to-end suite's fake tap, so there is one place that spells them.
import { binary, helloFrame, profileFrame } from "../../../tests/e2e/fixtures/fake-tap.mjs";

/** A join waits for this much silence, and gives up waiting after the longer time. */
const JOIN_SILENCE_MS = 50;
const JOIN_WAIT_MS = 250;
/** A resume further behind than this gets a seed. */
const RESUME_MAX_BYTES = 8 * 1024 * 1024;
/** An unpark that missed more than this gets the current screen. */
const UNPARK_REPLAY_BYTES = 1024 * 1024;
const PARTIAL_LINES = 2000;
const FRAME_BYTES = 64 * 1024;

const WORDS =
  "the build reads every manifest once and writes one line for each target it had to touch again".split(" ");

/** The prompt box of an agent, with the cursor back on the prompt: the Conversation view looks for it. */
export const PROMPT_BOX = [
  "\r\n",
  "─".repeat(100),
  "\r\n> \r\n",
  "─".repeat(100),
  "\r\n  status line\r\n  mode line",
  "\u001b[3A\u001b[3G",
].join("");

/** Output line `n` of a terminal: its id and number in colour, then words, under 80 columns. */
export function outputLine(id, n) {
  let text = "";
  for (let i = 0; text.length < 48; i += 1) text += ` ${WORDS[(n * 7 + i) % WORDS.length]}`;
  return `\u001b[3${1 + (n % 6)}m${id}:${n}:\u001b[0m${text}\r\n`;
}

export class Terminal {
  constructor(id, { harness, sid, lines, tailText = "" }) {
    this.id = id;
    this.harness = harness;
    this.sid = sid;
    this.epoch = `epoch-${id}`;
    this.cols = 120;
    this.rows = 40;
    this.owner = null;
    /** Everything the program printed. A seed is all of it, a resume the part after an offset. */
    this.chunks = [];
    this.head = 0;
    /** Grid changes: `{ seq, offset, cols, rows }`. */
    this.markers = [];
    this.seq = 0;
    this.viewers = new Set();
    this.line = 0;
    this.marks = 0;
    /** The newest text only this terminal has printed: the screen that shows it is the right one. */
    this.marker = "";
    this.quietSince = 0;
    this.print(lines - 1);
    this.mark();
    if (tailText !== "") this.write(Buffer.from(tailText, "utf8"));
    this.quietSince = 0;
  }

  write(data) {
    if (data.length === 0) return;
    const offset = this.head;
    this.chunks.push(data);
    this.head += data.length;
    this.quietSince = performance.now();
    for (const v of this.viewers) v.output(offset, data);
  }

  /** The next `n` numbered lines, in one write. */
  print(n) {
    let text = "";
    for (let i = 0; i < n; i += 1) {
      this.line += 1;
      text += outputLine(this.id, this.line);
    }
    this.write(Buffer.from(text, "utf8"));
  }

  /** Print a line that was never printed before and make it the marker of the right screen. */
  mark() {
    this.marks += 1;
    this.marker = `${this.id}=MARK=${this.marks}=`;
    this.write(Buffer.from(`${this.marker}\r\n`, "utf8"));
    return this.marker;
  }

  /** What a reader typed, printed back as a shell does. Printable characters only: a line has no other. */
  echo(typed) {
    this.write(Buffer.from(typed.replace(/[^\x20-\x7e]/g, ""), "utf8"));
  }

  bytes(from, to) {
    if (this.chunks.length > 1) this.chunks = [Buffer.concat(this.chunks)];
    return this.chunks.length === 0 ? Buffer.alloc(0) : this.chunks[0].subarray(from, to);
  }

  /** The offset the last `n` lines start at. */
  lastLines(n) {
    const all = this.bytes(0, this.head);
    let at = all.length;
    for (let i = 0; i <= n && at > 0; i += 1) at = all.lastIndexOf(0x0a, at - 1);
    return Math.max(0, at + 1);
  }

  /** `take-size`: the grid moves, and every viewer hears of it at this offset. */
  take(cols, rows) {
    this.cols = Math.min(500, Math.max(20, cols));
    this.rows = Math.min(200, Math.max(5, rows));
    this.owner = "kb-term";
    this.seq += 1;
    const marker = { seq: this.seq, offset: this.head, cols: this.cols, rows: this.rows };
    this.markers.push(marker);
    for (const v of this.viewers) v.marker(marker);
    return { cols: this.cols, rows: this.rows, owner: this.owner };
  }

  async quiescent() {
    const from = performance.now();
    while (performance.now() - this.quietSince < JOIN_SILENCE_MS && performance.now() - from < JOIN_WAIT_MS) {
      await new Promise((r) => setTimeout(r, 10));
    }
  }
}

let viewerIds = 0;

/** One joined socket. `park: false` behaves like a tap from before park and unpark. */
export class Viewer {
  constructor(term, socket, { park }) {
    this.term = term;
    this.socket = socket;
    this.canPark = park;
    viewerIds += 1;
    this.id = `v${viewerIds}`;
    this.live = false;
    /** While parked: what had been sent when it was. */
    this.parked = null;
    term.viewers.add(this);
  }

  /** `from`, `epoch`, `mseq`: the resume coordinates of the socket's URL. `history`: the lines a full join sends at most, or null. */
  async join({ from, epoch, mseq, history }) {
    const t = this.term;
    const resume = epoch === t.epoch && from > 0 && from <= t.head && t.head - from <= RESUME_MAX_BYTES;
    if (!resume) await t.quiescent();
    if (!this.socket.open) return;
    this.hello();
    if (resume) this.replay(from, mseq);
    else {
      this.socket.text(profileFrame({ cols: t.cols, rows: t.rows }));
      const start = history === null ? 0 : this.term.lastLines(this.term.rows + history);
      this.seed(start, start > 0);
    }
    this.live = true;
  }

  hello() {
    this.socket.text({
      ...JSON.parse(helloFrame(this.term.epoch, this.id, this.term.harness)),
      session: this.term.id,
      bound_sid: this.term.sid,
      pong: true,
      ...(this.canPark ? { park: true } : {}),
    });
  }

  seed(from, partial) {
    const t = this.term;
    const len = t.head - from;
    this.socket.text({ t: "seed", offset: t.head, len, ...(this.canPark ? { mseq: t.seq } : {}), ...(partial ? { partial: true } : {}) });
    // Every chunk of a seed carries the offset the seed was taken at.
    for (let at = from; at < t.head; at += FRAME_BYTES) {
      this.socket.binary(binary(t.head, t.bytes(at, Math.min(t.head, at + FRAME_BYTES))));
    }
  }

  /** What was printed after `from`, with the grid changes after `mseq` where they happened. */
  replay(from, mseq) {
    const t = this.term;
    let at = from;
    const upTo = (end) => {
      for (; at < end; at = Math.min(end, at + FRAME_BYTES)) {
        this.socket.binary(binary(at, t.bytes(at, Math.min(end, at + FRAME_BYTES))));
      }
    };
    for (const m of t.markers) {
      if (m.seq <= mseq) continue;
      upTo(m.offset);
      this.sendMarker(m);
    }
    upTo(t.head);
  }

  sendMarker({ seq, offset, cols, rows }) {
    this.socket.text({ t: "resize", seq, offset, cols, rows });
  }

  output(offset, data) {
    if (this.live && this.parked === null) this.socket.binary(binary(offset, data));
  }
  marker(m) {
    if (this.live && this.parked === null) this.sendMarker(m);
  }

  /** A client frame. */
  onText(text) {
    const { t, data } = JSON.parse(text);
    if (t === "ping") this.socket.text({ t: "pong" });
    else if (t === "input" && typeof data === "string") this.term.echo(data);
    else if (t === "park" && this.canPark && this.live && this.parked === null) {
      this.parked = { offset: this.term.head, seq: this.term.seq };
    } else if (t === "unpark" && this.parked !== null) {
      const { offset, seq } = this.parked;
      this.parked = null;
      if (this.term.head - offset <= UNPARK_REPLAY_BYTES) this.replay(offset, seq);
      else {
        this.sendMarker({ seq: 0, offset: this.term.head, cols: this.term.cols, rows: this.term.rows });
        this.seed(this.term.lastLines(PARTIAL_LINES), true);
      }
    }
  }

  leave() {
    this.live = false;
    this.term.viewers.delete(this);
  }
}
