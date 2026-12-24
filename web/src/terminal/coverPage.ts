// The page behind a terminal panel that covers the window by CSS (the maximised overlay, the Conversation
// reader full screen). It stays in the document, so Tab and a screen reader would still walk it. While it
// is covered, everything beside the panel, at every level up to <body>, is `inert`.
//
// A node beside the panel stays live when it is itself one of the surfaces named in ABOVE (a live region, a
// dialog, a menu), known by the role or marker it already carries, or wraps an open modal dialog. A live
// region deeper inside a covered node is silent until the cover ends, because the controls around it must
// not be reached: the needs-you notice (the panel says it meanwhile, `needs/useCoveredNeeds.ts`) and the
// notice of a new build (it waits). A node added to <body> later is a portal and is never touched; one
// added beside the panel at a deeper level follows the same rule as the ones that were there.
//
// Two covers may overlap and end in any order: a node is live again when the last one that holds it ends.
// A node that somebody else made inert is not touched.

const ABOVE = [
  "script",
  "style",
  "dialog",
  "[aria-live]",
  '[role="status"]',
  '[role="alert"]',
  '[role="log"]',
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[role="listbox"]',
  '[role="tooltip"]',
  "[popover]",
  "[data-kb-scrim]",
].join(", ");
/** A backdrop that wraps its dialog. A native modal <dialog> needs no such care: it is not inert with its ancestors. */
const MODAL_INSIDE = '[role="dialog"][aria-modal="true"]';

/** How many covers hold a node. */
const holds = new WeakMap<Element, number>();

const watchers = new Set<() => void>();
const tell = (): void => {
  for (const fn of [...watchers]) fn();
};

/** `fn` runs after every cover that begins or ends. Returns what ends that. */
export function onCover(fn: () => void): () => void {
  watchers.add(fn);
  return () => {
    watchers.delete(fn);
  };
}

/** The part of the panel element that is read; optional, for the callers whose element is injected. */
export interface CoveringPanel {
  readonly parentElement?: Element | null;
  readonly isConnected?: boolean;
}

/** Make the page behind `panel` inert. Returns what undoes exactly that; calling it again does nothing. */
export function coverPage(panel: CoveringPanel): () => void {
  if (!panel.parentElement) return () => {};
  const held = new Set<Element>();
  const path = new Set<unknown>([panel]);
  const hold = (el: Element): void => {
    if (path.has(el) || held.has(el) || el.matches(ABOVE) || el.querySelector(MODAL_INSIDE)) return;
    const n = holds.get(el) ?? 0;
    if (n === 0 && el.hasAttribute("inert")) return;
    holds.set(el, n + 1);
    held.add(el);
    el.setAttribute("inert", "");
  };
  const added = new MutationObserver((records) => {
    // The panel left with its page: what comes now is the next page.
    if (!panel.isConnected) return;
    for (const r of records) for (const node of r.addedNodes) if (node instanceof Element) hold(node);
  });
  for (let parent: Element | null = panel.parentElement; parent; parent = parent.parentElement) {
    for (const el of parent.children) hold(el);
    if (parent === document.body) break;
    path.add(parent);
    added.observe(parent, { childList: true });
  }
  tell();
  return () => {
    added.disconnect();
    for (const el of held) {
      const n = (holds.get(el) ?? 1) - 1;
      if (n > 0) holds.set(el, n);
      else {
        holds.delete(el);
        el.removeAttribute("inert");
      }
    }
    held.clear();
    tell();
  };
}
