// Unsent text that survives closing its field, a refetch and a reload of the tab. Held in sessionStorage, so
// it stays in this tab and is gone with it. Storage that is full or blocked only costs the survival.
import { useCallback, useState } from "react";

const PREFIX = "kbc.kept:";

export function readKept(key: string): string {
  try {
    return sessionStorage.getItem(PREFIX + key) ?? "";
  } catch {
    return "";
  }
}

export function writeKept(key: string, text: string): void {
  try {
    if (text === "") sessionStorage.removeItem(PREFIX + key);
    else sessionStorage.setItem(PREFIX + key, text);
  } catch {
    // The text is still in the field; only a reload would lose it.
  }
}

/// `useState("")` for a field whose text must outlive it. Setting `""` (after a send) forgets the text. The
/// key is read once, so a component that can change subject must be remounted with it.
export function useKeptText(key: string): [string, (next: string) => void] {
  const [text, setText] = useState(() => readKept(key));
  const set = useCallback(
    (next: string) => {
      setText(next);
      writeKept(key, next);
    },
    [key],
  );
  return [text, set];
}
