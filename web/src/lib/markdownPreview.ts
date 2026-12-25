// A Markdown body as the plain text of a short preview: the words without the
// marks. For places that cannot render Markdown, such as a row that is itself
// a link (a link inside a link is not valid HTML).

// Code first: what stands between backticks is taken as it is.
const INLINE =
  /`([^`\n]+)`|!?\[([^\]\n]*)\]\([^)\n]*\)|\*\*(?=\S)([^\n]*?\S)\*\*|(?<![\w*])([*_])(?=\S)([^\n*_]*?\S)\4(?![\w*])/g;

function inline(text: string): string {
  return text.replace(
    INLINE,
    (_all, code?: string, link?: string, bold?: string, _mark?: string, em?: string) =>
      code ?? inline(link ?? bold ?? em ?? ""),
  );
}

export function markdownPreview(md: string): string {
  const blocks = md
    .replace(/^\s*```.*$/gm, "")
    .replace(/^ {0,3}#{1,6}\s+/gm, "")
    .replace(/^ {0,3}>\s?/gm, "")
    .replace(/^(\s*)[-*+]\s+/gm, "$1\u2022 ")
    .replace(/\n{3,}/g, "\n\n");
  return inline(blocks).trim();
}
