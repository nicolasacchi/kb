// From a line that a search found to the place it was said, and back to the same results.
//
// The page that shows results names itself in the state of the link (`from`), and `entry` when its answer is kept in
// memory by the entry of the browser's history it belongs to (the Worklog). What the card of a helper needs besides,
// the words, the line and the helper's name, is content: it stays in the memory of this tab and is in no address, no
// history and no storage. A page that is opened without it shows the message all the same, without marks.

export interface WayBack {
  to: string;
  state?: { entry: string };
}

const field = (state: unknown, name: "from" | "entry"): string | null => {
  const value = (state as Record<string, unknown> | null | undefined)?.[name];
  return typeof value === "string" && value !== "" ? value : null;
};

/** The entry whose answer the page is to show again. */
export const resultsEntry = (state: unknown): string | null => field(state, "entry");

/** Where the arrow back leads, when the page before named itself: a path of this app, nothing else. */
export function wayBack(state: unknown): WayBack | null {
  const to = field(state, "from");
  if (to === null || !/^\/(?!\/)/.test(to)) return null;
  const entry = resultsEntry(state);
  return entry === null ? { to } : { to, state: { entry } };
}

export interface Said {
  /** What was searched. */
  words: string;
  /** The line of the result. */
  line?: string;
  /** Who said it, when it is a helper. */
  helper?: string;
}

const KEPT = 50;
const said = new Map<string, Said>();

/** `href`: the page the line leads to. */
export function rememberSaid(href: string, what: Said): void {
  said.delete(href);
  said.set(href, what);
  if (said.size > KEPT) said.delete(said.keys().next().value as string);
}

export const saidAt = (href: string): Said | undefined => said.get(href);

/** Only for tests. */
export function forgetSaid(): void {
  said.clear();
}
