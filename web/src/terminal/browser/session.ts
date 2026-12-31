// One open view of the browser of a terminal: what is shown, who drives, and what the person does.
//
// Who drives is the runner's word. The page only holds the `hold` of its own take, in memory: it outlives a view that is
// closed and opened again, and not a reload. Nothing here is logged, stored or put into the query cache.

import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import type { TermBrowserNews } from "../../api/generated/TermBrowserNews";
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";
import * as api from "./browserApi";
import type { Picture } from "./frame";
import type { Size } from "./geometry";
import { InputQueue, type InputNews } from "./inputQueue";
import { ViewSocket, type Link, type Wire } from "./viewSocket";

interface Hold {
  id: string;
  /** Since when this hold drives, as the runner says it. */
  since: number | null;
  /** The view that took over. */
  view: string;
  takenAt: number;
  queue: InputQueue;
  /** Whoever shows this hold now. */
  tell: (news: InputNews) => void;
  /** A login page was on show while he drove. */
  login: boolean;
  /** What the agent left in the page may still be there. */
  reload: boolean;
}

const holds = new Map<string, Hold>();

/** Test hook: forget every hold. */
export function resetHoldsForTests(): void {
  for (const h of holds.values()) h.queue.end();
  holds.clear();
}

/** Whether this page drives the browser of the terminal, a view open or not. */
export const isHeld = (termId: string): boolean => holds.has(termId);

export type Busy = "take" | "give" | "keep" | "forget";

export interface ViewState {
  link: Link;
  status: TermBrowserStatus | null;
  /** This page can act in the browser. */
  driving: boolean;
  /** The person drives in this view, as the runner says it. */
  here: boolean;
  login: boolean;
  reload: boolean;
  /** The focus in the page may have moved, and its answer is not there yet. */
  moving: boolean;
  busy: Busy | null;
  notice: string | null;
  /** The picture on the screen: its size in the page, and the page it shows. */
  picture: { w: number; h: number; page: number } | null;
}

export interface SessionDeps {
  open: (ticket: string, size: Size) => Wire;
  /** Draw it; `still` says whether it is still wanted once it is read. */
  paint: (p: Picture, still: () => boolean) => Promise<boolean>;
}

/** News on the socket can be older than the answer of a take; so long it cannot take the hold away. */
export const SETTLE_MS = 3000;
/** A notice stays readable while he goes on typing. */
export const NOTICE_MS = 8000;
/** How long a give back waits for what was typed. */
export const DRAIN_MS = 10_000;

export const FIRST: ViewState = { link: { kind: "connecting" }, status: null, driving: false, here: false, login: false, reload: false, moving: false, busy: null, notice: null, picture: null };
const MOVES: ReadonlySet<string> = new Set(["enter", "tab", "back_tab", "escape", "back", "reload"]);
const moves = (e: TermBrowserEvent): boolean => e.kind === "tap" || (e.kind === "key" && MOVES.has(e.key));

export class BrowserSession {
  private state: ViewState = FIRST;
  private readonly heard = new Set<() => void>();
  private view: string | null = null;
  private newsAt = 0;
  private noticeAt = 0;
  private late: ReturnType<typeof setTimeout> | null = null;
  private ended = false;
  private readonly socket: ViewSocket;

  constructor(
    private readonly termId: string,
    private readonly deps: SessionDeps,
    size: Size,
    visible: boolean,
  ) {
    const old = holds.get(termId);
    if (old !== undefined) {
      old.tell = this.onInput;
      this.state = { ...FIRST, reload: old.reload, login: old.login };
    }
    this.socket = new ViewSocket(
      {
        ticket: async (signal, look) => {
          if (look) this.apply(await api.readBrowser(termId, signal), false);
          return api.browserTicket(termId, signal);
        },
        open: deps.open,
        onLink: (link) => this.set({ link }),
        onNews: this.onNews,
        onPicture: (p) => this.onPicture(p),
      },
      size,
      visible,
    );
  }

  subscribe = (fn: () => void): (() => void) => {
    this.heard.add(fn);
    return () => this.heard.delete(fn);
  };
  get = (): ViewState => this.state;

  setVisible(on: boolean): void {
    this.socket.setVisible(on);
  }
  setSize(size: Size): void {
    this.socket.setSize(size);
  }
  retry(): void {
    this.socket.retry();
  }

  /** The view closes. Who drives stays as it is. */
  end(): void {
    this.ended = true;
    this.socket.end();
    if (this.late !== null) clearTimeout(this.late);
    const h = holds.get(this.termId);
    if (h?.tell === this.onInput) h.tell = () => {};
    this.heard.clear();
  }

  private set(part: Partial<ViewState>): void {
    if (this.ended) return;
    const { state } = this;
    if ((Object.keys(part) as (keyof ViewState)[]).every((k) => state[k] === part[k])) return;
    this.state = { ...state, ...part };
    for (const fn of [...this.heard]) fn();
  }

  private say(notice: string | null): void {
    this.noticeAt = Date.now();
    this.set({ notice });
  }

  // -- what the runner says -----------------------------------------------------------------------------------------
  private readonly onNews = (news: TermBrowserNews): void => {
    this.newsAt = Date.now();
    this.view = news.view;
    if (this.late !== null) clearTimeout(this.late);
    this.late = null;
    const h = holds.get(this.termId);
    if (h !== undefined && news.status.state !== "gone") {
      const over = news.status.state !== "person" || (h.since !== null && news.status.person_since_unix !== h.since) || (h.view === news.view && !news.here);
      const wait = h.takenAt + SETTLE_MS - Date.now();
      if (over && wait > 0) {
        // Sent before the take was done, perhaps: the next news decides, or time does.
        this.late = setTimeout(() => this.onNews(news), wait);
        return;
      }
      if (over) this.letGo();
    }
    this.apply(news.status, news.here);
  };

  private apply(status: TermBrowserStatus, here: boolean): void {
    if (status.state === "gone" || status.state === "none") this.letGo();
    const h = holds.get(this.termId);
    const driving = h !== undefined && status.state === "person";
    if (h !== undefined && driving && status.page?.login === true) h.login = true;
    this.set({
      status,
      driving,
      here: status.state === "person" && (here || driving),
      login: driving && h.login,
      reload: driving && h.reload,
      ...(status.page === null ? { picture: null } : {}),
      ...(driving ? {} : { moving: false }),
    });
  }

  private letGo(): void {
    const h = holds.get(this.termId);
    if (h === undefined) return;
    h.queue.end();
    holds.delete(this.termId);
    this.set({ driving: false, login: false, reload: false, moving: false });
  }

  private readonly onInput = (news: InputNews): void => {
    const h = holds.get(this.termId);
    if (news.kind === "over") {
      this.letGo();
      this.say(news.words);
      void this.look();
      return;
    }
    if (h !== undefined && h.queue.empty) this.set({ moving: false });
    if (news.kind === "say") return this.say(news.words);
    if (this.state.notice !== null && Date.now() - this.noticeAt > NOTICE_MS) this.set({ notice: null });
    // The socket can have been faster, and then it is right.
    if (news.sentAt > this.newsAt) this.apply(news.answer.status, this.state.here);
  };

  private async onPicture(p: Picture): Promise<void> {
    const still = (): boolean => !this.ended && this.state.status?.page?.n === p.page;
    if (!still() || !(await this.deps.paint(p, still))) return;
    const { picture } = this.state;
    if (picture?.w !== p.cssW || picture.h !== p.cssH || picture.page !== p.page) this.set({ picture: { w: p.cssW, h: p.cssH, page: p.page } });
  }

  private async look(): Promise<void> {
    try {
      this.apply(await api.readBrowser(this.termId), false);
    } catch {
      // The socket says it when it is back.
    }
  }

  // -- what the person does -----------------------------------------------------------------------------------------
  private async doing<T>(busy: Busy, act: () => Promise<T>): Promise<T | null> {
    if (this.state.busy !== null) return null;
    this.set({ busy, notice: null });
    try {
      return await act();
    } catch (e) {
      if (api.refusalOf(e) === "browser-not-driving") this.letGo();
      if (busy === "give" && api.refusalOf(e) === "browser-not-emptied") this.offerReload(true);
      this.say(api.sentenceOf(e));
      void this.look();
      return null;
    } finally {
      this.set({ busy: null });
    }
  }

  async take(): Promise<boolean> {
    const { view, termId } = this;
    if (view === null) return false;
    const done = await this.doing("take", () => api.takeBrowser(termId, { view }));
    if (done === null) return false;
    holds.get(termId)?.queue.end();
    const h: Hold = {
      id: done.hold,
      since: done.status.person_since_unix,
      view,
      takenAt: Date.now(),
      queue: new InputQueue(done.hold, { send: (body, signal) => api.sendInput(termId, body, signal), tell: (news) => h.tell(news) }),
      tell: this.onInput,
      login: false,
      reload: !done.reloaded,
    };
    holds.set(termId, h);
    this.apply(done.status, true);
    return true;
  }

  async give(): Promise<boolean> {
    const h = holds.get(this.termId);
    if (h === undefined) return false;
    const done = await this.doing("give", async () => {
      await Promise.race([h.queue.whenSent(), new Promise((r) => setTimeout(r, DRAIN_MS))]);
      return api.giveBrowser(this.termId, { hold: h.id });
    });
    if (done === null) return false;
    this.letGo();
    this.apply(done.status, false);
    return true;
  }

  private offerReload(on: boolean): void {
    const h = holds.get(this.termId);
    if (h !== undefined) h.reload = on;
    this.set({ reload: on && h !== undefined });
  }

  reloadPage(): void {
    this.send([{ kind: "key", key: "reload" }]);
    this.offerReload(false);
    this.set({ notice: null });
  }

  /** Nothing goes while no picture is there: nobody saw what it would do. */
  send(events: readonly TermBrowserEvent[]): void {
    const h = holds.get(this.termId);
    const { driving, picture, busy } = this.state;
    if (h === undefined || !driving || picture === null || busy === "give" || events.length === 0) return;
    if (events.some(moves)) this.set({ moving: true });
    h.queue.add(picture.page, events);
  }

  async keep(keep: boolean): Promise<void> {
    const status = await this.doing("keep", () => api.keepLogins(this.termId, { keep }));
    if (status !== null) this.apply(status, this.state.here);
  }

  async forget(): Promise<boolean> {
    const status = await this.doing("forget", () => api.forgetBrowser(this.termId));
    if (status === null) return false;
    this.letGo();
    this.apply(status, false);
    return true;
  }
}
