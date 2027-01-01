// Which page of kb in this browser says something: one shows the toast, and one raises the system notification, none
// while the operator is at one of them. With windows of their own for a project or a group (`hub/scopeHere.ts`) it is
// the window the terminal belongs to.
//
// Every page holds a Web Lock whose name says what it is: whether it has the focus, and what it shows. A lock goes
// with its page, also when that crashes, and no page has to answer. Which page raises a notice is worked out by each
// of them from the same list (`speaker`, `toaster`), so nobody has to be asked.
//
// Not the page's visibility: a desktop need not tell a browser that a window is out of sight. Where there are no Web
// Locks (a page over plain http), or they do not answer, a page goes by its own visibility and shows every toast.

import { scopeKey } from "../hub/scopeHere";
import type { NoticeAbout } from "./places";

/** What a page says of itself. */
export interface PageFacts {
  /** The operator is at it. */
  readonly here: boolean;
  /** It is one of the terminal pages. */
  readonly hub: boolean;
  /** The terminals it shows. */
  readonly terms: readonly string[];
  /** What its address says it is about (`scopeKey`); "" is everything, and so is a page that is no terminal page. */
  readonly scope: string;
  /** Nothing on it says who waits elsewhere: it is about everything, or its column is not in sight. */
  readonly covers: boolean;
  /** The browser does not call it hidden. */
  readonly seen: boolean;
}

export interface KbPage extends PageFacts {
  readonly id: string;
}

export const PAGE_LOCK = "kb-page:";
/** A list of locks that takes longer than this is not waited for. */
export const ASK_MS = 200;

const newId = (): string => `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;

/** This page. In memory: a tab that is duplicated copies its session storage. The page opened first sorts first. */
let me = newId();
/** Tells what a page said last from what it said before, while it holds both. */
let turn = 0;
let said: string | null = null;
let letGo: (() => void) | null = null;
let held: Promise<boolean> = Promise.resolve(false);

function locks(): LockManager | null {
  return typeof navigator === "undefined" ? null : (navigator.locks ?? null);
}

/** Whether pages can tell each other where the operator is. */
export function pagesKnown(): boolean {
  return locks() !== null;
}

/** Whether the operator is at this page. */
export function isHere(): boolean {
  if (typeof document === "undefined") return true;
  return !document.hidden && (!pagesKnown() || document.hasFocus());
}

/** Tell the other pages what this one is; null when it raises nothing (it is still loading, or it goes). */
export function sayPage(facts: PageFacts | null): void {
  const next = facts === null ? null : JSON.stringify(facts);
  const lm = locks();
  if (next === said || lm === null) return;
  said = next;
  const before = letGo;
  letGo = null;
  if (facts === null) {
    before?.();
    held = Promise.resolve(false);
    return;
  }
  const name = PAGE_LOCK + JSON.stringify({ ...facts, id: me, turn: ++turn });
  const over = new Promise<void>((resolve) => {
    letGo = resolve;
  });
  held = new Promise<boolean>((resolve) => {
    // The old one goes only when the new one is there: in between, the page would be missing from the list.
    const swap = (got: boolean): void => {
      before?.();
      resolve(got);
    };
    const hold = async (): Promise<void> => {
      await lm.request(name, () => {
        swap(true);
        return over;
      });
    };
    hold().catch(() => swap(false));
  });
}

/** The pages that hold these locks, each by what it said last. */
export function readPages(names: readonly (string | undefined)[]): KbPage[] {
  const pages = new Map<string, KbPage & { turn: number }>();
  for (const name of names) {
    if (name === undefined || !name.startsWith(PAGE_LOCK)) continue;
    try {
      const p = JSON.parse(name.slice(PAGE_LOCK.length)) as Partial<KbPage & { turn: number }>;
      if (typeof p.id !== "string" || typeof p.turn !== "number" || !Array.isArray(p.terms)) continue;
      if ((pages.get(p.id)?.turn ?? -1) >= p.turn) continue;
      pages.set(p.id, {
        id: p.id,
        turn: p.turn,
        here: p.here === true,
        hub: p.hub === true,
        terms: p.terms,
        // One of an older version is about everything.
        scope: typeof p.scope === "string" ? p.scope : "",
        covers: p.covers !== false,
        seen: p.seen === true,
      });
    } catch {
      // A page of another version of kb.
    }
  }
  return [...pages.values()].map(({ turn: _turn, ...page }) => page);
}

/** The window is the one of its group, or of its project. */
const ofGroup = (p: KbPage, a: NoticeAbout): boolean => a.group !== null && p.scope === scopeKey({ group: a.group });
const ofProject = (p: KbPage, a: NoticeAbout): boolean => p.scope === scopeKey({ project: a.project });

/** The page with the lowest rank; of equal ones the one that the later tests prefer, then the one opened first. */
function best(pages: readonly KbPage[], rank: (p: KbPage) => number, ...prefer: ((p: KbPage) => boolean)[]): string | null {
  const score = (p: KbPage): number[] => [rank(p), ...prefer.map((f) => (f(p) ? 0 : 1))];
  const [first] = [...pages].sort((a, b) => {
    const [x, y] = [score(a), score(b)];
    const at = x.findIndex((n, i) => n !== y[i]);
    return at === -1 ? (a.id < b.id ? -1 : 1) : x[at] - y[at];
  });
  return first?.id ?? null;
}

/**
 * The page that raises the system notification; null when the operator is at one of the pages. A click brings that page
 * to the front, so the one that shows the terminal is first, then the window of its group, then that of its project,
 * then a window of everything, then any other.
 */
export function speaker(pages: readonly KbPage[], about: NoticeAbout | null): string | null {
  if (pages.some((p) => p.here)) return null;
  const rank = (p: KbPage): number => {
    if (about !== null) {
      if (p.terms.includes(about.term)) return 0;
      if (ofGroup(p, about)) return 1;
      if (ofProject(p, about)) return 2;
    }
    return !p.hub ? 5 : p.scope === "" ? 3 : 4;
  };
  return best(pages, rank);
}

/**
 * The page that shows the toast. First the one the operator is at, when nothing else on it would say it (`covers`) or
 * the terminal is its own; else the window of its group, of its project, one that is about everything, any other. In a
 * window of another choice the line at the foot of the column says who waits elsewhere. A page that is no terminal page
 * is no such window: it has no mark to find later, so a toast is not put there while he is at another page.
 */
export function toaster(pages: readonly KbPage[], about: NoticeAbout | null): string | null {
  const someone = pages.some((p) => p.here);
  const rank = (p: KbPage): number => {
    const group = about !== null && ofGroup(p, about);
    const project = about !== null && ofProject(p, about);
    if (p.here && (about === null || p.covers || group || project || p.terms.includes(about.term))) return 0;
    return group ? 1 : project ? 2 : p.scope === "" && (p.hub || !someone) ? 3 : 4;
  };
  return best(
    pages,
    rank,
    (p) => p.here,
    (p) => p.seen,
    (p) => p.hub,
  );
}

/** Null: the browser does not say. */
async function askPages(lm: LockManager): Promise<KbPage[] | null> {
  try {
    if (!(await held)) return null;
    const { held: list } = await lm.query();
    const pages = readPages((list ?? []).map((l) => l.name));
    return pages.some((p) => p.id === me) ? pages : null;
  } catch {
    return null;
  }
}

/** What this page raises of a notice; `about` is null for one about several terminals, or about none. */
export interface Voice {
  toast(about: NoticeAbout | null): boolean;
  system(about: NoticeAbout | null): boolean;
}

/** Where no other page can be asked: twice is better than never. */
export const ALONE: Voice = { toast: () => true, system: () => document.hidden };

/** Asked once for everything that one change brings. */
export async function voice(): Promise<Voice> {
  const lm = locks();
  if (lm === null) return ALONE;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<null>((resolve) => {
    timer = setTimeout(() => resolve(null), ASK_MS);
  });
  const asked = await Promise.race([askPages(lm), late]);
  clearTimeout(timer);
  if (asked === null) return ALONE;
  // What this page said of itself may be older than that: a focus that leaves from a document's frame tells it nothing.
  const pages = asked.map((p) => (p.id === me ? { ...p, here: isHere() } : p));
  return { toast: (about) => toaster(pages, about) === me, system: (about) => speaker(pages, about) === me };
}

/** Test seam: another page, that has said nothing yet. */
export function __resetPages(): void {
  sayPage(null);
  said = null;
  me = newId();
}
