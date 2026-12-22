// Checks on messages an artifact frame posts to the reader. The listeners
// already check WHO sent a message (exact artifact origin, own frame). The
// sender is still an untrusted document, so WHAT it sent is checked too: a
// field React renders or a link is built from must have the type it claims
// (an object as a React child throws and takes the reader down).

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
