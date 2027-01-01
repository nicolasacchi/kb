// WINDOWS: what one window of kb is about: everything, one project or one named group. The address says it
// (`?project=` or `?group=`), so a window can be bookmarked, reloaded and put where the operator wants it.
//
// RULE (#33): what a page SHOWS comes from its address (`useScope`). The value remembered here only BUILDS links: about
// sixty places make an address of a terminal, and the one builder (`buildHubUrl`) reads it, so none of them can forget
// the choice. The way back from a page that names no choice (a search, a session) keeps it for the same reason.
//
// One writer: the app, with each address it draws, before anything that makes a link (`keepScope`). It is this tab's
// own and outlives a reload. No storage key that tabs share says what one of them shows.

import { useMemo } from "react";
import { useLocation } from "react-router-dom";

/** A project by the name the daemon gives its rows, or a named group by its id. No scope (null) is everything. */
export type Scope = { project: string } | { group: string };

const KEY = "kb.term.scope";
const GROUP_RE = /^g_[0-9a-f]{12}$/;
const PROJECT_MAX = 256;
// eslint-disable-next-line no-control-regex
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/;

function validProject(v: unknown): v is string {
  // A project is the basename of a folder: it never contains "/" (except the root's own "/").
  return typeof v === "string" && v !== "" && v.length <= PROJECT_MAX && !CONTROL_RE.test(v) && (v === "/" || !v.includes("/"));
}

/** The scope these two words name; the group wins, and a word that is no name says nothing. */
export function scopeFrom(project: unknown, group: unknown): Scope | null {
  if (typeof group === "string" && GROUP_RE.test(group)) return { group };
  return validProject(project) ? { project } : null;
}

/** One word for a scope: to compare, to remember, and as a key. Everything is "". */
export const scopeKey = (s: Scope | null): string => (s === null ? "" : "group" in s ? `group:${s.group}` : `project:${s.project}`);

function fromKey(key: string): Scope | null {
  if (key.startsWith("group:")) return scopeFrom(null, key.slice(6));
  return key.startsWith("project:") ? scopeFrom(key.slice(8), null) : null;
}

/** `/w/g/<id>/...` and `/w/p/<name>/...`: a window that is an app of its own (`windowApp.ts`). */
const APP_RE = /^\/w\/([pg])\/([^/]+)\//;

function appAt(pathname: string): { base: string; scope: Scope } | null {
  const m = APP_RE.exec(pathname);
  if (m === null) return null;
  try {
    const key = decodeURIComponent(m[2]);
    const scope = m[1] === "g" ? scopeFrom(null, key) : scopeFrom(key, null);
    return scope === null ? null : { base: m[0], scope };
  } catch {
    return null;
  }
}
const appHere = (): ReturnType<typeof appAt> => (typeof window === "undefined" ? null : appAt(window.location.pathname));

/** What the pages of this app stand under, for the router: its own path, and "/" for kb itself. Only a page load changes it. */
export const appBase = (): string => appHere()?.base ?? "/";

/** What this window is about as an app of its own: every address in it, until one names another choice. */
export const appScope = (): Scope | null => appHere()?.scope ?? null;

/** The path as the router knows it, for code that reads `window.location`. */
export const routePath = (): string => window.location.pathname.slice(appBase().length - 1);

/** The list of terminals or the page of one. `/terminals/_review` and its neighbours are about all of them. */
const NAMES_SCOPE = /^\/terminals(?:\/(?!_)[^/]*)?\/?$/;

/** The page can be about one project or group. */
export const namesScope = (pathname: string): boolean => NAMES_SCOPE.test(pathname);

/** What an address says, or the app it is in; null where neither says anything. */
export function scopeAt(pathname: string, search: string): Scope | null {
  if (!NAMES_SCOPE.test(pathname)) return null;
  const q = new URLSearchParams(search);
  return scopeFrom(q.get("project"), q.get("group")) ?? appScope();
}

/** Not read from the tab's storage yet: undefined. */
let here: Scope | null | undefined;

/** The scope a link gets that names none. Never what a page shows. */
export function scopeHere(): Scope | null {
  if (here === undefined) {
    try {
      here = fromKey(window.sessionStorage.getItem(KEY) ?? "");
    } catch {
      here = null;
    }
  }
  return here ?? appScope();
}

/** The app is at this address now. A page that names no scope leaves the one of before, for the way back. */
export function keepScope(pathname: string, search: string): void {
  if (!NAMES_SCOPE.test(pathname)) return;
  const next = scopeAt(pathname, search);
  if (scopeKey(next) === scopeKey(scopeHere())) return;
  here = next;
  try {
    if (next === null) window.sessionStorage.removeItem(KEY);
    else window.sessionStorage.setItem(KEY, scopeKey(next));
  } catch {
    // The memory of the page is what is left.
  }
}

/** What this page is about, from its address. Its identity holds while the choice does. */
export function useScope(): Scope | null {
  const { pathname, search } = useLocation();
  const key = scopeKey(scopeAt(pathname, search));
  return useMemo(() => fromKey(key), [key]);
}

/** Test seam: `forget` clears the tab's storage too, else only what the page remembers (a reload). */
export function resetScopeForTest(forget = true): void {
  here = undefined;
  if (forget && typeof window !== "undefined") window.sessionStorage.removeItem(KEY);
}
