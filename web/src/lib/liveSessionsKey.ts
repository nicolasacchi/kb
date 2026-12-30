// The query key of the live session rows (`hooks/useLiveSessions.ts`). On its own so that a reader of the cache
// needs nothing of the hook.

export const LIVE_SESSIONS_KEY = ["sessions", "live"] as const;
