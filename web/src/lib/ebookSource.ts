/// What a book is made from: a document or a folder of a kb, or a reading list.
export type EbookSource =
  /** A document's source-relative path, or a folder's with a trailing slash. */
  { kb: string; target: string } | { kb: string; list: string };

/// Where the daemon answers for the book of `source`: the EPUB itself, or one
/// of its `/plan` and `/manifest`.
export function ebookPath(source: EbookSource, step: "" | "/plan" | "/manifest" = ""): string {
  return "list" in source
    ? `/api/ebook${step}?list=${encodeURIComponent(`${source.kb}/${source.list}`)}`
    : `/api/kb/${encodeURIComponent(source.kb)}/ebook${step}?target=${encodeURIComponent(source.target)}`;
}

/// The name the ledger of sent books and Folio know a book by.
export function ebookKey(plan: { identifier: string }): string {
  return plan.identifier.replace(/^urn:uuid:/, "");
}
