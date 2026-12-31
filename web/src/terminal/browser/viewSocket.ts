// The connection of one open view: what the browser is, and its pictures (docs/kb-term.md "The socket").
//
// Asks for a ticket, connects, says `got` for every picture, tells the size of the room, and connects again when the
// connection goes. While kb's page is hidden there is no connection: nobody watching costs nothing. No React here; the
// socket and the ticket come from outside, so a test needs no browser.

import type { TermBrowserNews } from "../../api/generated/TermBrowserNews";
import type { TermBrowserSay } from "../../api/generated/TermBrowserSay";
import { DriveError } from "../phone/driveError";
import { sentenceOf } from "./browserApi";
import { JPEG, readPicture, type Picture } from "./frame";
import type { Size } from "./geometry";

/** `waiting`: it went and comes back by itself. `ended`, `refused`: it does not. */
export type Link = { kind: "connecting" } | { kind: "open" } | { kind: "waiting"; words: string } | { kind: "ended" } | { kind: "refused"; words: string };

/** The part of a WebSocket that is used. */
export interface Wire {
  binaryType: string;
  onopen: (() => void) | null;
  onmessage: ((e: { data: unknown }) => void) | null;
  onclose: ((e: { code: number }) => void) | null;
  send(data: string): void;
  close(): void;
}

export interface SocketDeps {
  /** `look`: ask how the browser is first. A socket that never opens says nothing about why. */
  ticket: (signal: AbortSignal, look: boolean) => Promise<string>;
  open: (ticket: string, size: Size) => Wire;
  onLink: (link: Link) => void;
  onNews: (news: TermBrowserNews) => void;
  /** Put it on the screen; settles once it is there. */
  onPicture: (p: Picture) => Promise<void>;
}

export const BACKOFF_MS: readonly number[] = [500, 1000, 2000, 4000, 8000, 15_000];
/** At most two sizes a second. */
export const SIZE_MS = 500;

export const AGAIN_WORDS = "The connection went. kb connects again.";
export const CROWDED_WORDS = "The picture does not come. The browser may be open in too many places.";
export const BROKEN_WORDS = "Something went wrong in this view. Close it and open it again.";

export class ViewSocket {
  private wire: Wire | null = null;
  private asking: AbortController | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private sizeTimer: ReturnType<typeof setTimeout> | null = null;
  private sizeAt = 0;
  private told: Size | null = null;
  private failed = 0;
  /** Connections that ended before they opened, one after the other. */
  private unopened = 0;
  private everOpen = false;
  private over = false;
  private visible: boolean;

  constructor(
    private readonly deps: SocketDeps,
    private size: Size,
    visible: boolean,
  ) {
    this.visible = visible;
    if (visible) void this.connect();
  }

  setVisible(on: boolean): void {
    if (this.visible === on) return;
    this.visible = on;
    if (this.over) return;
    if (!on) return this.drop();
    this.failed = 0;
    this.unopened = 0;
    void this.connect();
  }

  setSize(size: Size): void {
    this.size = size;
    if (this.sizeTimer !== null) return;
    const wait = Math.max(0, this.sizeAt + SIZE_MS - Date.now());
    this.sizeTimer = setTimeout(() => {
      this.sizeTimer = null;
      this.tellSize();
    }, wait);
  }

  /** At once, for a person who presses Try again. */
  retry(): void {
    this.over = false;
    this.failed = 0;
    this.unopened = 0;
    this.drop();
    if (this.visible) void this.connect();
  }

  end(): void {
    this.over = true;
    this.drop();
    if (this.sizeTimer !== null) clearTimeout(this.sizeTimer);
    this.sizeTimer = null;
  }

  private tellSize(): void {
    const { told, size } = this;
    if (this.wire === null || told === null || (told.w === size.w && told.h === size.h)) return;
    this.sizeAt = Date.now();
    this.told = size;
    this.say({ t: "size", w: size.w, h: size.h });
  }

  private say(what: TermBrowserSay): void {
    this.wire?.send(JSON.stringify(what));
  }

  /** Leave what there is; nothing of it is heard any more. */
  private drop(): void {
    this.asking?.abort();
    this.asking = null;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    const w = this.wire;
    this.wire = null;
    this.told = null;
    if (w === null) return;
    w.onopen = w.onmessage = w.onclose = null;
    w.close();
  }

  private async connect(): Promise<void> {
    const asking = new AbortController();
    this.asking = asking;
    if (this.failed === 0) this.deps.onLink({ kind: "connecting" });
    let ticket: string;
    try {
      ticket = await this.deps.ticket(asking.signal, !this.everOpen || this.unopened > 0);
    } catch (e) {
      if (asking.signal.aborted) return;
      this.asking = null;
      if (!(e instanceof DriveError) || e.status >= 500 || e.status === 429) return this.again(AGAIN_WORDS);
      this.over = true;
      // The daemon knows no such terminal: it ended. A switch that is off has a type of its own.
      return this.deps.onLink(e.status === 404 && !e.type?.endsWith("-disabled") ? { kind: "ended" } : { kind: "refused", words: sentenceOf(e) });
    }
    if (asking.signal.aborted) return;
    this.asking = null;
    const size = this.size;
    const wire = this.deps.open(ticket, size);
    this.wire = wire;
    let opened = false;
    wire.binaryType = "arraybuffer";
    wire.onopen = () => {
      opened = true;
      this.everOpen = true;
      this.unopened = 0;
      this.told = size;
      this.deps.onLink({ kind: "open" });
      this.setSize(this.size);
    };
    wire.onmessage = (e) => {
      if (typeof e.data === "string") return this.hear(e.data);
      if (e.data instanceof ArrayBuffer) this.show(wire, e.data);
    };
    wire.onclose = (e) => {
      if (this.wire !== wire) return;
      this.wire = null;
      this.told = null;
      this.closed(e.code, opened);
    };
  }

  private hear(text: string): void {
    let news: unknown;
    try {
      news = JSON.parse(text);
    } catch {
      return;
    }
    // The browser is alive again only once it says something: a connection that opens and goes is no success.
    this.failed = 0;
    // A newer runner may say more; it is not for this page.
    if (typeof news === "object" && news !== null && (news as { t?: unknown }).t === "state") this.deps.onNews(news as TermBrowserNews);
  }

  private show(wire: Wire, buf: ArrayBuffer): void {
    const p = readPicture(buf);
    if (p === null) return;
    const got = (): void => {
      if (this.wire === wire) this.say({ t: "got", frame: p.frame });
    };
    if (p.kind !== JPEG) return got();
    void this.deps.onPicture(p).then(got, got);
  }

  private closed(code: number, opened: boolean): void {
    if (code === 1000) {
      this.over = true;
      return this.deps.onLink({ kind: "ended" });
    }
    if (code === 1008) {
      this.over = true;
      return this.deps.onLink({ kind: "refused", words: BROKEN_WORDS });
    }
    if (!opened) this.unopened += 1;
    this.again(this.unopened > 1 ? CROWDED_WORDS : AGAIN_WORDS);
  }

  private again(words: string): void {
    this.deps.onLink({ kind: "waiting", words });
    const wait = BACKOFF_MS[Math.min(this.failed, BACKOFF_MS.length - 1)];
    this.failed += 1;
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.connect();
    }, wait);
  }
}
