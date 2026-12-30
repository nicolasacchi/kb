// Change what a query holds without calling it a read: its age, its error and a mark that it is out of date stay,
// so the next real read comes when it would have. (`setQueryData` counts as a successful read.)

import type { QueryClient } from "@tanstack/react-query";

/** `change` returns the data it was given when there is nothing to change. A query without data is left alone. */
export function patchQuery<T>(qc: QueryClient, queryKey: readonly unknown[], change: (was: T) => T): void {
  const query = qc.getQueryCache().find<T>({ queryKey, exact: true });
  const was = query?.state.data;
  if (query === undefined || was === undefined) return;
  const next = change(was);
  if (next !== was) query.setState({ data: next });
}
