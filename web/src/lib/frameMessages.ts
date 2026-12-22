// Checks on messages an artifact frame posts to the reader. The listeners
// already check WHO sent a message (exact artifact origin, own frame). The
// sender is still an untrusted document, so WHAT it sent is checked too: a
// field React renders or a link is built from must have the type it claims
// (an object as a React child throws and takes the reader down).

import type { Anchor } from "../api/client";

/// Longest string taken from an annotator message. The daemon caps no anchor
/// field; the annotator cuts a snippet at 200 characters, and only a heading
/// path or a CSS path can grow with the document. A longer value is refused,
/// not cut: a shortened anchor would point somewhere else.
export const MAX_FIELD_CHARS = 8_192;

export function isShortString(v: unknown): v is string {
  return typeof v === "string" && v.length <= MAX_FIELD_CHARS;
}

/// A comment anchor from the annotator in exactly the shapes the comment
/// routes deserialize (`kb_core::review::Anchor`), or null. Only the known
/// fields are copied, so nothing else the frame sent travels further.
export function parseAnchor(v: unknown): Anchor | null {
  if (!v || typeof v !== "object") return null;
  const a = v as Record<string, unknown>;
  switch (a.kind) {
    case "file":
      return { kind: "file" };
    case "chapter":
      return isShortString(a.path) ? { kind: "chapter", path: a.path } : null;
    case "section": {
      const { id, tag, snippet } = a;
      if (!isShortString(id)) return null;
      if (tag !== undefined && tag !== null && !isShortString(tag)) return null;
      if (snippet !== undefined && snippet !== null && !isShortString(snippet))
        return null;
      return { kind: "section", id, tag, snippet };
    }
    case "selection": {
      const { css_path, offset, snippet } = a;
      if (!isShortString(css_path) || !isShortString(snippet)) return null;
      // A u32 on the wire.
      if (typeof offset !== "number" || !Number.isInteger(offset)) return null;
      if (offset < 0 || offset > 0xffff_ffff) return null;
      return { kind: "selection", css_path, offset, snippet };
    }
    default:
      return null;
  }
}

/// A selection's box in the frame's own viewport, or null unless every edge is
/// a finite number (the floater is positioned from them).
export function parseSelectionRect(
  v: unknown,
): { top: number; left: number; bottom: number } | null {
  if (!v || typeof v !== "object") return null;
  const { top, left, bottom } = v as Record<string, unknown>;
  if (typeof top !== "number" || !Number.isFinite(top)) return null;
  if (typeof left !== "number" || !Number.isFinite(left)) return null;
  if (typeof bottom !== "number" || !Number.isFinite(bottom)) return null;
  return { top, left, bottom };
}

export type TocHeading = { id: string; text: string; level: number };

/// True iff `toc` is a list of well-formed `kb:toc` headings. One bad item
/// refuses the whole list: the runtime never sends one.
export function isTocHeadings(toc: unknown): toc is TocHeading[] {
  return (
    Array.isArray(toc) &&
    toc.every((item: unknown) => {
      if (!item || typeof item !== "object") return false;
      const h = item as Record<string, unknown>;
      return (
        typeof h.id === "string" &&
        typeof h.text === "string" &&
        typeof h.level === "number"
      );
    })
  );
}

/// False only when the browser says nobody has just clicked, tapped or typed
/// in the page. A real gesture inside the artifact frame counts: activation
/// reaches every ancestor of the frame, whatever its origin or sandbox flags.
/// A browser without the API cannot tell, so it answers true.
export function userJustActed(): boolean {
  return navigator.userActivation?.isActive !== false;
}
