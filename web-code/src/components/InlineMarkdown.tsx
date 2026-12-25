import { useMemo } from "react";
import { parseInline } from "../lib/markdownLite";

/// One line of prose with `**bold**` and `` `code` `` drawn instead of shown
/// as marks. Phrasing content only, so it may stand inside a link or a `<p>`
/// (`SafeMarkdown` renders blocks and may not).
export default function InlineMarkdown({ text }: { text: string }) {
  const runs = useMemo(() => parseInline(text), [text]);
  return (
    <>
      {runs.map((r, i) => {
        if (r.kind === "bold") return <strong key={i}>{r.text}</strong>;
        if (r.kind === "code") return <code key={i}>{r.text}</code>;
        return <span key={i}>{r.text}</span>;
      })}
    </>
  );
}
