// FUTERMPASTE - reading files out of a paste or a drop. What is done with them is `attach/attach.ts`.

/** The picture types an agent shows as a chip. */
export const UPLOAD_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"] as const;

/** One of those pictures. kb keeps no copy of one that is pasted, dropped or attached. */
export function isPicture(file: { type: string }): boolean {
  return (UPLOAD_TYPES as readonly string[]).includes(file.type);
}

function filesOf(dt: DataTransfer): File[] {
  const out: File[] = [];
  for (const item of Array.from(dt.items ?? [])) {
    if (item.kind !== "file") continue;
    const f = item.getAsFile();
    if (f !== null) out.push(f);
  }
  // Some browsers fill `files` but not `items`.
  return out.length > 0 ? out : Array.from(dt.files ?? []);
}

/** The clipboard's plain text; undefined when this clipboard cannot be asked. */
function textOf(dt: DataTransfer): string | undefined {
  return typeof dt.getData === "function" ? dt.getData("text/plain") : undefined;
}

function baseName(line: string): string {
  let path = line.trim();
  if (/^file:\/\//i.test(path)) {
    try {
      path = decodeURIComponent(path);
    } catch {
      // Not percent-encoded after all: the name as it stands.
    }
  }
  return path.split(/[\\/]/).pop() ?? "";
}

/** The text is only what a file manager says of the files it copied: their paths, one on each line. */
function namesFiles(text: string, files: readonly File[]): boolean {
  const lines = text.split(/\r?\n/).filter((l) => l.trim() !== "");
  const names = new Set(files.map((f) => f.name));
  return lines.length > 0 && files.length > 0 && lines.every((l) => names.has(baseName(l)));
}

/**
 * Every file of a paste, or `[]` for a text paste. A clipboard that carries `text/plain` is a TEXT paste even when
 * it also carries a picture (a spreadsheet cell, a web selection), unless that text only names the files.
 */
export function pastedAnyFiles(dt: DataTransfer | null): File[] {
  if (dt === null) return [];
  if (!Array.from(dt.types ?? []).includes("text/plain")) return filesOf(dt);
  const files = filesOf(dt);
  return namesFiles(textOf(dt) ?? "", files) ? files : [];
}

/** A paste that has neither a file nor text (a picture pasted as plain text). */
export function pastesNothing(dt: DataTransfer | null): boolean {
  if (dt === null || pastedAnyFiles(dt).length > 0) return false;
  const text = textOf(dt);
  return text === undefined ? !Array.from(dt.types ?? []).includes("text/plain") : text === "";
}

/**
 * What was dropped: the files, and the names of the folders, which cannot be uploaded. Read it in the drop itself:
 * the browser empties the transfer right after.
 */
export function droppedParts(dt: DataTransfer | null): { files: File[]; folders: string[] } {
  if (dt === null) return { files: [], folders: [] };
  const folders: string[] = [];
  const files: File[] = [];
  for (const item of Array.from(dt.items ?? [])) {
    if (item.kind !== "file") continue;
    const entry = item.webkitGetAsEntry?.();
    if (entry?.isDirectory) {
      folders.push(entry.name);
      continue;
    }
    const f = item.getAsFile();
    if (f !== null) files.push(f);
  }
  // Without a folder the list itself is the whole of it, also where `items` is not filled.
  return folders.length === 0 ? { files: Array.from(dt.files ?? []), folders } : { files, folders };
}

/** Whether a drag carries files (a text drag is left to xterm). */
export function dragHasFiles(dt: DataTransfer | null): boolean {
  return dt !== null && Array.from(dt.types ?? []).includes("Files");
}
