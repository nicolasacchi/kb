// The project the person is at, and its corpora of documents. A terminal, a conversation and a board belong to a
// project; every other page keeps the last one of this tab, so that the way from a terminal to the Library does not
// forget it. A reload forgets it, and nothing is stored.
//
// It is only OFFERED: the corpus menu lists it first, a "save in" list too. What a page is about is still the address
// alone (#33). `components/chrome/ProjectHereKeeper.tsx` is the one writer.

import { useSyncExternalStore } from "react";
import { matchPath } from "react-router-dom";
import type { CorpusOutside } from "../api/generated/CorpusOutside";
import { withKb } from "./navItems";
import { openTermParam } from "./termId";

export interface Place {
  kind: "terminal" | "session" | "board";
  id: string;
}

/** The terminal, the conversation or the board an address is about. */
export function placeOf(pathname: string): Place | null {
  const id = (path: string): string | undefined => matchPath({ path, end: true }, pathname)?.params.id;
  const term = openTermParam(id("/terminals/:id") ?? null);
  if (term !== null) return { kind: "terminal", id: term };
  const session = id("/sessions/:id");
  if (session) return { kind: "session", id: session };
  const board = id("/slates/:id");
  return board ? { kind: "board", id: board } : null;
}

export const placeKey = (p: Place): string => `${p.kind}:${p.id}`;

export interface ProjectHere {
  /** The page it was read from (`placeKey`); null before there was one. */
  place: string | null;
  /** That page is on screen now. */
  onPage: boolean;
  /** What that page calls the project; "" when it names none. */
  project: string;
  /** The project's own name; "" when kb knows no such project. */
  label: string;
  /** Its corpora of documents, the first to offer first. */
  corpora: readonly string[];
  /** The corpora somebody outside can see, whatever the project. */
  outside: readonly CorpusOutside[];
}

const NOWHERE: ProjectHere = { place: null, onPage: false, project: "", label: "", corpora: [], outside: [] };

let here: ProjectHere = NOWHERE;
const subs = new Set<() => void>();

export const getProjectHere = (): ProjectHere => here;

export function setProjectHere(next: ProjectHere): void {
  here = next;
  for (const tell of [...subs]) tell();
}

/** Only for tests: this tab has been at no project. */
export function forgetProjectHere(): void {
  setProjectHere(NOWHERE);
}

function subscribe(tell: () => void): () => void {
  subs.add(tell);
  return () => {
    subs.delete(tell);
  };
}

export function useProjectHere(): ProjectHere {
  return useSyncExternalStore(subscribe, getProjectHere, getProjectHere);
}

export interface DocsDoor {
  to: string;
  text: string;
  /** Which corpus opens, and where the others are. */
  title: string;
}

/** The way from the terminal or conversation at `place` to the documents of its project; null when it has none. */
export function docsDoor(at: ProjectHere, place: string): DocsDoor | null {
  const [first, ...others] = at.corpora;
  if (at.place !== place || first === undefined) return null;
  const more = others.length === 0 ? "" : `. The corpus menu has ${others.length} more`;
  return { to: withKb("/", first), text: `Documents of ${at.label}`, title: `Opens ${first}${more}` };
}

export function useDocsDoor(kind: Place["kind"], id: string): DocsDoor | null {
  return docsDoor(useProjectHere(), placeKey({ kind, id }));
}
