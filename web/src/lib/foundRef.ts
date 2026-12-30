// Whether a text in the search field is a link, an id, a file name or the number of a post, so that it is worth asking
// `POST /api/lookup`. The grammar is the daemon's (`kb_core::found_ref`, which also says what each form means); here is
// only which kind it is. `tests/fixtures/search-asks.json` holds both to the same forms.

const MAX_CHARS = 2048;
const NAME = /^[a-z0-9_-]{1,64}$/;
const DOCUMENT_ID = /^[0-9a-f]{12}$/;
const SESSION_ID = /^[A-Za-z0-9_-]{1,128}$/;
const TURN = /^t-[A-Za-z0-9-]{1,64}$/;
const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const TERMINAL_ID = /^[a-z0-9][a-z0-9-]{0,31}$/;
const POST_NUMBER = /^0*[1-9]\d{0,18}$/;
const PAGES = ["a", "sessions", "replay", "terminals", "term", "slates"];
/** The endings that make a name of several words a file name. In one word any ending will do. */
const ENDINGS = ["html", "htm", "md", "markdown", "pdf", "txt"];

export type PastedKind = "document" | "file" | "conversation" | "conversation_start" | "terminal" | "post";

/** What `text` refers to; null for plain words. */
export function pastedKind(text: string): PastedKind | null {
  const typed = text.trim();
  if ([...typed].length > MAX_CHARS || /\p{Cc}/u.test(typed)) return null;
  const t = unwrapped(typed);
  if (t === "") return null;
  const scheme = t.indexOf("://");
  if (scheme >= 0) {
    const [name, rest] = [t.slice(0, scheme), t.slice(scheme + 3)];
    if (name === "session") return named(rest);
    return /^https?$/i.test(name) ? ofAddress(rest) : null;
  }
  if (t.startsWith("/")) {
    const first = /^[^/?#]*/.exec(t.slice(1))?.[0] ?? "";
    return ofPage(t) ?? (first === "" || PAGES.includes(first) ? null : file(t));
  }
  return prefixed(t) ?? document(t) ?? post(t) ?? bareConversation(t) ?? file(t);
}

/** Without the quotes or angle brackets around it. */
function unwrapped(text: string): string {
  for (const [open, close] of ['""', "''", "``", "<>"]) {
    if (text.length >= 2 && text.startsWith(open) && text.endsWith(close)) return unwrapped(text.slice(1, -1).trim());
  }
  return text;
}

/** `text` before and after the first `sign`; null without it. */
function split(text: string, sign: string): [string, string] | null {
  const at = text.indexOf(sign);
  return at < 0 ? null : [text.slice(0, at), text.slice(at + sign.length)];
}

function prefixed(text: string): PastedKind | null {
  const parts = split(text, ":");
  if (parts === null) return null;
  const [prefix, rest] = parts;
  if (prefix === "kb" || prefix === "mem") return document(rest);
  if (prefix === "slate") return post(rest);
  return prefix === "session" ? named(rest) : null;
}

const isSection = (s: string): boolean => s !== "" && !/\s/.test(s) && !s.startsWith(":~:");

function document(text: string): PastedKind | null {
  const [name, section] = split(text, "#") ?? [text, null];
  if (section !== null && !isSection(section)) return null;
  const [kb, id] = split(name, "/") ?? [null, name];
  return (kb === null || NAME.test(kb)) && DOCUMENT_ID.test(id) ? "document" : null;
}

function post(text: string): PastedKind | null {
  const parts = split(text, "#");
  return parts !== null && NAME.test(parts[0]) && POST_NUMBER.test(parts[1]) ? "post" : null;
}

function withTurn(text: string): [string, boolean] {
  const parts = split(text, "#");
  return parts !== null && TURN.test(parts[1]) ? [parts[0], true] : [text, false];
}

const named = (text: string): PastedKind | null => conversation(...withTurn(text));

/** Named as one, so any id will do. */
function conversation(id: string, turn: boolean): PastedKind | null {
  if (!SESSION_ID.test(id)) return null;
  return !turn && isBeginning(id) ? "conversation_start" : "conversation";
}

/** A session id that shows by itself that it is one. */
function bareConversation(text: string): PastedKind | null {
  const [id, turn] = withTurn(text);
  const shows = UUID.test(id) || /^ses_.{8,}$/.test(id) || (turn && id.length >= 8 && !DOCUMENT_ID.test(id));
  return shows || (!turn && isBeginning(id)) ? conversation(id, turn) : null;
}

/** The first signs of a UUID, with a digit among them: "feedface" is a word. */
function isBeginning(s: string): boolean {
  if (s.length < 8 || s.length >= 36 || !/\d/.test(s)) return false;
  return [...s].every((c, i) => ([8, 13, 18, 23].includes(i) ? c === "-" : /[0-9a-f]/i.test(c)));
}

/** A file name or path, or a name like `2026-08-search-review`. */
function file(text: string): PastedKind | null {
  const name = text.split(/[/\\]/).pop() ?? "";
  const dot = name.lastIndexOf(".");
  const [stem, ending] = dot < 0 ? ["", ""] : [name.slice(0, dot), name.slice(dot + 1)];
  const short = /^[A-Za-z0-9]{2,8}$/.test(ending) && /[A-Za-z]/.test(ending);
  const ends = stem.trim() !== "" && !/\s$/.test(stem) && short && (!/\s/.test(text) || ENDINGS.includes(ending.toLowerCase()));
  return ends || isJoinedName(text) ? "file" : null;
}

/** Three parts or more, joined by `-` or `_`: nobody types that as words. */
function isJoinedName(s: string): boolean {
  const parts = s.split(/[-_]/);
  return parts.length >= 3 && parts.every((p) => /^[A-Za-z0-9]+$/.test(p));
}

/** An address without its scheme. The host is looked at only for the page of one document, `<corpus>--<id>`. */
function ofAddress(rest: string): PastedKind | null {
  const at = rest.search(/[/?#]/);
  const host = at < 0 ? rest : rest.slice(0, at);
  const label = host.split(".")[0];
  const id = label.includes("--") ? label.slice(label.lastIndexOf("--") + 2) : "";
  return DOCUMENT_ID.test(id) ? "document" : ofPage(at < 0 ? "" : rest.slice(at));
}

const decoded = (s: string): string => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
};

/** A page of the web app: path, query and fragment. */
function ofPage(page: string): PastedKind | null {
  const [address, fragment] = split(page, "#") ?? [page, ""];
  const [path, query] = split(address, "?") ?? [address, ""];
  const param = (name: string): string => new URLSearchParams(query).get(name) ?? "";
  const [first, ...rest] = path.split("/").filter((p) => p !== "").map(decoded);
  const turn = TURN.test(fragment);
  if (first === "a") {
    const [kb, ...rel] = rest;
    if (kb === undefined || !NAME.test(kb) || rel.length === 0) return null;
    if (rel.some((p) => p === "." || p === ".." || p.includes("/"))) return null;
    return rel.length === 1 && DOCUMENT_ID.test(rel[0]) ? "document" : "file";
  }
  if (first === "sessions" && rest.length === 1) return conversation(rest[0], turn);
  if (first === "replay" && rest.length === 2) return conversation(rest[1], turn);
  if ((first === "terminals" || first === "term") && rest.length === 1) return TERMINAL_ID.test(rest[0]) ? "terminal" : null;
  if (first === "slates" && rest.length === 1) return NAME.test(rest[0]) && POST_NUMBER.test(param("post")) ? "post" : null;
  // The addresses of the pages that were here before.
  if (first === undefined || (first === "sessions" && rest.length === 0)) {
    if (TERMINAL_ID.test(param("term"))) return "terminal";
    const focus = param("focus");
    return focus === "" ? null : conversation(focus, false);
  }
  return null;
}
