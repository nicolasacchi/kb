import { useCallback, useEffect, useState } from "react";

// Which of the reader panel's own tabs is open (Comments and Versions are the
// route's, detail.tsx). One localStorage key per surface, like
// useInspectorCollapsed: opening any document goes back to the tab chosen last.
//
// State key: `kb:inspector-tab.<surface>`. Same-tab instances sync via a
// CustomEvent; cross-tab via the `storage` event.
//
// About is kept as "all", its name since it was a stack of every section.
export type InspectorTab = "all" | "links" | "folder" | "sessions";

const DEFAULT_TAB: InspectorTab = "all";

/** What may be stored, and the tab it opens: "meta" and "story" are part of About and Sessions now. */
const STORED: Record<string, InspectorTab> = {
  all: "all",
  meta: "all",
  links: "links",
  folder: "folder",
  sessions: "sessions",
  story: "sessions",
};

function read(key: string): InspectorTab {
  if (typeof localStorage === "undefined") return DEFAULT_TAB;
  try {
    const v = localStorage.getItem(`kb:inspector-tab.${key}`);
    return v !== null && Object.hasOwn(STORED, v) ? STORED[v]! : DEFAULT_TAB;
  } catch {
    return DEFAULT_TAB;
  }
}

function write(key: string, value: InspectorTab) {
  try {
    localStorage.setItem(`kb:inspector-tab.${key}`, value);
    window.dispatchEvent(new CustomEvent(`kb:inspector-tab.${key}`));
  } catch {
    // localStorage denied — state still updates this session; a reload loses it.
  }
}

export function useInspectorTab(surface: string): {
  tab: InspectorTab;
  setTab: (next: InspectorTab) => void;
} {
  const [tab, setLocal] = useState<InspectorTab>(() => read(surface));

  useEffect(() => {
    const evt = `kb:inspector-tab.${surface}`;
    const onChange = () => setLocal(read(surface));
    window.addEventListener("storage", onChange);
    window.addEventListener(evt, onChange);
    return () => {
      window.removeEventListener("storage", onChange);
      window.removeEventListener(evt, onChange);
    };
  }, [surface]);

  const setTab = useCallback(
    (next: InspectorTab) => {
      setLocal(next);
      write(surface, next);
    },
    [surface],
  );

  return { tab, setTab };
}
