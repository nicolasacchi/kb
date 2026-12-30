// One message of a helper out of its own turns, with a little around it: what the card "Said by helper X" shows
// (components/sessions/HelperSaid.tsx). Pure.
import type { Item } from "../api/generated/Item";
import type { Turn } from "../api/generated/Turn";
import type { Said } from "./foundPlace";
import { marksIn, type Mark } from "./markWords";
import { plainMarkdown } from "./plainMarkdown";

export interface HelperMessage {
  /** The helper was asked this; else the helper said it. */
  asked: boolean;
  /** The tool the text is of, when the helper did not say it. */
  tool: string | null;
  text: string;
  marks: Mark[];
  before: Around | null;
  after: Around | null;
}

export interface Around {
  asked: boolean;
  text: string;
}

interface Piece {
  text: string;
  tool: string | null;
}

/** The characters shown at first, and how many of them stand before the first of the words. */
export const SHOWN = 700;
const LEAD = 200;
const AROUND = 240;

const prose = (turn: Turn): string =>
  turn.items
    .flatMap((i) => (i.item === "Prose" && i.text.trim() !== "" ? [i.text.trim()] : []))
    .join("\n\n");

function piecesOf(item: Item): Piece[] {
  switch (item.item) {
    case "Thinking":
      return [{ text: item.text ?? "", tool: null }];
    case "Command":
      return [
        { text: [`/${item.name.replace(/^\//, "")}`, item.args ?? ""].join(" ").trim(), tool: null },
        { text: item.stdout ?? "", tool: item.name },
      ];
    case "Decision":
      return [
        { text: item.prompt, tool: null },
        { text: item.answer ?? "", tool: null },
      ];
    case "ToolCall": {
      const told = item.view?.view === "shell" ? item.view.command : item.headline;
      return [
        { text: told, tool: item.name },
        { text: item.result ? item.result.raw || item.result.preview : "", tool: item.name },
      ];
    }
    case "KbCommand":
      return [
        { text: `kb ${item.verb} ${item.args}`.trim(), tool: "kb" },
        { text: item.result_view ?? "", tool: "kb" },
      ];
    default:
      return [];
  }
}

function around(turns: readonly Turn[]): Around | null {
  for (const t of turns) {
    const text = plainMarkdown(prose(t));
    if (text !== "") return { asked: t.role === "human", text: text.length > AROUND ? `${text.slice(0, AROUND).trimEnd()}…` : text };
  }
  return null;
}

/**
 * The message `turn` of a helper; without a turn its first one. Null when it is not among `turns`. The piece that holds
 * most of the words is shown, and what was said comes before what a tool did. When the line of the result has more of
 * them than any (a long answer of a tool is not all in the view), that line is.
 */
export function helperMessage(turns: readonly Turn[], turn: string | null, said?: Said): HelperMessage | null {
  const i = turn === null ? 0 : turns.findIndex((t) => t.id === turn);
  const at = turns[i];
  if (at === undefined) return null;
  const all: Piece[] = [{ text: prose(at), tool: null }, ...at.items.flatMap(piecesOf)];
  const pieces = all.filter((p) => p.text.trim() !== "");
  const words = said?.words ?? "";
  let best: Piece | undefined;
  let found = { marks: [] as Mark[], share: 0 };
  for (const p of pieces) {
    const m = marksIn(p.text, words);
    if (best !== undefined && m.share <= found.share) continue;
    best = p;
    found = m;
  }
  if (said?.line) {
    const line = marksIn(said.line, words);
    if (found.share === 0 || line.share > found.share) {
      // What was said is here whole, so what is not here is of a tool.
      best = { text: said.line, tool: all.find((p) => p.tool !== null)?.tool ?? null };
      found = line;
    }
  }
  return {
    asked: at.role === "human" && best?.tool == null,
    tool: best?.tool ?? null,
    text: best?.text ?? "",
    marks: found.marks,
    before: around(turns.slice(0, i).reverse()),
    after: around(turns.slice(i + 1)),
  };
}

/** The part of a long text that is shown at first: the first of the words is in it. */
export function shownPart(text: string, marks: readonly Mark[]): Mark {
  if (text.length <= SHOWN) return [0, text.length];
  const first = marks[0]?.[0] ?? 0;
  const from = first <= LEAD ? 0 : edge(text, first - LEAD, first);
  const end = Math.min(text.length, Math.max(from + SHOWN, marks[0]?.[1] ?? 0));
  return [from, end === text.length ? end : edge(text, end, end + 40)];
}

/** After the next space from `at`; without one before `max`, `at` itself, never inside a character. */
function edge(text: string, at: number, max: number): number {
  const space = text.slice(at, max).search(/\s/);
  if (space >= 0) return at + space + 1;
  return /[\udc00-\udfff]/.test(text[at] ?? "") ? at + 1 : at;
}

/** `text` from `from` to `to` in pieces, the marked ones apart. */
export function cutAtMarks(text: string, marks: readonly Mark[], [from, to]: Mark): { text: string; on: boolean }[] {
  const out: { text: string; on: boolean }[] = [];
  let at = from;
  for (const [a, b] of marks) {
    if (a < at || b > to) continue;
    if (a > at) out.push({ text: text.slice(at, a), on: false });
    out.push({ text: text.slice(a, b), on: true });
    at = b;
  }
  if (at < to) out.push({ text: text.slice(at, to), on: false });
  return out;
}
