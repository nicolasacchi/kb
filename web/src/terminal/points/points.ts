// The points an answer ends with ("A. …", "| **B** | … |", "2. …") and the sentence that asks for some of them.
//
// A label is one capital letter or a number. Letters are how an agent names what it proposes, so two of them in order
// are enough; numbered lines are in every other answer, so they count only where the answer asks something.

import type { Turn } from "../../api/generated/Turn";
import { fullAnswerOf } from "../rail/convAnswer";

export interface Point {
  label: string;
  /** What it says, without the marks of Markdown, cut short. */
  text: string;
  /** All of its line. */
  full: string;
}

const MAX_TEXT = 90;
/** More than this is a list to read, not to choose from. */
const MAX_POINTS = 20;

/** `- **A.** text`, `**A: title** text`, `### B) text`, `C — text`, `3. text`. */
const LINE_RE = /^ {0,3}(?:#{1,6}\s+|[-*•+]\s+)?(?:\*\*|__)?\(?([A-Z]|\d{1,2})(?:\*\*|__)?(?:[.):]|\s*[—–:]|\s-(?=\s))(?:\*\*|__)?\s+(\S.*)$/;
/** A table's row: its first cell, and the others. */
const ROW_RE = /^\s*\|\s*(?:\*\*|__|`)?([A-Z]|\d{1,2})(?:\*\*|__|`)?\s*\|(.*\S.*)$/;
const FENCE_RE = /^\s*(```|~~~)/;

const plain = (md: string): string =>
  md
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[*_`]+/g, "")
    .replace(/\s+/g, " ")
    .trim();

const short = (text: string): string => (text.length > MAX_TEXT ? `${text.slice(0, MAX_TEXT - 1).trimEnd()}…` : text);

/** `cells`: what follows the label's cell in a table; else the rest of the line. */
function pointOf(label: string, rest: string, cells: boolean): Point {
  const parts = cells ? rest.split("|").map(plain).filter((c) => c !== "") : [plain(rest)];
  return { label, text: short(parts[0] ?? ""), full: parts.join(". ") };
}

const isNumber = (label: string): boolean => /^\d/.test(label);
const follows = (label: string, last: string): boolean =>
  isNumber(label) === isNumber(last) && (isNumber(label) ? Number(label) > Number(last) : label > last);

const ASKS_RE =
  /\?|\b(vuoi|dimmi|scegli|procedo|preferisci|quali|which|want me|shall i|should i|tell me|pick|choose|let me know|your call)\b/i;

/** The last list of points the answer offers; empty when it offers none. */
export function pointsOf(answer: string): Point[] {
  const groups: { points: Point[]; at: number }[] = [];
  const lines = answer.split("\n");
  let fenced = false;
  lines.forEach((line, i) => {
    if (FENCE_RE.test(line)) {
      fenced = !fenced;
      return;
    }
    if (fenced) return;
    const cells = ROW_RE.exec(line);
    const m = cells ?? LINE_RE.exec(line);
    if (m === null) return;
    const point = pointOf(m[1], m[2], cells !== null);
    const group = groups[groups.length - 1];
    if (group !== undefined && follows(point.label, group.points[group.points.length - 1].label)) group.points.push(point);
    else groups.push({ points: [point], at: i });
  });
  for (const { points, at } of groups.reverse()) {
    if (points.length < 2 || points.length > MAX_POINTS) continue;
    if (!isNumber(points[0].label)) return points;
    // The question stands before the list, or after it: the line above, or the end of the answer.
    const above = lines.slice(Math.max(0, at - 3), at).join("\n");
    if (ASKS_RE.test(above) || ASKS_RE.test(lines.slice(-4).join("\n"))) return points;
  }
  return [];
}

/** The agent's last text since the operator's last message; null when it wrote none. */
export function lastAnswerOf(turns: readonly Turn[]): string | null {
  let from = turns.length;
  while (from > 0 && turns[from - 1].role !== "human") from -= 1;
  return fullAnswerOf(turns.slice(from), 0, null);
}

export type Lang = "it" | "en";

const IT_RE = /\b(il|lo|la|gli|che|di|per|non|è|una|sono|con|del|della|nel|anche|ho|più)\b/gi;
const EN_RE = /\b(the|and|of|to|is|for|with|not|that|this|are|in|it|on|have|was)\b/gi;

/** The language of the answer, for the sentence that replies to it. */
export function langOf(answer: string): Lang {
  const count = (re: RegExp): number => answer.match(re)?.length ?? 0;
  return count(IT_RE) > count(EN_RE) ? "it" : "en";
}

function listed(labels: readonly string[], and: string): string {
  if (labels.length === 1) return labels[0];
  return `${labels.slice(0, -1).join(", ")} ${and} ${labels[labels.length - 1]}`;
}

/** The sentence that asks for `labels`; null: for all of them. */
export function sentence(lang: Lang, labels: readonly string[] | null, parallel: boolean): string {
  const many = labels === null || labels.length > 1;
  const how = many && parallel ? (lang === "it" ? ", in parallelo" : ", in parallel") : "";
  if (labels === null) return `${lang === "it" ? "Procedi con tutti i punti" : "Go on with all of the points"}${how}.`;
  if (lang === "it") return `Procedi con ${many ? "i punti" : "il punto"} ${listed(labels, "e")}${how}.`;
  return `Go on with ${many ? "points" : "point"} ${listed(labels, "and")}${how}.`;
}
