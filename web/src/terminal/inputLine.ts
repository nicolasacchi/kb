// The order of what this page types into one terminal.
//
// Input leaves the page on two ways: over the terminal's WebSocket, and as POST
// requests (`paste`, `enter`, `keys`). Two requests can use two connections, so
// the second may reach the daemon first, and so may a request made after a
// typed key, or a key typed after a request. The daemon keeps the order in which
// input reaches it; it cannot know another one.
//
// So a terminal has one line. An input that finds it empty goes at once. One
// that finds another on its way waits for the answer, and keys that wait
// together share the next request, so fast taps wait for one answer and not for
// one each. When an input is lost or refused, those that wait for it are not
// sent (an Enter must not follow a paste that never came), and their callers are
// told. Lines of different terminals know nothing of each other, and a line
// goes on when the reader looks at another terminal.
//
// Ctrl-C never waits, and Esc does not wait for an Enter: the runner may hold
// one for seconds, until the screen is quiet. Both take what was not sent yet off
// the line, as a tty does with typed input on an interrupt.
//
// In memory only. No bytes are logged or kept after they were sent.

import { DriveError } from "./phone/driveError";
import type { KeyName } from "./phone/keys";

/** A request without an answer for this long is given up. */
export const INPUT_LIMIT_MS = 10_000;
/** The same for one that presses Enter, which waits for a quiet screen first. */
export const ENTER_LIMIT_MS = 25_000;

export const HUNG_TEXT = "The terminal did not answer. The input may still have arrived: look before you go on.";
export const LOST_BEFORE_TEXT = "Not sent: the input before it did not go through.";
export const INTERRUPTED_TEXT = "Not sent: an interrupt came first.";
export const DROPPED_TEXT = "Not sent: the connection dropped while you typed. Look at the terminal, then send it again.";

/** The most key names one `keys` request may carry (the daemon's own limit). */
const MAX_KEYS = 32;

/** What an input may overtake: everything, or an Enter that the runner holds. */
export type Overtakes = "all" | "enter";

export interface Input<T> {
  /** Asked when its turn comes, right before `send`. False: it is not sent. */
  still?: () => Promise<boolean>;
  /** Send it. Called once, when its turn comes. */
  send(signal: AbortSignal): Promise<T>;
  /** Whether the terminal took it. Absent: every answer means yes. */
  took?: (answer: T) => boolean;
  /** It presses Enter through the runner's quiet guard. */
  enter?: boolean;
  /** It leaves the program's input line empty. */
  empties?: boolean;
  overtakes?: Overtakes;
  /** It goes over the WebSocket itself, behind what was typed there. */
  typed?: boolean;
}

/** One `keys` request. More keys may join it while it waits. */
interface KeyRun {
  viewer: string | null;
  keys: KeyName[];
  answer: Promise<void>;
}

interface Item {
  enter: boolean;
  empties: boolean;
  /** It is an Esc or a Ctrl-C itself. */
  interrupts: boolean;
  run: KeyRun | null;
  /** Sends it; never rejects. */
  go(): Promise<Outcome>;
  drop(why: DriveError): void;
  /** Its turn has come, but it was not sent yet: drop it. False when it is too late for that. */
  recall(why: DriveError): boolean;
}

/** The way of one input whose turn has come. */
interface Trip {
  sent: boolean;
  giveUp(why: DriveError): void;
}

interface Outcome {
  /** The terminal took it. */
  took: boolean;
  /** Give the caller the answer or the error. */
  tell(): void;
}

interface Line {
  flying: Set<Item>;
  waiting: Item[];
}

/**
 * Whether what was typed over a WebSocket has arrived: null when there is nothing to wait for, false when
 * the connection cannot say.
 */
export type TypedArrived = () => Promise<boolean> | null;

/** Lines with something in them. An empty one is dropped. */
const lines = new Map<string, Line>();
const sockets = new Map<string, Set<TypedArrived>>();

/** Name a WebSocket that types into `termId`. Returns the function that forgets it. */
export function addTypingSocket(termId: string, arrived: TypedArrived): () => void {
  const set = sockets.get(termId) ?? new Set<TypedArrived>();
  sockets.set(termId, set.add(arrived));
  return () => {
    set.delete(arrived);
    if (set.size === 0 && sockets.get(termId) === set) sockets.delete(termId);
  };
}

/** Whether input is on its way to `termId`: what is typed now has to wait. */
export function lineBusy(termId: string): boolean {
  return lines.has(termId);
}

/** Whether something on its way leaves the program's input line empty. */
export function lineEmptying(termId: string): boolean {
  const line = lines.get(termId);
  return line !== undefined && [...line.flying, ...line.waiting].some((i) => i.empties);
}

/** Send `input` when its turn comes: now, on an empty line. */
export function inLine<T>(termId: string, input: Input<T>): Promise<T> {
  return queue(termId, input, null);
}

/**
 * Send named keys when their turn comes, in one request with the keys that wait right before them. Nothing
 * joins behind an Esc: a program reads Esc and a key that arrive together as Alt and that key.
 */
export function keysInLine(
  termId: string,
  viewer: string | null,
  keys: readonly KeyName[],
  input: Pick<Input<void>, "empties" | "overtakes"> & {
    post(keys: readonly KeyName[], signal: AbortSignal): Promise<void>;
  },
): Promise<void> {
  const line = lines.get(termId);
  const last = line?.waiting[line.waiting.length - 1];
  if (
    line && last?.run &&
    !passes(line, input.overtakes) &&
    last.run.viewer === viewer &&
    last.run.keys[last.run.keys.length - 1] !== "Esc" &&
    last.run.keys.length + keys.length <= MAX_KEYS
  ) {
    last.run.keys.push(...keys);
    if (input.empties) last.empties = true;
    return last.run.answer;
  }
  const run: KeyRun = { viewer, keys: [...keys], answer: Promise.resolve() };
  run.answer = queue<void>(
    termId,
    { send: (signal) => input.post(run.keys, signal), empties: input.empties, overtakes: input.overtakes },
    run,
  );
  return run.answer;
}

function queue<T>(termId: string, input: Input<T>, run: KeyRun | null): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const trip: Trip = { sent: false, giveUp: () => {} };
    put(termId, input.overtakes, {
      enter: input.enter === true,
      empties: input.empties === true,
      interrupts: input.overtakes !== undefined,
      run,
      go: async () => {
        try {
          const answer = await limited(termId, input, trip);
          return { took: input.took?.(answer) ?? true, tell: () => resolve(answer) };
        } catch (e) {
          return { took: false, tell: () => reject(e) };
        }
      },
      drop: reject,
      recall: (why) => {
        if (trip.sent) return false;
        trip.giveUp(why);
        return true;
      },
    });
  });
}

function passes(line: Line, overtakes: Overtakes | undefined): boolean {
  if (overtakes === "all") return true;
  return overtakes === "enter" && [...line.flying].some((i) => i.enter);
}

function put(termId: string, overtakes: Overtakes | undefined, item: Item): void {
  let line = lines.get(termId);
  if (line === undefined) {
    line = { flying: new Set(), waiting: [] };
    lines.set(termId, line);
  } else if (passes(line, overtakes)) {
    const error = new DriveError(0, null, INTERRUPTED_TEXT);
    for (const flying of [...line.flying]) {
      // A second Esc does not take back the first.
      if (flying.interrupts && overtakes === "enter") continue;
      if (flying.recall(error)) line.flying.delete(flying);
    }
    dropWaiting(line, error);
  } else {
    line.waiting.push(item);
    return;
  }
  start(termId, line, item);
}

function start(termId: string, line: Line, item: Item): void {
  line.flying.add(item);
  // All in one step: what a caller sends when it hears the answer is a new input, not one that waited.
  void item.go().then(({ took, tell }) => {
    const recalled = !line.flying.delete(item);
    tell();
    // The interrupt that recalled it took its place: what waits now was made after that.
    if (recalled) return;
    if (!took) dropWaiting(line, new DriveError(0, null, LOST_BEFORE_TEXT));
    if (line.flying.size > 0) return;
    const next = line.waiting.shift();
    if (next) start(termId, line, next);
    else lines.delete(termId);
  });
}

/** One error for all of them, so that the reader is told once (`tellOnce`). */
function dropWaiting(line: Line, error: DriveError): void {
  for (const item of line.waiting.splice(0)) item.drop(error);
}

async function limited<T>(termId: string, input: Input<T>, trip: Trip): Promise<T> {
  const abort = new AbortController();
  const givenUp = new Promise<never>((_resolve, reject) => {
    trip.giveUp = (why) => {
      reject(why);
      abort.abort();
    };
  });
  const timer = setTimeout(
    () => trip.giveUp(new DriveError(0, null, HUNG_TEXT)),
    input.enter ? ENTER_LIMIT_MS : INPUT_LIMIT_MS,
  );
  try {
    return await Promise.race([whenReady(termId, input, abort.signal, trip), givenUp]);
  } finally {
    clearTimeout(timer);
  }
}

/** Send it, but a request only after what was typed over the WebSocket has arrived. */
async function whenReady<T>(termId: string, input: Input<T>, signal: AbortSignal, trip: Trip): Promise<T> {
  // Ctrl-C does not wait for that either.
  const typed = input.typed || input.overtakes === "all" ? [] : [...(sockets.get(termId) ?? [])];
  const open = typed.map((arrived) => arrived()).filter((p): p is Promise<boolean> => p !== null);
  if (open.length > 0 && (await Promise.all(open)).includes(false)) throw new DriveError(0, null, DROPPED_TEXT);
  if (input.still && !(await input.still())) throw new DriveError(0, null, "Not sent.");
  // Given up while it waited: the caller knows already, and nothing may follow.
  if (signal.aborted) throw new DriveError(0, null, INTERRUPTED_TEXT);
  trip.sent = true;
  return input.send(signal);
}

const told = new WeakSet<object>();

/** True the first time an error is seen: inputs that failed together share one, and one message is enough. */
export function tellOnce(e: unknown): boolean {
  if (typeof e !== "object" || e === null) return true;
  if (told.has(e)) return false;
  told.add(e);
  return true;
}
