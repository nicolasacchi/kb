// A new project is a name and the folder that is made for it. Pure rules: where
// it goes when nobody said otherwise, what the folder is called, and what the
// host would refuse (`crates/kb-term/src/runner/folder.rs`), said before anything
// is sent.

import { CWD_MAX_BYTES, validateCwd } from "../../lib/termLaunch";
import { shownFolder } from "./startsModel";

/** The host's own word for the home folder of its user. */
export const HOME = "~";
export const FOLDER_NAME_MAX_BYTES = 100;

const bytes = (s: string): number => new TextEncoder().encode(s).length;
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;

/** A path without the slashes at its end; the root stays. */
const trimmed = (path: string): string => path.replace(/\/+$/, "") || (path.startsWith("/") ? "/" : "");

/** A folder as what it is in and what it is called; null for the root and for what is no absolute path. */
export function splitFolder(path: string): { parent: string; name: string } | null {
  const p = trimmed(path);
  const at = p.lastIndexOf("/");
  if (!p.startsWith("/") || at === p.length - 1) return null;
  return { parent: at === 0 ? "/" : p.slice(0, at), name: p.slice(at + 1) };
}

export const joinFolder = (parent: string, name: string): string => (parent.endsWith("/") ? parent + name : `${parent}/${name}`);

/**
 * The folder that most of the projects are in; the first one of those that have as many. The home folder is a
 * project now and then, and says nothing about where projects go; neither does one that lies at the root.
 */
export function usualPlace(projects: readonly { cwd: string }[]): string {
  const count = new Map<string, number>();
  for (const { cwd } of projects) {
    if (validateCwd(cwd) !== null || shownFolder(trimmed(cwd)) === HOME) continue;
    const at = splitFolder(cwd);
    if (at === null || at.parent === "/") continue;
    count.set(at.parent, (count.get(at.parent) ?? 0) + 1);
  }
  let best = HOME;
  let most = 0;
  for (const [parent, n] of count) if (n > most) [best, most] = [parent, n];
  return best;
}

/** Letters that no accent makes. */
const PLAIN: Readonly<Record<string, string>> = { ß: "ss", æ: "ae", œ: "oe", ø: "o", ł: "l", đ: "d", ð: "d", þ: "th", ı: "i" };

/** The folder's name for what was typed: lower case, hyphens for all that is no letter and no digit, no accents. */
export function plainFolder(name: string): string {
  const plain = name
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[ßæœøłđðþı]/g, (c) => PLAIN[c])
    .normalize("NFC")
    .replace(/[^\p{L}\p{M}\p{N}._]+/gu, "-");
  let out = "";
  for (const c of plain) {
    if (bytes(out + c) > FOLDER_NAME_MAX_BYTES) break;
    out += c;
  }
  return out.replace(/^[-._]+|[-._]+$/g, "");
}

/** Why no folder can have this name, or null. */
export function folderIssue(name: string): string | null {
  if (name === "") return "Type a name for the folder.";
  if (name.includes("/")) return "The name of a folder has no slash.";
  if (/^[.-]/.test(name)) return "The name of a folder starts with a letter or a digit.";
  if (CONTROL.test(name)) return "This name has a character that cannot be in it.";
  if (bytes(name) > FOLDER_NAME_MAX_BYTES) return "This name is too long.";
  return null;
}

/** Why nothing can be made in this folder, or null. Whether it is there only the host knows. */
export function placeIssue(place: string, name: string): string | null {
  if (place !== HOME && !place.startsWith("~/") && !place.startsWith("/")) return "Type where it goes: a folder that starts with / or ~";
  if (CONTROL.test(place) || place.split("/").some((p) => p === "." || p === "..")) return "Type where it goes as a plain path.";
  if (bytes(joinFolder(place, name)) > CWD_MAX_BYTES) return "This path is too long.";
  return null;
}
