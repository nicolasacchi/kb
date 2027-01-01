// A small picture for each project, in the project's colour, beside every terminal of it in the left column. A project
// gets one by itself and keeps it; the operator can choose another (the menu at the head of the project in the large
// column). Kept in this browser.
//
// Two projects of the list never have the same picture in the same colour, and never the same picture while there are
// enough of them.

import { useEffect, useMemo, useSyncExternalStore } from "react";
import { fnv1a } from "../../lib/derive";

/** How many `--prov-hue-N` tokens every theme has (`PROV_HUES` in `@kb/ui/themes/derive`, held equal by the test). */
export const PROJECT_HUES = 8;
const hueOf = (project: string): number => fnv1a(project) % PROJECT_HUES;
/** The colour token of a project: the same in every tab and after a reload. */
export const projectHue = (project: string): string => `var(--prov-hue-${hueOf(project)})`;

/** The pictures by name, each the path of a 24-unit drawing. */
export const PROJECT_ICONS = {
  globe: "M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0M3 12h18M12 3c4 5 4 13 0 18M12 3c-4 5-4 13 0 18",
  cart: "M3 5h3l3 10h9l2-7H7M8.5 19.5h3M15.5 19.5h3",
  layers: "M12 3l9 5-9 5-9-5zM3 13l9 5 9-5",
  book: "M12 6c-2-2-5-2-9-2v14c4 0 7 0 9 2 2-2 5-2 9-2V4c-4 0-7 0-9 2zM12 6v14",
  house: "M4 11l8-7 8 7v9h-5v-6H9v6H4z",
  cup: "M4 8h12v7a5 5 0 0 1-5 5H9a5 5 0 0 1-5-5zM16 10h2a2.5 2.5 0 0 1 0 5h-2M8 3v2M12 3v2",
  leaf: "M5 19C4 9 10 4 20 4c0 10-5 16-15 15zM5 19l8-8",
  bolt: "M13 3L5 14h6l-1 7 9-12h-6z",
  star: "M12 3l2.8 5.8 6.2.9-4.5 4.4 1.1 6.3L12 17.4l-5.6 3 1.1-6.3L3 9.7l6.2-.9z",
  key: "M3.5 16a4.5 4.5 0 1 0 9 0a4.5 4.5 0 1 0-9 0M11 13L20 4M16 8l3 3",
  camera: "M3 8h4l2-3h6l2 3h4v11H3zM8.5 13a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0-7 0",
  note: "M9 17V5l11-2v12M4 17.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0M15 15.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0",
  flag: "M5 21V4M5 4h14l-4 4.5 4 4.5H5",
  heart: "M12 20C5 15 3 12 3 8.5A4.5 4.5 0 0 1 12 7a4.5 4.5 0 0 1 9 1.5C21 12 19 15 12 20z",
  umbrella: "M3 13a9 9 0 0 1 18 0zM12 13v5a2.5 2.5 0 0 0 5 0M12 4V2.5",
  anchor: "M9.5 5.5a2.5 2.5 0 1 0 5 0a2.5 2.5 0 1 0-5 0M12 8v13M4 13c0 5 4 8 8 8s8-3 8-8M8 11h8",
} as const satisfies Record<string, string>;
export type ProjectIconName = keyof typeof PROJECT_ICONS;
export const ICON_NAMES = Object.keys(PROJECT_ICONS) as ProjectIconName[];

export const PROJECT_ICONS_KEY = "kb-term-project-icons";
/** More projects than this are not remembered: the ones seen first go, if they are not in the list. */
const KEEP = 200;

export interface IconChoice {
  icon: ProjectIconName;
  /** The operator chose it: kb never takes another one. */
  own?: true;
}
export type KnownIcons = ReadonlyMap<string, IconChoice>;

const pairOf = (project: string, icon: string): string => `${icon} ${hueOf(project)}`;

/** The picture of each project of `projects`. `known` itself when that has them all already. */
export function assignIcons(projects: readonly string[], known: KnownIcons): KnownIcons {
  const out = new Map(known);
  const listed = [...new Set(projects)];
  const pairs = new Set<string>();
  const icons = new Set<string>();
  const take = (project: string, choice: IconChoice): void => {
    out.set(project, choice);
    pairs.add(pairOf(project, choice.icon));
    icons.add(choice.icon);
  };
  const open: string[] = [];
  // What the operator chose stands; then what each has already.
  const had = listed.filter((p) => known.has(p));
  for (const p of [...had.filter((x) => known.get(x)?.own), ...had.filter((x) => !known.get(x)?.own)]) {
    const c = known.get(p) as IconChoice;
    if (c.own || !pairs.has(pairOf(p, c.icon))) take(p, c);
    else open.push(p);
  }
  const elsewhere = new Set([...known.values()].map((c) => c.icon));
  for (const p of [...open, ...listed.filter((x) => !known.has(x))]) {
    // The colour takes the hash's low digits, the picture the next ones: two of one colour differ as a rule.
    const first = Math.floor(fnv1a(p) / PROJECT_HUES) % ICON_NAMES.length;
    const round = ICON_NAMES.map((_, i) => ICON_NAMES[(first + i) % ICON_NAMES.length]);
    const icon =
      round.find((n) => !icons.has(n) && !elsewhere.has(n)) ??
      round.find((n) => !icons.has(n)) ??
      round.find((n) => !pairs.has(pairOf(p, n))) ??
      round[0];
    take(p, { icon });
  }
  const same = out.size === known.size && [...out].every(([p, c]) => known.get(p) === c);
  return same ? known : out;
}

function parse(raw: string | null): Map<string, IconChoice> {
  const out = new Map<string, IconChoice>();
  try {
    const list: unknown = JSON.parse(raw ?? "[]");
    if (!Array.isArray(list)) return out;
    for (const row of list as unknown[]) {
      if (!Array.isArray(row)) continue;
      const [project, icon, own] = row as unknown[];
      if (typeof project !== "string" || !ICON_NAMES.includes(icon as ProjectIconName)) continue;
      out.set(project, own === 1 ? { icon: icon as ProjectIconName, own: true } : { icon: icon as ProjectIconName });
    }
  } catch {
    // unreadable: as if nothing were kept
  }
  return out;
}

function load(): Map<string, IconChoice> | null {
  try {
    return parse(window.localStorage.getItem(PROJECT_ICONS_KEY));
  } catch {
    return null;
  }
}

let known: KnownIcons | null = null;
const readers = new Set<() => void>();
const snapshot = (): KnownIcons => (known ??= load() ?? new Map());

function publish(next: Map<string, IconChoice>, listed: readonly string[]): void {
  for (const [p, c] of next) {
    if (next.size <= KEEP) break;
    if (!c.own && !listed.includes(p)) next.delete(p);
  }
  known = next;
  try {
    window.localStorage.setItem(PROJECT_ICONS_KEY, JSON.stringify([...next].map(([p, c]) => (c.own ? [p, c.icon, 1] : [p, c.icon]))));
  } catch {
    // without storage they last as long as the tab
  }
  for (const r of [...readers]) r();
}

/** Keep what `assignIcons` made of `from`. A project another tab has given a picture meanwhile keeps that one. */
function keep(made: KnownIcons, from: KnownIcons, listed: readonly string[]): void {
  const next = load() ?? new Map(from);
  for (const [p, c] of made) if (from.get(p) !== c && (from.has(p) || !next.has(p))) next.set(p, c);
  publish(next, listed);
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== PROJECT_ICONS_KEY) return;
  known = null;
  for (const r of [...readers]) r();
}
function subscribe(reader: () => void): () => void {
  if (readers.size === 0) window.addEventListener("storage", onStorage);
  readers.add(reader);
  return () => {
    readers.delete(reader);
    if (readers.size === 0) window.removeEventListener("storage", onStorage);
  };
}

/** The operator's own choice for a project. */
export function chooseIcon(project: string, icon: ProjectIconName): void {
  const next = load() ?? new Map(snapshot());
  next.set(project, { icon, own: true });
  publish(next, [project]);
}

/** The pictures of the projects in the list. `projects` keeps its identity while they are the same. */
export function useProjectIcons(projects: readonly string[]): KnownIcons {
  const from = useSyncExternalStore(subscribe, snapshot);
  const made = useMemo(() => assignIcons(projects, from), [projects, from]);
  useEffect(() => {
    if (made !== from) keep(made, from, projects);
  }, [made, from, projects]);
  return made;
}

/** Test seam: read the storage again. */
export function __resetProjectIcons(): void {
  known = null;
}
