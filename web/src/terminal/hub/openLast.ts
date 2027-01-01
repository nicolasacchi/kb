// WINDOWS: router state for a way to the Terminals page that means "where I was": the page of a window of one project
// or group opens its last terminal then (`useOpenLast.ts`). Used once: it is taken off the entry when it is read,
// since a browser keeps it over a reload.

export const OPEN_LAST = { openLast: true } as const;

export const asksLast = (state: unknown): boolean =>
  typeof state === "object" && state !== null && (state as { openLast?: unknown }).openLast === true;
