// OSC 8 links: a label on the screen, and an address that only the terminal knows. xterm finds them for a mouse
// (`linkHandler`); a finger is the phone scroller's, which asks here what lies under it.
//
// xterm has no public way to the address of a cell. This reads two of its own fields, checked against the real
// xterm in labelledLinks.dom.test.ts: a version that moves them fails there, and until then finds no link.

interface OscLinks {
  _core?: { _oscLinkService?: { getLinkData?(id: number): { uri?: string } | undefined } };
}
interface LinkedCell {
  extended?: { urlId?: number };
}
interface CellRows {
  readonly buffer: { readonly active: { getLine?(y: number): unknown } };
}

/** The http(s) address of the labelled link under a cell (1-based column, 0-based buffer line), else null. */
export function labelledLinkAt(term: CellRows, x: number, y0: number): string | null {
  const line = term.buffer.active.getLine?.(y0) as { getCell?(x: number): unknown } | undefined;
  const id = (line?.getCell?.(x - 1) as LinkedCell | undefined)?.extended?.urlId;
  if (!id) return null;
  const uri = (term as unknown as OscLinks)._core?._oscLinkService?.getLinkData?.(id)?.uri;
  return uri !== undefined && /^https?:\/\//i.test(uri) ? uri : null;
}
