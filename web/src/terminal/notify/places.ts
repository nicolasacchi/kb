// WINDOWS: what belongs to which terminal, as the page's last pass over the rows said it: for whoever has only the id
// of a terminal and must know whose window it is (a notice about a pause, a push message that was tapped).

/** What a notice is about: one terminal. */
export interface NoticeAbout {
  readonly term: string;
  readonly project: string;
  /** The id of the open named group it is in. */
  readonly group: string | null;
}

let places: ReadonlyMap<string, NoticeAbout> = new Map();

export function notePlaces(rows: readonly { term: { id: string }; project: string; group: string | null }[]): void {
  places = new Map(rows.map((r) => [r.term.id, { term: r.term.id, project: r.project, group: r.group }]));
}

/** Null: this page does not know the terminal (yet). */
export const knownPlace = (term: string): NoticeAbout | null => places.get(term) ?? null;

/** For a notice that is raised all the same. */
export const aboutOf = (term: string): NoticeAbout => knownPlace(term) ?? { term, project: "", group: null };
