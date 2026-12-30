// The page, the panel, the menu and the session page all say "Board". The daemon, its addresses and `kb slate` keep the
// older word, because agents read and type it. What the daemon says about a board is put in the reader's word here,
// before it is drawn.

const SAID: Readonly<Record<string, string>> = {
  "no slate": "no board",
  "slate unreadable": "the board could not be read",
};

/** The daemon's reason why there is no board to show; any other reason is passed on as it is. */
export function boardReason(reason: string | undefined): string | undefined {
  return reason !== undefined && Object.hasOwn(SAID, reason) ? SAID[reason] : reason;
}

/** True when a read failed because nothing was ever posted there (the server's `slate-unknown` problem), not because the daemon is unreachable; a bare 404 or any other text is a failure. */
export function isNoBoard(error: string | null): boolean {
  return error !== null && /slate-unknown/.test(error);
}

/** The older word in a sentence of the daemon: not in a command (`kb slate`), a path or a name in quotes. */
const OLDER = /(?<!["\w/.-]|kb )slate(s?)(?![\w"-])/g;

/** A failed read of a board or of the list, in the reader's word and without the name of the program's own error. */
export function boardError(error: string): string {
  if (isNoBoard(error)) return "there is no board with this name";
  if (/\bbad-slug: /.test(error)) return "a board cannot have this name";
  return error.replace(/^SlateApiError: /, "").replace(OLDER, "board$1");
}
