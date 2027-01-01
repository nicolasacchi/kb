// HUBSWITCH - the switcher's one data pipeline: the hub list's client join over
// the `["terms"]` rows and the live-status rows, in HUBCORE order. Fetches
// nothing itself beyond those two shared hooks. Prefs are live (a rename or a
// pin shows at once), and every automatic name a row carries is remembered in
// this browser so an ended or unbound row keeps the name it had.
//
// The join is shared: the frame's key scope, the switcher, the rail, the peek
// host and the header all call this hook and all read the same three inputs, so
// one module-level entry answers every caller and the join runs once per data
// change, not once per caller per render.

import { useEffect } from "react";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { noteTerms } from "../openAs";
import { holdPlaces, useHeldPlaces } from "../groups/heldPlaces";
import { useTerms } from "../useTerms";
import type { AutoNameEntry } from "./autoName";
import { noteProjects } from "./scope";
import { joinHub, orderHub, type HubPrefs, type HubRow } from "./termHub";
import { rememberNames } from "./termPrefs";
import { useTermPrefs } from "./useTermPrefs";

interface Joined {
  terms: readonly TermRow[];
  live: readonly LiveStatusRow[];
  prefs: HubPrefs;
  /** `useHeldPlaces()`: where the rows are drawn may differ though the rows are the same. */
  places: number;
  rows: HubRow[];
}

let last: Joined | null = null;
// `useTermPrefs()` reads storage into one object PER CALLER, so two callers hold
// equal prefs under different identities. The objects found equal to
// `last.prefs` are kept here: each caller pays one comparison per prefs change.
let alike = new WeakSet<HubPrefs>();
// The daemon answers (term list, live rows) whose names were last written to
// storage. Names are written only when THIS tab's answers moved: a re-join
// caused by prefs alone (a rename, another tab's write) never writes. A native
// or derived name comes from this tab's own live-status cache, so two tabs
// whose caches disagree would otherwise answer each other's write forever.
let remembered: { terms: readonly TermRow[]; live: readonly LiveStatusRow[] } | null = null;

/** Same array, or two empty ones (a list still loading answers a fresh `[]` each render). */
function sameList(a: readonly unknown[], b: readonly unknown[]): boolean {
  return a === b || (a.length === 0 && b.length === 0);
}

function sameName(a: AutoNameEntry | undefined, b: AutoNameEntry | undefined): boolean {
  return (
    a === b ||
    (a !== undefined &&
      b !== undefined &&
      a.name === b.name &&
      a.source === b.source &&
      a.sid === b.sid &&
      a.osc === b.osc &&
      a.oscSid === b.oscSid &&
      a.at === b.at)
  );
}

function sameRecord<V>(a: Readonly<Record<string, V>>, b: Readonly<Record<string, V>>, same: (x: V | undefined, y: V | undefined) => boolean): boolean {
  for (const k in a) if (!same(a[k], b[k])) return false;
  for (const k in b) if (!(k in a)) return false;
  return true;
}

const NO_NAMES: Readonly<Record<string, AutoNameEntry>> = {};

function samePrefs(a: HubPrefs, b: HubPrefs): boolean {
  if (a.pins.size !== b.pins.size) return false;
  for (const id of a.pins) if (!b.pins.has(id)) return false;
  return sameRecord(a.labels, b.labels, Object.is) && sameRecord(a.names ?? NO_NAMES, b.names ?? NO_NAMES, sameName);
}

/**
 * The joined, ordered rows for these inputs. One entry is held: asked again
 * with the same term list, the same live rows and equal prefs, it answers the
 * same array (so the callers' own memos and effects hold too).
 */
function switchRows(terms: readonly TermRow[], live: readonly LiveStatusRow[], prefs: HubPrefs, places: number): HubRow[] {
  const held = last;
  let prefsHeld = false;
  if (held !== null) {
    prefsHeld = prefs === held.prefs || alike.has(prefs);
    if (!prefsHeld && samePrefs(prefs, held.prefs)) {
      alike.add(prefs);
      prefsHeld = true;
    }
    if (prefsHeld && places === held.places && sameList(terms, held.terms) && sameList(live, held.live)) return held.rows;
  }
  if (!prefsHeld) alike = new WeakSet();
  const rows = holdPlaces(orderHub(joinHub(terms, live, prefs)).rows);
  noteProjects(rows);
  last = { terms, live, prefs: held !== null && prefsHeld ? held.prefs : prefs, places, rows };
  return rows;
}

export function useSwitchRows(): HubRow[] {
  const { terms } = useTerms();
  const live = useLiveSessions();
  const prefs = useTermPrefs();
  const places = useHeldPlaces();
  const liveRows = live.rows;
  const rows = switchRows(terms, liveRows, prefs, places);
  useEffect(() => {
    // Every caller's effect sees the same answers: the first one writes, the rest return here.
    if (remembered !== null && sameList(terms, remembered.terms) && sameList(liveRows, remembered.live)) return;
    remembered = { terms, live: liveRows };
    noteTerms(terms);
    // Writes storage only when a name changed, so the prefs event it raises settles in one pass.
    rememberNames(
      rows.map((r) => ({ id: r.term.id, title: r.title, source: r.titleSource, sid: r.term.session_id ?? null })),
    );
  }, [terms, liveRows, rows]);
  return rows;
}
