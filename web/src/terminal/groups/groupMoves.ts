// What the operator does with the named groups from this page: move a terminal or a session, make a group for it,
// keep one an agent made, rename and close. One home for every surface that offers it. A row changes at once and
// is put back when the daemon refuses (`termEdits.ts`, PLACES).

import type { QueryClient } from "@tanstack/react-query";
import type { GroupPatch } from "../../api/generated/GroupPatch";
import type { GroupChanged } from "../../api/generated/GroupChanged";
import type { GroupTarget } from "../../api/generated/GroupTarget";
import { TermsApiError, type TermRow } from "../../api/terms";
import { toast } from "../../lib/toast";
import { problemDetail } from "../hub/hubActions";
import { TERMS_KEY, placeTermRow, type PlaceFacts } from "../termEdits";
import { followNow } from "./heldPlaces";
import { GROUPS_KEY, GROUP_SESSIONS_KEY, GroupBusyError, addGroup, patchGroup, placeInGroup } from "./groupsApi";

/** A place to go to; null is "by project". */
export type GroupChoice = { id: string; name: string } | null;

/** Why it was refused, in words. */
export function groupRefusal(e: unknown): string {
  if (e instanceof GroupBusyError) return e.message;
  if (e instanceof TermsApiError) return problemDetail(e.message);
  return e instanceof Error ? e.message : String(e);
}

const placeName = (p: GroupChoice): string => (p === null ? "its project" : p.name);

function placed(to: GroupChoice): PlaceFacts {
  if (to === null) return {};
  const at = Math.floor(Date.now() / 1000);
  return { group: to.id, group_name: to.name, group_by: "you", group_at_unix: at };
}

/** The listed terminals a target is: the one named, or those that show the session. */
function termsOf(qc: QueryClient, target: GroupTarget): TermRow[] {
  const rows = qc.getQueryData<TermRow[]>(TERMS_KEY) ?? [];
  if (target.term) return rows.filter((r) => r.id === target.term);
  return rows.filter((r) => r.session_id === target.session || r.ended?.resume.resume_sid === target.session);
}

/** The lists are read again; the event of the change says it too, but may be late or lost. */
export function refreshGroups(qc: QueryClient): void {
  void qc.invalidateQueries({ queryKey: GROUPS_KEY });
  void qc.invalidateQueries({ queryKey: GROUP_SESSIONS_KEY });
  void qc.invalidateQueries({ queryKey: TERMS_KEY });
}

/** Follow what this tab changed: its rows go to their new heading now, not when the list is opened anew. */
function follow(ids: readonly string[], ...groups: readonly (string | null | undefined)[]): void {
  followNow({ terms: ids, groups: groups.filter((g): g is string => !!g) });
}

/** Move without a word. Rejects when the daemon refused it; the row is back by then. */
export async function moveTo(qc: QueryClient, target: GroupTarget, to: GroupChoice): Promise<GroupChanged> {
  const rows = termsOf(qc, target);
  const ids = rows.map((r) => r.id);
  // With a second one in it, a group an agent made gets its heading: the one that was there goes under it too.
  const touched = [to?.id, ...rows.map((r) => r.group)];
  follow(ids, ...touched);
  const send = (): Promise<GroupChanged> => placeInGroup(target, to?.id ?? null);
  try {
    // The change itself is sent once, whatever shows the session.
    const [first] = rows;
    return first === undefined ? await send() : await placeTermRow(qc, first.id, placed(to), send);
  } finally {
    follow(ids, ...touched);
    refreshGroups(qc);
  }
}

/**
 * Put it back where it was. A group that is gone since then (closed, or an agent's own that this move left empty) is
 * made again under its name, and that is said: it is the operator's now.
 */
async function putBack(qc: QueryClient, target: GroupTarget, from: GroupChoice): Promise<void> {
  try {
    await moveTo(qc, target, from);
  } catch (e) {
    const gone = from !== null && e instanceof TermsApiError && (e.status === 404 || e.status === 409);
    if (!gone) throw e;
    await makeAndMove(qc, target, from.name);
    toast.info(`The group ${from.name} was gone, so it was made again.`);
  }
}

/** Move and say so, with Undo. A refusal is said too: nothing to catch. */
export async function moveAndTell(qc: QueryClient, target: GroupTarget, from: GroupChoice, to: GroupChoice): Promise<void> {
  try {
    await moveTo(qc, target, to);
  } catch (e) {
    toast.err(`Not moved: ${groupRefusal(e)}`);
    return;
  }
  tellMoved(qc, target, from, to);
}

/** After a move: where it is now, and the way back. */
export function tellMoved(qc: QueryClient, target: GroupTarget, from: GroupChoice, to: GroupChoice): void {
  if (from?.id === to?.id) {
    toast.ok(`It stays in ${placeName(to)}.`);
    return;
  }
  toast.ok(`Moved to ${placeName(to)}.`, {
    label: "Undo",
    onClick: () => {
      putBack(qc, target, from).catch((e: unknown) => toast.err(`Not undone: ${groupRefusal(e)}`));
    },
  });
}

/** Make a group with it inside, or use the open one of that name. Rejects when refused: the name is still on screen. */
export async function makeAndMove(qc: QueryClient, target: GroupTarget, name: string): Promise<GroupChoice> {
  const rows = termsOf(qc, target);
  const ids = rows.map((r) => r.id);
  const { group } = await addGroup({ name, place: target });
  follow(ids, group?.id, ...rows.map((r) => r.group));
  refreshGroups(qc);
  return group === undefined ? null : { id: group.id, name: group.name };
}

/** Keep, rename, close or open again. Rejects when refused. */
export async function changeGroup(qc: QueryClient, id: string, patch: GroupPatch): Promise<GroupChanged> {
  const answer = await patchGroup(id, patch);
  follow([], id);
  refreshGroups(qc);
  return answer;
}

/** A terminal was started in a group: it stands there at once, or the operator hears that it does not. */
export function afterStart(id: string, group: string | undefined, answer: { group_not_saved?: true }): void {
  if (group !== undefined) followNow({ terms: [id], groups: [group] });
  if (answer.group_not_saved) toast.info("The terminal started, but its group was not saved. It is listed under its project.");
}

/**
 * The row of a terminal goes to another heading, which makes it anew: its menu's button gets the focus it had. Only
 * when nothing else took the focus.
 */
export function focusRowMenu(termId: string): void {
  let tries = 0;
  const look = (): void => {
    const at = document.activeElement;
    if (at !== null && at !== document.body) return;
    const rows = document.querySelectorAll<HTMLElement>('[data-testid="hub-actions"]');
    const row = [...rows].find((r) => r.dataset.term === termId);
    row?.querySelector<HTMLElement>('[data-testid="hub-actions-menu"]')?.focus({ preventScroll: true });
    if (row === undefined && tries < 5) {
      tries += 1;
      setTimeout(look, 50);
    }
  };
  setTimeout(look, 50);
}
