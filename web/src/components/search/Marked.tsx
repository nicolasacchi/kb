import type { ReactNode } from "react";
import { marksIn } from "../../lib/markWords";

/** `text` with the words of the question marked, by the rules of the search (lib/markWords.ts). Text nodes only. */
export default function Marked({ text, query }: { text: string; query: string }): ReactNode {
  const out: ReactNode[] = [];
  let at = 0;
  for (const [from, to] of marksIn(text, query).marks) {
    if (from < at) continue;
    out.push(
      text.slice(at, from),
      <mark key={from} className="kb-hl">
        {text.slice(from, to)}
      </mark>,
    );
    at = to;
  }
  out.push(text.slice(at));
  return out;
}
