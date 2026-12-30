/**
 * The three "the network may be back" triggers that skip a pending reconnect
 * backoff: `online`, a bfcache `pageshow`, and the tab turning visible.
 * What the page learns from its own traffic (the event stream is back, a request
 * got through) is `backAgain.ts`.
 * Pure DOM-event binding (no xterm import) so it is unit-testable.
 */
export interface KickWindow {
  addEventListener(type: "online" | "pageshow", fn: () => void): void;
  removeEventListener(type: "online" | "pageshow", fn: () => void): void;
}
export interface KickDocument {
  readonly visibilityState: string;
  addEventListener(type: "visibilitychange", fn: () => void): void;
  removeEventListener(type: "visibilitychange", fn: () => void): void;
}

/** Bind the triggers; the returned disposer removes every listener. */
export function bindNetworkKicks(
  win: KickWindow,
  doc: KickDocument,
  kick: () => void,
  /** Optional: told on every visibility change BEFORE the kick (FUTERMLIVE hidden release). */
  onHidden?: (hidden: boolean) => void,
): () => void {
  const onVisible = (): void => {
    const visible = doc.visibilityState === "visible";
    onHidden?.(!visible);
    if (visible) kick();
  };
  win.addEventListener("online", kick);
  win.addEventListener("pageshow", kick);
  doc.addEventListener("visibilitychange", onVisible);
  return () => {
    win.removeEventListener("online", kick);
    win.removeEventListener("pageshow", kick);
    doc.removeEventListener("visibilitychange", onVisible);
  };
}
