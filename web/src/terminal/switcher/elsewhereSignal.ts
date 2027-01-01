// WINDOWS: nobody in this window needs the operator, somebody elsewhere does. Then the list of terminals opens at
// those, and nothing else changes. Alt+N, `n` and `N` ask for it; the list that is on the page answers.

const OPEN = "kb:terminals.elsewhere";

export const openElsewhere = (): void => void window.dispatchEvent(new CustomEvent(OPEN));

export function onOpenElsewhere(open: () => void): () => void {
  window.addEventListener(OPEN, open);
  return () => window.removeEventListener(OPEN, open);
}
