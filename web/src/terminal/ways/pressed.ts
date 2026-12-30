// WAYS-BUTTON - what this browser remembers of its own presses, by terminal: which message it was, so that its text
// can be put on the prompt later, also after a reload. The text itself is kept in memory only.

import type { Pressed } from "./waysModel";

const KEY = "kb:term.ways-pressed";
const MAX = 20;
const MAX_AGE_S = 86_400;

type Held = Record<string, Pressed>;

const texts = new Map<string, string>();
const listeners = new Set<() => void>();
let held: Held | null = null;

const isPressed = (v: unknown): v is Pressed => {
  const p = v as Partial<Pressed> | null;
  return typeof p === "object" && p !== null && typeof p.request === "string" && typeof p.from === "string" && typeof p.at === "number" && (p.act === "way" || p.act === "back" || p.act === "return");
};

function load(): Held {
  if (held !== null) return held;
  held = {};
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    const now = Date.now() / 1000;
    if (typeof raw === "object" && raw !== null) {
      for (const [term, p] of Object.entries(raw)) if (isPressed(p) && now - p.at < MAX_AGE_S) held[term] = p;
    }
  } catch {
    // Without a store it lasts as long as the page.
  }
  return held;
}

function save(next: Held): void {
  held = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // As above.
  }
  listeners.forEach((l) => l());
}

export function rememberPress(termId: string, p: Pressed, text?: string): void {
  const rest = Object.entries(load())
    .filter(([id]) => id !== termId)
    .sort((a, b) => b[1].at - a[1].at)
    .slice(0, MAX - 1);
  if (text !== undefined) texts.set(p.request, text);
  save({ ...Object.fromEntries(rest), [termId]: p });
}

/** The press of `termId`, unless it is not `request` any more. */
export function forgetPress(termId: string, request: string): void {
  const now = load();
  if (now[termId]?.request !== request) return;
  texts.delete(request);
  const { [termId]: _, ...rest } = now;
  save(rest);
}

export const pressOfTerm = (termId: string): Pressed | null => load()[termId] ?? null;
export const pressText = (request: string): string | undefined => texts.get(request);

export function subscribePressed(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

export function resetPressedForTest(): void {
  held = null;
  texts.clear();
}
