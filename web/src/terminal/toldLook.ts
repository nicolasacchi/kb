// LOOKLIVE - what the program in each terminal was told: light or dark, and whether it follows a change.
//
// The daemon's list says it, for a runner that has a look at all. It rides beside the `["terms"]` query like the
// limit does (`api/terms.ts`), because what draws a terminal is no React component (`engine.ts`) and must not wait
// for one. Nothing here is stored, and nothing here decides: `termStyles.ts` draws by it, `liveLook.ts` changes it.
//
// A list read that began before a change was answered still says the old word. Every word carries the moment it was
// learned, so such a read does not turn the terminal back for a moment.

export type Look = "light" | "dark";

export interface Told {
  look: Look;
  /** The program was started on a theme that follows the look. */
  follows: boolean;
  /** Claude or omp: kb gives those a theme, unless they were left on their own. */
  themed: boolean;
}

/** The fields of a list row this reads. */
export interface LookRow {
  id: string;
  harness?: string | null;
  stale: boolean;
  look?: Look;
  look_follows?: boolean;
  ended?: unknown;
}

interface Entry extends Told {
  at: number;
}

let clock = 0;
let capable = false;
/** The last read did not say that the runner takes a look, after others that did. */
let missed = false;
let told: ReadonlyMap<string, Entry> = new Map();
const listeners = new Set<() => void>();

/** `fn` runs when a terminal's word is another one than before. */
export function subscribeLooks(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

function put(next: ReadonlyMap<string, Entry>, can: boolean): void {
  const same =
    can === capable &&
    next.size === told.size &&
    [...next].every(([id, e]) => {
      const was = told.get(id);
      return was !== undefined && was.look === e.look && was.follows === e.follows;
    });
  told = next;
  capable = can;
  if (!same) for (const fn of [...listeners]) fn();
}

/** A list read begins; its number goes to `publishLooks` with the answer. */
export const beginLookRead = (): number => ++clock;

export function publishLooks(read: number, launchLook: boolean, rows: readonly LookRow[]): void {
  // The capability comes from a second question to the runner, which can fail alone. A row with a look says it too.
  const can = launchLook || rows.some((r) => r.look !== undefined);
  if (!can) {
    // Once is that failed question, not an older runner: forgetting everything would repaint what is on screen.
    if (capable && !missed) {
      missed = true;
      return;
    }
    return put(new Map(), false);
  }
  missed = false;
  const next = new Map<string, Entry>();
  for (const r of rows) {
    const was = told.get(r.id);
    if (was !== undefined && was.at > read) next.set(r.id, was);
    // It runs no program that was told anything; what it starts with again is said when it is resumed.
    else if (r.ended !== undefined) continue;
    // One that did not answer says nothing, so what is known of it stays.
    else if (r.stale && r.look === undefined) {
      if (was !== undefined) next.set(r.id, was);
    } else {
      const themed = r.harness === "claude" || r.harness === "omp";
      next.set(r.id, { look: r.look ?? "dark", follows: r.look_follows === true, themed, at: read });
    }
  }
  put(next, can);
}

/** The runner takes a look, at launch and later. False until the first list says so. */
export const takesLook = (): boolean => capable;

/** What the program in `id` was told, or null: an older runner, an ended terminal, or one not in the list (yet). */
export function toldLook(id: string): Told | null {
  return capable ? (told.get(id) ?? null) : null;
}

/** A change was sent: it is drawn at once, and no list read has a say until `settleLook`. */
export function expectLook(id: string, look: Look): void {
  note(id, look, Infinity);
}

/** The change was answered: `look` is what the program was told last. */
export function settleLook(id: string, look: Look): void {
  note(id, look, ++clock);
}

/** A change of `id` was sent and is not answered yet. */
export const isTelling = (id: string): boolean => told.get(id)?.at === Infinity;

function note(id: string, look: Look, at: number): void {
  const was = told.get(id);
  if (was === undefined) return;
  put(new Map(told).set(id, { ...was, look, at }), capable);
}

/** Test seam. */
export function resetToldLookForTest(): void {
  clock = 0;
  capable = false;
  missed = false;
  told = new Map();
}
