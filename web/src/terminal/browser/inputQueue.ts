// What the person does goes to the browser in order, one request at a time (docs/kb-term.md "Routes", Input).
//
// What happens meanwhile is put together for the next request: letters into one text, wheel steps added up. An answer
// that got lost is asked for again with the same number, so nothing is done twice. Pure but for its timer.

import type { TermBrowserDone } from "../../api/generated/TermBrowserDone";
import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import type { TermBrowserInput } from "../../api/generated/TermBrowserInput";
import { DriveError } from "../phone/driveError";
import { refusalOf, sentenceOf } from "./browserApi";

/** The limits of the daemon (`crates/kb-server/src/terminal/browser.rs`). */
export const MAX_EVENTS = 32;
export const MAX_TEXT_BYTES = 16 * 1024;
export const MAX_WHEEL = 4000;
/** The waits before the same batch is sent again. After the last one it is given up. */
export const AGAIN_MS: readonly number[] = [300, 1000, 2000, 4000, 8000];

export const LOST_WORDS = "kb cannot reach the browser. What you did last may be missing.";
export const DROPPED_WORDS = "Another page came up. Look at it, then go on.";

/** `over`: this hold is of no use any more. */
export type InputNews = { kind: "done"; answer: TermBrowserDone; sentAt: number } | { kind: "say"; words: string } | { kind: "over"; words: string };

export interface QueueDeps {
  send: (body: TermBrowserInput, signal: AbortSignal) => Promise<TermBrowserDone>;
  tell: (news: InputNews) => void;
  now?: () => number;
}

const bytesOf = (text: string): number => new TextEncoder().encode(text).length;

/** Cut off as much of `text` as fits in `room` bytes, never inside a character. */
export function cutText(text: string, room: number): [string, string] {
  if (bytesOf(text) <= room) return [text, ""];
  let used = 0;
  let at = 0;
  for (const ch of text) {
    const n = bytesOf(ch);
    if (used + n > room) break;
    used += n;
    at += ch.length;
  }
  return [text.slice(0, at), text.slice(at)];
}

const clampWheel = (v: number): number => Math.max(-MAX_WHEEL, Math.min(MAX_WHEEL, Math.round(v)));

interface Waiting {
  page: number;
  event: TermBrowserEvent;
}

export class InputQueue {
  private waiting: Waiting[] = [];
  private seq = 0;
  private busy = false;
  private ended = false;
  private outOfOrder = 0;
  private readonly stop = new AbortController();
  private idle: (() => void)[] = [];

  constructor(
    private readonly hold: string,
    private readonly deps: QueueDeps,
  ) {}

  /** `page`: the one the person sees. */
  add(page: number, events: readonly TermBrowserEvent[]): void {
    if (this.ended) return;
    for (const event of events) this.put(page, event);
    void this.run();
  }

  private put(page: number, event: TermBrowserEvent): void {
    const last = this.waiting[this.waiting.length - 1];
    if (last !== undefined && last.page === page) {
      if (event.kind === "text" && last.event.kind === "text") {
        last.event = { kind: "text", text: last.event.text + event.text };
        return;
      }
      if (event.kind === "wheel" && last.event.kind === "wheel") {
        last.event = { ...event, dx: clampWheel(last.event.dx + event.dx), dy: clampWheel(last.event.dy + event.dy) };
        return;
      }
    }
    this.waiting.push({ page, event: event.kind === "wheel" ? { ...event, dx: clampWheel(event.dx), dy: clampWheel(event.dy) } : event });
  }

  /** The next batch: of one page, within the limits. */
  private next(): { page: number; events: TermBrowserEvent[] } | null {
    const first = this.waiting[0];
    if (first === undefined) return null;
    const events: TermBrowserEvent[] = [];
    let room = MAX_TEXT_BYTES;
    while (events.length < MAX_EVENTS) {
      const w = this.waiting[0];
      if (w === undefined || w.page !== first.page) break;
      if (w.event.kind === "text") {
        const [now, rest] = cutText(w.event.text, room);
        if (now === "") break;
        room -= bytesOf(now);
        events.push({ kind: "text", text: now });
        if (rest !== "") {
          w.event = { kind: "text", text: rest };
          break;
        }
      } else events.push(w.event);
      this.waiting.shift();
    }
    return { page: first.page, events };
  }

  private async run(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    for (let batch = this.next(); batch !== null && !this.ended; batch = this.next()) await this.deliver(batch);
    this.busy = false;
    for (const fn of this.idle.splice(0)) fn();
  }

  private async deliver(batch: { page: number; events: TermBrowserEvent[] }): Promise<void> {
    this.seq += 1;
    const body: TermBrowserInput = { hold: this.hold, seq: this.seq, page: batch.page, events: batch.events };
    for (let tries = 0; !this.ended; tries += 1) {
      const sentAt = (this.deps.now ?? Date.now)();
      try {
        const answer = await this.deps.send(body, this.stop.signal);
        if (this.ended) return;
        this.outOfOrder = 0;
        this.deps.tell({ kind: "done", answer, sentAt });
        if (answer.done < batch.events.length) this.drop(DROPPED_WORDS);
        return;
      } catch (e) {
        if (this.ended) return;
        const code = refusalOf(e);
        if (code === "browser-page-changed") return this.drop(sentenceOf(e));
        if (code === "browser-out-of-order") {
          this.outOfOrder += 1;
          // Twice is no lost answer: the numbers do not fit any more.
          return this.outOfOrder > 1 ? this.over("You are not driving any more. Press Take over.") : this.drop(sentenceOf(e));
        }
        // An answer that says no, and will again.
        if (e instanceof DriveError && e.status < 500) return this.over(sentenceOf(e));
        const wait = AGAIN_MS[tries];
        if (wait === undefined) return this.drop(LOST_WORDS);
        await new Promise((r) => setTimeout(r, wait));
      }
    }
  }

  /** What waits was meant for what is not there any more. */
  private drop(words: string): void {
    this.waiting = [];
    this.deps.tell({ kind: "say", words });
  }

  private over(words: string): void {
    this.end();
    this.deps.tell({ kind: "over", words });
  }

  /** Nothing waits; what was last asked may still be on its way. */
  get empty(): boolean {
    return this.waiting.length === 0;
  }

  /** Settles when all that was added has gone. */
  whenSent(): Promise<void> {
    return this.busy ? new Promise((r) => this.idle.push(r)) : Promise.resolve();
  }

  /** Nothing goes any more. */
  end(): void {
    this.ended = true;
    this.waiting = [];
    this.stop.abort();
    for (const fn of this.idle.splice(0)) fn();
  }
}
