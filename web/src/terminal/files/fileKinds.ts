// What a file is, by the ending of its name: how it is opened here, and how it is written on a prompt when only a
// listing is known (the answer of an upload says its kind itself). Pure.

const PICTURE = new Set(["png", "jpg", "jpeg", "gif", "webp", "avif"]);
const DOCUMENT = new Set(["md", "markdown", "svg"]);
const PAGE = new Set(["html", "htm"]);
const PLAIN = new Set(
  "txt log csv json jsonl toml yaml yml xml ts tsx js jsx mjs css rs py rb go sh sql diff patch".split(" "),
);

/** The ending in small letters; "" for a name without one (Makefile, LICENSE, .gitignore). */
export function endingOf(name: string): string {
  const base = name.slice(name.lastIndexOf("/") + 1);
  const at = base.lastIndexOf(".");
  return at <= 0 ? "" : base.slice(at + 1).toLowerCase();
}

/**
 * picture: as it is. document: drawn (Markdown, SVG as an image). page: a web page, drawn so that it can do nothing.
 * text: all the rest. Its bytes say whether it is one (`fileBytes.ts`), whatever its name.
 */
export type OpenKind = "picture" | "document" | "page" | "text";

export function openKind(name: string): OpenKind {
  const ext = endingOf(name);
  if (PICTURE.has(ext)) return "picture";
  if (DOCUMENT.has(ext)) return "document";
  return PAGE.has(ext) ? "page" : "text";
}

/** The kind the runner gives a file with this ending (`attach/promptRef.ts` reads it). */
export function refKind(name: string): "image" | "pdf" | "text" | "other" {
  const ext = endingOf(name);
  if (ext === "pdf") return "pdf";
  // The programs make a chip of these only.
  if (PICTURE.has(ext)) return ext === "avif" ? "other" : "image";
  return DOCUMENT.has(ext) || PAGE.has(ext) || PLAIN.has(ext) ? "text" : "other";
}
