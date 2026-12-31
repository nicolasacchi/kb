// Which page of kb in this browser raises a system notification: none while the operator is at one of them, else one.
//
// Every page holds a Web Lock whose name says what it is: whether it has the focus, and what it shows. A lock goes
// with its page, also when that crashes, and no page has to answer. Which page raises a notice is worked out by each
// of them from the same list (`speaker`), so nobody has to be asked.
//
// Not the page's visibility: a desktop need not tell a browser that a window is out of sight. Where there are no Web
// Locks (a page over plain http), or they do not answer, a page goes by its own visibility.

/** What a page says of itself. */
export interface PageFacts {
  /** The operator is at it. */
  readonly here: boolean;
  /** It is one of the terminal pages. */
  readonly hub: boolean;
  /** The terminals it shows. */
  readonly terms: readonly string[];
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
      pages.set(p.id, { id: p.id, turn: p.turn, here: p.here === true, hub: p.hub === true, terms: p.terms });
    } catch {
      // A page of another version of kb.
    }
  }
  return [...pages.values()].map(({ id, here, hub, terms }) => ({ id, here, hub, terms }));
}

/**
 * The page that raises a notice about `term` (null: about several); null when the operator is at one of the pages. A
 * click brings that page to the front, so the one that shows the terminal is first, then a terminal page, then any
 * other; of equal ones the one opened first.
 */
export function speaker(pages: readonly KbPage[], term: string | null): string | null {
  if (pages.some((p) => p.here)) return null;
  const rank = (p: KbPage): number => (term !== null && p.terms.includes(term) ? 0 : p.hub ? 1 : 2);
  const [first] = [...pages].sort((a, b) => rank(a) - rank(b) || (a.id < b.id ? -1 : 1));
  return first?.id ?? null;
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

/** Whether this page raises the notice about `term` (null: about several). */
export async function speaks(term: string | null): Promise<boolean> {
  const lm = locks();
  if (lm === null) return document.hidden;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<null>((resolve) => {
    timer = setTimeout(() => resolve(null), ASK_MS);
  });
  const pages = await Promise.race([askPages(lm), late]);
  clearTimeout(timer);
  if (pages === null) return document.hidden;
  if (isHere()) return false;
  // What this page said of itself may be older than that: a focus that leaves from a document's frame tells it nothing.
  return speaker(pages.map((p) => (p.id === me ? { ...p, here: false } : p)), term) === me;
}

/** Test seam: another page, that has said nothing yet. */
export function __resetPages(): void {
  sayPage(null);
  said = null;
  me = newId();
}
