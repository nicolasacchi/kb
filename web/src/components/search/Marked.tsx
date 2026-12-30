import type { ReactNode } from "react";
import { searchWords } from "../../lib/searchParts";

/** `text` with the words of the question marked, upper and lower case alike. Text nodes only. */
export default function Marked({ text, query }: { text: string; query: string }): ReactNode {
  const words = searchWords(query);
  if (words.length === 0) return text;
  const re = new RegExp(`(${words.map((t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("|")})`, "gi");
  const lower = new Set(words.map((t) => t.toLowerCase()));
  return text.split(re).map((part, i) =>
    lower.has(part.toLowerCase()) ? (
      <mark key={i} className="kb-hl">
        {part}
      </mark>
    ) : (
      part
    ),
  );
}
