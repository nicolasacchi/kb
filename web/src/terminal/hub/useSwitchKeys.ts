// HUBSWITCH — the `terminals` doc-only key scope's dispatcher: `[` / `]` step
// to the previous / next live terminal, `n` / `N` to the next / previous one
// that needs you. ONE document keydown listener, mounted only by HubSwitcher.
// Keys belong to the pane while it has focus: any event from an editable
// field, the xterm viewport or a dialog is ignored, as is any modifier chord,
// key repeat and IME composition. preventDefault only when it navigates.
// With two terminals on the page the one that opens takes the active pane's place;
// `[` and `]` skip the other one, and `n` / `N` go to it when it needs you.
// In a window of one project or group `rows` are its own; when none of them needs you, `n` and `N` ask `elsewhere`.
// With "Single-key shortcuts" off, `lib/singleKeys.ts` stops these keys below
// `document`, so this listener must stay there (bubble phase), not in capture.

import { useEffect, useRef } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { prepareTerminal } from "../enginePool";
import { dropFocusIntent } from "../focusIntent";
import { otherPane } from "../split/splitModel";
import { openTerminal, splitPage } from "../split/splitPage";
import { switchNavOptions, type HubRow } from "./termHub";
import { stepTerm } from "./switchModel";

const IGNORED_TARGET =
  'input, textarea, select, [contenteditable=""], [contenteditable="true"], [contenteditable="plaintext-only"], .xterm, [role="dialog"], [aria-modal="true"]';

function ignoredTarget(t: EventTarget | null): boolean {
  const el = t as (Element & { isContentEditable?: boolean }) | null;
  if (!el || typeof el.closest !== "function") return false;
  return el.isContentEditable === true || el.closest(IGNORED_TARGET) !== null;
}

type Plan = { dir: 1 | -1; mode: "live" | "needs" };

function planFor(key: string): Plan | null {
  switch (key) {
    case "]":
      return { dir: 1, mode: "live" };
    case "[":
      return { dir: -1, mode: "live" };
    case "n":
      return { dir: 1, mode: "needs" };
    case "N":
      return { dir: -1, mode: "needs" };
    default:
      return null;
  }
}

/** `elsewhere`: show who waits outside this window; false when nobody does. */
export function useSwitchKeys(rows: readonly HubRow[], currentId: string | null, elsewhere: () => boolean = () => false): void {
  const navigate = useNavigate();
  const loc = useLocation();
  const latest = useRef({ rows, currentId, elsewhere, state: loc.state as unknown });
  latest.current = { rows, currentId, elsewhere, state: loc.state as unknown };
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.defaultPrevented || e.repeat || e.isComposing) return;
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      const plan = planFor(e.key);
      if (plan === null) return;
      if (ignoredTarget(e.target)) return;
      const { rows: r, currentId: cur } = latest.current;
      const page = splitPage();
      const other = page === null || plan.mode === "needs" ? null : otherPane(page.ids, page.active);
      const next = stepTerm(other === null ? r : r.filter((x) => x.term.id !== other), cur, plan.dir, plan.mode);
      if (next === null || next === cur) {
        if (plan.mode === "needs" && latest.current.elsewhere()) e.preventDefault();
        return;
      }
      e.preventDefault();
      // The focus stays where these keys work, so the operator can go on switching.
      dropFocusIntent();
      prepareTerminal(next);
      openTerminal(navigate, next, switchNavOptions(latest.current.state));
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [navigate]);
}
