// Agents write Markdown. A page renders it; a one-line preview cannot, so there
// it is shown as the plain words it stands for. Pure string functions: no HTML
// is made or parsed here.

const FENCE = /^\s*(?:```|~~~)/;
const RULE = /^\s*(?:-{3,}|\*{3,}|_{3,})\s*$/;
const TABLE_RULE = /^\s*\|[\s:|-]+\|?\s*$/;
const HEADING = /^\s{0,3}#{1,6}\s+(.*?)\s*#*\s*$/;
const BULLET = /^\s*[-*+]\s+(?:\[[ xX]\]\s+)?/;
const QUOTE = /^\s*(?:>\s?)+/;
/** An image or a link; the address may be cut off at the end of the text. */
const LINK = /!?\[([^\]]*)\]\([^)]*(?:\)|$)/g;

/** Emphasis marks outside code. `**` between slashes or letters is a path or a power, not emphasis. */
function prose(text: string): string {
  return text
    .replace(/(^|[^/\w])\*\*/g, "$1")
    .replace(/\*\*(?=$|[^/\w])/g, "")
    .replace(/~~/g, "")
    .replace(/(^|[\s("'])\*([^\s*](?:[^*]*[^\s*])?)\*(?=$|[\s).,;:!?"'])/g, "$1$2")
    .replace(/(^|[\s("'])_([^\s_](?:[^_]*[^\s_])?)_(?=$|[\s).,;:!?"'])/g, "$1$2");
}

/** One line: links become their label, code keeps its text untouched. */
function plainLine(line: string): string {
  return line
    .replace(LINK, "$1")
    .split("`")
    .map((part, i) => (i % 2 === 0 ? prose(part) : part))
    .join("");
}

/** `text` as one line of plain words. */
export function plainMarkdown(text: string): string {
  let out = "";
  let inFence = false;
  let afterBullet = false;
  for (const raw of text.split("\n")) {
    if (FENCE.test(raw)) {
      inFence = !inFence;
      continue;
    }
    if (!inFence && (RULE.test(raw) || TABLE_RULE.test(raw))) continue;
    let line = inFence ? raw : raw.replace(QUOTE, "");
    const heading = inFence ? null : HEADING.exec(line);
    const bullet = heading === null && !inFence && BULLET.test(line);
    if (heading !== null) line = heading[1];
    else if (bullet) line = line.replace(BULLET, "");
    const words = (inFence ? line : plainLine(line)).replace(/\s+/g, " ").trim();
    if (words === "") continue;
    out += out === "" ? "" : bullet && afterBullet ? " · " : " ";
    out += heading !== null && !/[.:!?…]$/.test(words) ? `${words}:` : words;
    afterBullet = bullet;
  }
  // A heading with nothing after it is a sentence, not an introduction.
  return out.endsWith(":") && !text.trimEnd().endsWith(":") ? out.slice(0, -1) : out;
}

/** True for a text the server cut at its length limit. */
export function isCut(text: string): boolean {
  return text.trimEnd().endsWith("…");
}

/**
 * A text cut in the middle of `**bold**` or `code` keeps an opening mark with no
 * end, and a renderer then prints the mark. Close what the cut left open.
 */
export function closeCutMarkdown(text: string): string {
  if (!isCut(text)) return text;
  const body = text.trimEnd();
  const fences = body.split("\n").filter((l) => FENCE.test(l)).length;
  if (fences % 2 === 1) return `${body}\n\`\`\``;
  // Emphasis and code spans end with their line here: an earlier line is complete.
  const last = body.slice(body.lastIndexOf("\n") + 1);
  const parts = last.split("`");
  if (parts.length % 2 === 0) {
    const bold = countBold(parts.filter((_, i) => i % 2 === 0).join(" "));
    return `${body}\`${bold % 2 === 1 ? "**" : ""}`;
  }
  return countBold(parts.filter((_, i) => i % 2 === 0).join(" ")) % 2 === 1 ? `${body}**` : body;
}

function countBold(text: string): number {
  return text.split("**").length - 1;
}
