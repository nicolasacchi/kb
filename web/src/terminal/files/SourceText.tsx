// A text file as it is: numbers beside the lines, colours once they are known. The whole text is on the page at once,
// so the browser's own search and a selection find all of it; the parts away from the screen are not laid out, and are
// given their colours when they come near. The colours change no size: nothing moves when they arrive.

import { Fragment, memo, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactElement } from "react";
import { languageOf } from "./fileLanguage";
import { useNear } from "./picturePreview";
import type { Paint, Piece } from "./sourceColours";
import "./sourceText.css";

/** So many lines are one part. */
export const PART_LINES = 100;
/** A longer part (a program written into one line) stays in one colour: its pieces would be too many. */
const PART_MAX = 60_000;

interface Part {
  /** The number of its first line. */
  readonly first: number;
  readonly from: number;
  readonly to: number;
  readonly lines: readonly string[];
}

/** The parts of a text whose lines end with "\n". */
export function partsOf(text: string): Part[] {
  const lines = text.split("\n");
  if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
  const parts: Part[] = [];
  let from = 0;
  for (let i = 0; i < lines.length; i += PART_LINES) {
    const some = lines.slice(i, i + PART_LINES);
    const to = Math.min(text.length, some.reduce((n, l) => n + l.length + 1, from));
    parts.push({ first: i + 1, from, to, lines: some });
    from = to;
  }
  return parts;
}

/** `whole`: its last line has an end. */
const Lines = memo(function Lines({ part, whole, paint }: { part: Part; whole: boolean; paint: Paint | null }): ReactElement {
  const box = useRef<HTMLPreElement>(null);
  const coloured = paint !== null && part.to - part.from <= PART_MAX;
  const near = useNear(box, coloured, ".kb-seelayer__body");
  const pieces = useMemo<Piece[][] | null>(() => (coloured && near ? paint(part.from, part.to) : null), [coloured, near, paint, part]);
  return (
    <pre ref={box} className="kb-source__part" style={{ "--kb-source-lines": part.lines.length } as CSSProperties}>
      {part.lines.map((line, i) => (
        <Fragment key={i}>
          <span className="kb-source__line" data-n={part.first + i}>
            {pieces === null ? line : pieces[i]?.map(([text, cls], j) => (cls === "" ? text : <span key={j} className={cls}>{text}</span>))}
          </span>
          {i < part.lines.length - 1 || whole ? "\n" : null}
        </Fragment>
      ))}
    </pre>
  );
});

export function SourceText({ name, text, wrap }: { name: string; text: string; wrap: boolean }): ReactElement {
  const plain = useMemo(() => text.replace(/\r\n?/g, "\n"), [text]);
  const parts = useMemo(() => partsOf(plain), [plain]);
  const [got, setGot] = useState<{ of: string; paint: Paint } | null>(null);
  useEffect(() => {
    const lang = languageOf(name, plain);
    if (lang === null) return;
    let here = true;
    let stop = (): void => undefined;
    import("./sourceColours").then(
      ({ colour }) => {
        if (here) stop = colour(lang, plain, (paint) => setGot({ of: plain, paint }));
      },
      // Without the chunk the text is there all the same, in one colour.
      () => undefined,
    );
    return () => {
      here = false;
      stop();
    };
  }, [name, plain]);
  const paint = got !== null && got.of === plain ? got.paint : null;
  const last = parts[parts.length - 1];
  const digits = String(last.first + last.lines.length - 1).length;
  return (
    <div className="kb-source" data-testid="see-source" data-wrap={wrap ? "" : undefined} style={{ "--kb-source-digits": digits } as CSSProperties}>
      {parts.map((p) => (
        <Lines key={p.first} part={p} whole={p !== last || plain.endsWith("\n")} paint={paint} />
      ))}
    </div>
  );
}
