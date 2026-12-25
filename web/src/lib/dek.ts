// The line under a title. A summary is taken from the start of the text, so it often opens with the title again, and in
// a Markdown source it still carries the `**` of the text: both are taken off, so the line only says what is new.

const EDGE = /^[\s.:;,·|–—-]+/;

export function dekOf(title: string | null | undefined, summary: string | null | undefined): string | null {
  let rest = (summary ?? "").replace(/\*\*(\S(?:.*?\S)?)\*\*/g, "$1").trim();
  const head = (title ?? "").trim().toLowerCase();
  if (head !== "" && rest.toLowerCase().startsWith(head)) {
    const after = rest.slice(head.length);
    // "Plan" does not open "Planning the year".
    if (after === "" || !/^[\p{L}\p{N}]/u.test(after)) rest = after.replace(EDGE, "");
  }
  return rest === "" ? null : rest;
}
