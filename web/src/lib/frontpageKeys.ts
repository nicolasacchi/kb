// Browser storage key of the reader's visits, per scope: one kb, or `*` for the Front page over every corpus.
export const visitKey = (scope: string | null) => `kb:frontpage:visit:${scope ?? "*"}`;
