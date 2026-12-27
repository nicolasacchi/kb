// Words that go along with every message of a terminal while they are ticked: "in parallel", "orchestrate" and what
// else one types again and again. A word is a quick reply whose text starts with a plus (`wordOf` in
// commands/catalog.ts), so it is edited where the quick replies are. Which ones are ticked is kept per terminal, in
// this browser.

const KEY = "kb.term.along";
const MAX_TERMS = 40;

type Kept = Record<string, string[]>;

function read(): Kept {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    return typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Kept) : {};
  } catch {
    return {};
  }
}

export function loadAlong(termId: string): string[] {
  const words: unknown = read()[termId];
  return Array.isArray(words) ? words.filter((w): w is string => typeof w === "string") : [];
}

export function saveAlong(termId: string, words: readonly string[]): void {
  const others = Object.entries(read()).filter(([id]) => id !== termId);
  const kept = others.slice(-(MAX_TERMS - 1));
  if (words.length > 0) kept.push([termId, [...words]]);
  try {
    localStorage.setItem(KEY, JSON.stringify(Object.fromEntries(kept)));
  } catch {
    // A browser that keeps nothing: they are ticked until the page is left.
  }
}

/** Whether `text` says `word` already, as a word of its own. */
function says(text: string, word: string): boolean {
  const at = text.toLowerCase().indexOf(word.toLowerCase());
  const letter = /[\p{L}\p{N}_]/u;
  return at >= 0 && !letter.test(text[at - 1] ?? "") && !letter.test(text[at + word.length] ?? "");
}

/** `text` with the ticked words behind it. A command, a file name and an empty message stay as they are. */
export function withWords(text: string, words: readonly string[]): string {
  const said = text.trim();
  if (said === "" || said.startsWith("/") || said.startsWith("@")) return text;
  const more = words.filter((w) => !says(said, w));
  return more.length === 0 ? text : `${text.trimEnd()} ${more.join(" ")}`;
}
