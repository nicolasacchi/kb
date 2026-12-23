// The option the program marks on the screen of the terminal that is open here: what Enter would take. Read
// off the terminal's own buffer, so it follows the screen as the operator sees it and asks nobody.

import { useEffect, useState } from "react";
import { markedOption, promptLines } from "../answer/answerModel";
import { screenTail } from "../peek/screenTail";

/** The slice of the xterm Terminal that is read (a fake in the tests). */
export interface ScreenTerm {
  readonly rows: number;
  readonly buffer: {
    readonly active: {
      readonly baseY: number;
      getLine(y: number): { translateToString(trimRight?: boolean): string } | undefined;
    };
  };
  onWriteParsed?(cb: () => void): { dispose(): void };
}

/** The live screen as text: the rows at the end of the buffer, wherever the reader has scrolled to. */
function screenText(term: ScreenTerm): string {
  const { active } = term.buffer;
  const rows: string[] = [];
  for (let y = active.baseY; y < active.baseY + term.rows; y += 1) rows.push(active.getLine(y)?.translateToString(true) ?? "");
  return rows.join("\n");
}

/** Null while `on` is false, before there is a terminal, and when not exactly one option is marked. */
export function useMarkedOption(term: ScreenTerm | null, on: boolean): string | null {
  const [marked, setMarked] = useState<string | null>(null);
  useEffect(() => {
    if (term === null || !on) {
      setMarked(null);
      return;
    }
    const read = (): void => setMarked(markedOption(promptLines(screenTail(screenText(term)))));
    read();
    const sub = term.onWriteParsed?.(read);
    return () => sub?.dispose();
  }, [term, on]);
  return marked;
}
