// Browser storage keys of the Front Page band, per scope: one kb, or `*` for the fleet band. In a file of their own so
// the page's placeholder (components/LibraryPlaceholders.tsx, in the first chunk) does not pull the band's logic along.
export const visitKey = (scope: string | null) => `kb:frontpage:visit:${scope ?? "*"}`;
export const collapsedKey = (scope: string | null) => `kb:frontpage:collapsed:${scope ?? "*"}`;
