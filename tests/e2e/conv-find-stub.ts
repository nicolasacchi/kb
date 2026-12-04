// CONV3 - the Conversation specs' stand-in for the server's whole-session find
// (`conv_q`, crates/kb-core view.rs `conv_find`): case-insensitive substring over
// the FULL prompt and answer of every turn (previews are capped on the wire, the
// full text is not), whitespace collapsed, at most 100 listed matches with
// `total_matches` counting all, an excerpt of at most 160 chars centred on the
// first hit. Synthetic text only.

export interface FullTurn {
  n: number;
  id: string;
  prompt: string;
  answer: string;
}

const CAP = 100;
const EXCERPT = 160;

const collapse = (s: string): string => s.split(/\s+/).filter(Boolean).join(" ");

function excerptAround(text: string, at: number, len: number): string {
  if (text.length <= EXCERPT) return text;
  const window = EXCERPT - 2;
  const want = Math.max(0, at - Math.floor((window - Math.min(len, window)) / 2));
  const end = Math.min(want + window, text.length);
  const start = Math.max(0, end - window);
  return `${start > 0 ? "…" : ""}${text.slice(start, end)}${end < text.length ? "…" : ""}`;
}

/** The `find` block for a `conv_q` request, or undefined when the query is too short (no block). */
export function convFindBlock(
  all: readonly FullTurn[],
  rawQ: string | null,
  inScope: string | null,
): Record<string, unknown> | undefined {
  const q = collapse(rawQ ?? "").slice(0, 100);
  if (q.length < 2) return undefined;
  const needle = q.toLowerCase();
  const promptOnly = inScope === "prompt";
  const matches: { n: number; id: string; field: string; excerpt: string }[] = [];
  let total = 0;
  for (const t of all) {
    const p = collapse(t.prompt);
    const a = collapse(t.answer);
    const pi = p.toLowerCase().indexOf(needle);
    const ai = promptOnly ? -1 : a.toLowerCase().indexOf(needle);
    if (pi < 0 && ai < 0) continue;
    total += 1;
    if (matches.length < CAP) {
      matches.push(
        pi >= 0
          ? { n: t.n, id: t.id, field: "prompt", excerpt: excerptAround(p, pi, needle.length) }
          : { n: t.n, id: t.id, field: "answer", excerpt: excerptAround(a, ai, needle.length) },
      );
    }
  }
  return { q, scope: promptOnly ? "prompt" : "all", total_matches: total, truncated: total > matches.length, matches };
}
