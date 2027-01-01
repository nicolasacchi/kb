// HUBSWITCH — the close control of a row this tab holds: it DISCONNECTS (this tab lets
// go of the terminal; the terminal keeps running) and never ends anything.
//
// Closing the terminal on screen leads to the open one looked at last (in a window of one project or group: of its
// own ones), else to the hub. The closed page's history entry is replaced, so Back does not open
// again what was just closed. One of two terminals on the page goes alone: the
// other one stays where it is and has the page to itself. After a close the button is gone and its row stays: keyboard
// focus goes to that row, never to the page body.

import { useCallback, useLayoutEffect, useRef, type RefObject } from "react";
import { useLocation, useNavigate, type NavigateFunction } from "react-router-dom";
import { closeOpenTerminal, lastShownOther } from "../enginePool";
import { staysOpen } from "../split/splitPage";
import { buildHubUrl, fromHubState, hubDepth } from "./termHub";

/**
 * Disconnect the terminal on screen and leave its page. Answers the terminal that opens instead, or null for the hub.
 * `inside`: whether a terminal belongs to this window; without it every one does.
 */
export function disconnectShown(id: string, navigate: NavigateFunction, state: unknown, inside?: (id: string) => boolean): string | null {
  const next = staysOpen(id) ?? lastShownOther(id, inside);
  closeOpenTerminal(id);
  const depth = hubDepth(state);
  if (next !== null) {
    void navigate(buildHubUrl({ id: next }), { replace: true, state: depth > 0 ? fromHubState(depth) : null });
  } else if (depth > 0) {
    void navigate(-depth);
  } else {
    void navigate(buildHubUrl({}), { replace: true });
  }
  return next;
}

/** Where focus goes when `id` leaves the open rows of the phone's sheet: the one after it, else the one before it. */
export function rowBeside(ids: readonly string[], id: string): string | null {
  const i = ids.indexOf(id);
  return i === -1 ? null : (ids[i + 1] ?? ids[i - 1] ?? null);
}

/**
 * The list's `onDisconnect`, with a stable identity (the rows are memoised). `ref` is the list, `drawn`
 * changes with what it draws, `inside` says which terminals belong to this window.
 */
export function useDisconnect(
  ref: RefObject<HTMLElement | null>,
  currentId: string | null,
  drawn: unknown,
  inside?: (id: string) => boolean,
): (id: string) => void {
  const navigate = useNavigate();
  const { state } = useLocation();
  const latest = useRef({ currentId, state: state as unknown, navigate, inside });
  latest.current = { currentId, state: state as unknown, navigate, inside };
  const focusTo = useRef<string | null>(null);

  useLayoutEffect(() => {
    const id = focusTo.current;
    if (id === null) return;
    focusTo.current = null;
    const rows = [...(ref.current?.querySelectorAll<HTMLElement>("[data-switch-row]") ?? [])].filter(
      (el) => el.closest("[data-folded]") === null,
    );
    const row =
      rows.find((el) => el.dataset.term === id) ??
      rows.find((el) => el.getAttribute("aria-current") === "page") ??
      rows[0];
    row?.focus();
  }, [ref, drawn]);

  return useCallback(
    (id: string): void => {
      const l = latest.current;
      const hadFocus = ref.current?.contains(document.activeElement) === true;
      let to: string | null;
      if (id === l.currentId || staysOpen(id) !== null) {
        to = disconnectShown(id, l.navigate, l.state, l.inside);
      } else {
        to = id;
        closeOpenTerminal(id);
      }
      if (hadFocus) focusTo.current = to;
    },
    [ref],
  );
}
