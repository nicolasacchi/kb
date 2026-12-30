// Where the words of a search stand in a text of a conversation. The search itself is the daemon's
// (`kb_core::find_words`); this is only what the page marks, by the same rules: capitals and accents make no
// difference, the whole phrase counts before its single words, and a word is found by its beginning (one of one or two
// letters only as a whole word).

const WHOLE_WORD = 2;
const SIGNS: Readonly<Record<string, string>> = { "‘": "'", "’": "'", "‛": "'", "ʼ": "'", "“": '"', "”": '"', "„": '"', "«": '"', "»": '"', "‐": "-", "‒": "-", "–": "-", "—": "-", "−": "-", ß: "ss", æ: "ae", œ: "oe", ø: "o", đ: "d", ð: "d", ł: "l", þ: "th", ı: "i", ς: "σ" };

interface Folded {
  text: string;
  /** For each place in `text` where its character was written. */
  at: number[];
}

function fold(written: string): Folded {
  let text = "";
  const at: number[] = [];
  let i = 0;
  for (const c of written) {
    let out = "";
    if (/[\s\p{Cc}]/u.test(c)) out = text.endsWith(" ") ? "" : " ";
    else if (!/\p{Cf}/u.test(c)) {
      for (const part of c.normalize("NFKD").replace(/\p{Mn}/gu, "").toLowerCase()) out += SIGNS[part] ?? part;
    }
    for (let n = 0; n < out.length; n += 1) at.push(i);
    text += out;
    i += c.length;
  }
  return { text, at };
}

/** From, to: in the text as it was written. */
export type Mark = readonly [number, number];

export interface Marks {
  marks: Mark[];
  /** How many of the words the text has, from 0 to 1; more than 1 when it has them as one phrase. */
  share: number;
}

const NONE: Marks = { marks: [], share: 0 };

export function marksIn(written: string, words: string): Marks {
  const phrase = fold(words).text.trim().replace(/^"([^"]+)"$/, "$1").trim();
  if (phrase === "") return NONE;
  const { text, at } = fold(written);
  const mark = (from: number, length: number): Mark => {
    let to = from + length;
    // It ends with a whole character.
    while (to < text.length && at[to] === at[to - 1]) to += 1;
    return [at[from], to >= text.length ? written.length : at[to]];
  };

  const whole: number[] = [];
  for (let i = text.indexOf(phrase); i >= 0; i = text.indexOf(phrase, i + phrase.length)) whole.push(i);
  if (whole.length > 0) {
    const begins = whole.filter((i) => i === 0 || !/[\p{L}\p{N}]/u.test(text[i - 1]));
    return { marks: (begins.length > 0 ? begins : whole.slice(0, 1)).map((i) => mark(i, phrase.length)), share: 2 };
  }

  const asked = [...new Set(phrase.match(/[\p{L}\p{N}]+/gu) ?? [])];
  if (asked.length === 0) return NONE;
  const there = new Set<string>();
  const marks: Mark[] = [];
  for (const m of text.matchAll(/[\p{L}\p{N}]+/gu)) {
    const fits = asked.filter((w) => (w.length <= WHOLE_WORD ? m[0] === w : m[0].startsWith(w)));
    if (fits.length === 0) continue;
    for (const w of fits) there.add(w);
    marks.push(mark(m.index, Math.max(...fits.map((w) => w.length))));
  }
  return { marks, share: there.size / asked.length };
}
