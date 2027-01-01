// Moving a terminal in its list, or a whole project or group among them. The rows show it at once and are put back when the daemon refuses. A list that was
// read before the daemon had the move cannot take it back: until then the rows keep the order they are shown in.

import type { QueryClient } from "@tanstack/react-query";
import type { TermOrderBlockMove } from "../../api/generated/TermOrderBlockMove";
import type { TermOrderMove } from "../../api/generated/TermOrderMove";
import type { TermRow } from "../../api/terms";
import type { HubRow } from "../hub/termHub";
import { TERMS_KEY, editsOf } from "../termEdits";
import { afterBlockMove } from "./blockOrder";
import { postAutomatic, postByName, postMove } from "./orderApi";
import { afterMove, blockOf, isFixed } from "./ownOrder";

interface Moving {
  /** Moves the daemon has not answered yet. They go out one after another. */
  pending: number;
  tail: Promise<unknown>;
  /** How many list reads had started when the last of them was answered. */
  done: number;
}

const stores = new WeakMap<QueryClient, Moving>();

function movingOf(client: QueryClient): Moving {
  let m = stores.get(client);
  if (m === undefined) {
    m = { pending: 0, tail: Promise.resolve(), done: 0 };
    stores.set(client, m);
  }
  return m;
}

/** The row with the order another one says. */
function withOrder(row: TermRow, said: Pick<TermRow, "order_at" | "order_fixed" | "order_block">): TermRow {
  if (row.order_at === said.order_at && row.order_fixed === said.order_fixed && row.order_block === said.order_block) return row;
  const next: TermRow = { ...row };
  delete next.order_at;
  delete next.order_fixed;
  delete next.order_block;
  if (said.order_at !== undefined) next.order_at = said.order_at;
  if (said.order_fixed !== undefined) next.order_fixed = said.order_fixed;
  if (said.order_block !== undefined) next.order_block = said.order_block;
  return next;
}

/** Change the cached rows in place; the query keeps its status, its age and any read under way. */
function patchRows(client: QueryClient, change: (rows: TermRow[]) => TermRow[]): void {
  const query = client.getQueryCache().find<TermRow[]>({ queryKey: TERMS_KEY });
  const rows = query?.state.data;
  if (query !== undefined && rows !== undefined) query.setState({ data: change(rows) });
}

/** The rows of list read number `read`, in the order this tab has just made. */
export function holdOrder(client: QueryClient, rows: TermRow[], read: number): TermRow[] {
  const m = stores.get(client);
  if (m === undefined || (m.pending === 0 && read > m.done)) return rows;
  const shown = new Map(client.getQueryData<TermRow[]>(TERMS_KEY)?.map((r) => [r.id, r]));
  return rows.map((r) => withOrder(r, shown.get(r.id) ?? r));
}

/** Rejects when the daemon did not take it; the rows are back by then. */
export const sendMove = (client: QueryClient, ask: TermOrderMove): Promise<void> => sendAsk(client, ask, (rows) => afterMove(rows, ask));

/** The same for a whole project or group. */
export const sendBlockMove = (client: QueryClient, ask: TermOrderBlockMove): Promise<void> => sendAsk(client, ask, (rows) => afterBlockMove(rows, ask));

async function sendAsk(client: QueryClient, ask: TermOrderMove | TermOrderBlockMove, after: (rows: TermRow[]) => TermRow[]): Promise<void> {
  const m = movingOf(client);
  const before = new Map(client.getQueryData<TermRow[]>(TERMS_KEY)?.map((r) => [r.id, r]));
  patchRows(client, after);
  m.pending += 1;
  const sent = m.tail.then(() => postMove(ask));
  m.tail = sent.catch(() => undefined);
  try {
    await sent;
  } catch (e) {
    // With another move under way the next list says where everything is.
    if (m.pending === 1) patchRows(client, (rows) => rows.map((r) => withOrder(r, before.get(r.id) ?? r)));
    throw e;
  } finally {
    m.pending -= 1;
    m.done = editsOf(client).reads;
    if (m.pending === 0) void client.invalidateQueries({ queryKey: TERMS_KEY });
  }
}

/** The blocks of these rows order themselves again. */
export async function orderAgain(client: QueryClient, rows: readonly HubRow[]): Promise<void> {
  const blocks = new Set(rows.filter(isFixed).flatMap((r) => blockOf(r) ?? []));
  if (blocks.size === 0) return;
  try {
    await postAutomatic([...blocks]);
  } finally {
    await client.invalidateQueries({ queryKey: TERMS_KEY });
  }
}

/** The projects and groups stand by name again. */
export async function blocksByName(client: QueryClient): Promise<void> {
  try {
    await postByName();
  } finally {
    await client.invalidateQueries({ queryKey: TERMS_KEY });
  }
}
