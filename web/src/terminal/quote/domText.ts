// QUOTE - the text of a selection in the Conversation view, as it is shown: without buttons, code heads and the head
// of a turn; a list with its markers, a table as rows of cells, code as it stands. Read from the page, because the
// browser's own `Selection.toString()` has the buttons' words and loses markers and columns.

const TURN = "[data-turn], .kb-convview__writing > .kb-convview__turn";
/** What belongs to the page and not to the text. */
const CHROME = [
  // A path or a commit that copies itself is a word of the text.
  "button:not([data-kind]):not(.kb-cvmd__summary)",
  "svg",
  "style",
  "[aria-hidden='true']",
  "[hidden]",
  ".kb-convview__turnhead",
  ".kb-convview__picrow",
  ".kb-convview__since",
  ".kb-convview__gap",
  ".kb-convview__note",
  ".kb-convview__linkhost",
  ".kb-convview__writingfold",
  ".kb-cvmd__codehead",
  ".kb-cvmd__fighead",
  ".kb-run__part",
  ".kb-run__mark",
  ".kb-cvmd__runstatus",
  ".kb-cvmd__capnote",
].join(", ");
const BLOCK = new Set("DIV P UL OL LI PRE SECTION BLOCKQUOTE H1 H2 H3 H4 H5 H6 HR TABLE THEAD TBODY TFOOT TR FIGURE DL DT DD".split(" "));
const BLOCK_CLASS = ["kb-cvtool", "kb-cvtool__result", "kb-cvmd__summary"];
/** An empty line around these. */
const APART = new Set("P PRE BLOCKQUOTE H1 H2 H3 H4 H5 H6 HR TABLE SECTION".split(" "));
const APART_CLASS = ["kb-cvmd__codebox", "kb-cvmd__tablewrap", "kb-convview__item", "kb-cvmd"];

const isElement = (n: Node): n is Element => n.nodeType === 1;
const hasClass = (el: Element, names: readonly string[]): boolean => names.some((c) => el.classList.contains(c));

/** Blanks and line breaks of the source count here (`white-space: pre` or `pre-wrap` in the view's styles). */
function keepsBlanks(el: Element | null): boolean {
  const box = el?.closest("pre, .kb-cvmd, .kb-convview__item");
  if (!box) return false;
  if (box.tagName === "PRE") return true;
  return !hasClass(box, ["kb-cvmd", "kb-convview__item--md", "kb-convview__item--tool"]);
}

class Reader {
  constructor(
    private readonly range: Range,
    private readonly top: Node,
  ) {}

  read(node: Node): string {
    if (node.nodeType === 3) return this.slice(node as Text);
    if (!isElement(node) || !this.range.intersectsNode(node) || node.matches(CHROME)) return "";
    if (node.classList.contains("katex")) {
      const tex = node.querySelector("annotation")?.textContent?.trim() ?? "";
      return tex === "" ? "" : `$${tex}$`;
    }
    switch (node.tagName) {
      case "BR":
        return "\n";
      case "HR":
        return "---";
      case "INPUT":
        return (node as HTMLInputElement).type === "checkbox" ? ((node as HTMLInputElement).checked ? "[x] " : "[ ] ") : "";
      case "UL":
      case "OL":
        return this.list(node);
      case "TABLE":
      case "THEAD":
      case "TBODY":
      case "TFOOT":
        return this.table(Array.from(node.querySelectorAll("tr")));
      case "TR":
        return this.table([node]);
      case "BLOCKQUOTE": {
        const inside = this.children(node);
        return node === this.top || inside === "" ? inside : inside.split("\n").map((l) => `> ${l}`).join("\n");
      }
      default:
        return this.children(node);
    }
  }

  private slice(node: Text): string {
    if (!this.range.intersectsNode(node)) return "";
    const from = node === this.range.startContainer ? this.range.startOffset : 0;
    const to = node === this.range.endContainer ? this.range.endOffset : node.data.length;
    const text = node.data.slice(from, to);
    return keepsBlanks(node.parentElement) ? text : text.replace(/\s+/g, " ");
  }

  /** The children one after the other, blocks on lines of their own. */
  private children(el: Element): string {
    let out = "";
    let due = 0;
    for (const child of Array.from(el.childNodes)) {
      let s = this.read(child);
      const block = isElement(child) && (BLOCK.has(child.tagName) || hasClass(child, BLOCK_CLASS));
      if (block) s = s.replace(/^\n+|\s+$/g, "");
      else if (due > 0 && s.trim() === "") continue;
      if (s === "") continue;
      const breaks = block ? this.breaks(child as Element, el) : 0;
      if (out !== "" && Math.max(due, breaks) > 0) out = out.replace(/\s+$/, "") + "\n".repeat(Math.max(due, breaks));
      if (isElement(child) && child.classList.contains("kb-cvtool__args")) s = ` ${s}`;
      if (!block && !keepsBlanks(el) && (out === "" || /\s$/.test(out))) s = s.replace(/^ +/, "");
      out += s;
      due = breaks;
    }
    return out;
  }

  private breaks(el: Element, parent: Element): number {
    if (el.tagName === "UL" || el.tagName === "OL") return parent.tagName === "LI" ? 1 : 2;
    return APART.has(el.tagName) || hasClass(el, APART_CLASS) ? 2 : 1;
  }

  private list(el: Element): string {
    const first = el.tagName === "OL" ? Number(el.getAttribute("start") ?? 1) : null;
    const items = Array.from(el.children)
      .filter((c) => c.tagName === "LI")
      .map((li, i) => ({ mark: first === null ? "- " : `${first + i}. `, text: this.read(li).trim() }))
      .filter((x) => x.text !== "");
    // One item picked out of its list is a sentence, not a list.
    if (el === this.top && items.length === 1) return items[0].text;
    return items.map((x) => x.mark + x.text.split("\n").map((l, i) => (i === 0 || l === "" ? l : " ".repeat(x.mark.length) + l)).join("\n")).join("\n");
  }

  private table(rows: Element[]): string {
    const picked = rows
      .filter((r) => this.range.intersectsNode(r))
      .map((r) => ({ head: r.parentElement?.tagName === "THEAD", cells: Array.from(r.children).map((c) => this.read(c).replace(/\s+/g, " ").trim()) }))
      .filter((r) => r.cells.some((c) => c !== ""));
    const texts = picked.flatMap((r) => r.cells).filter((c) => c !== "");
    if (texts.length === 1) return texts[0];
    const out: string[] = [];
    picked.forEach((r, i) => {
      out.push(`| ${r.cells.join(" | ")} |`);
      if (r.head && i < picked.length - 1 && !picked[i + 1].head) out.push(`|${" --- |".repeat(r.cells.length)}`);
    });
    return out.join("\n");
  }
}

/** The text of `range` that belongs to turns of a conversation; "" when it holds none. */
export function turnText(range: Range): string {
  const common = range.commonAncestorContainer;
  const near = isElement(common) ? common : common.parentElement;
  if (!near || near.closest(CHROME)) return "";
  if (near.closest(TURN)) {
    const top = near.closest(".katex") ?? common;
    return new Reader(range, top).read(top);
  }
  return Array.from(near.querySelectorAll(TURN))
    .filter((t) => range.intersectsNode(t) && !t.parentElement?.closest(TURN))
    .map((t) => new Reader(range, t).read(t).replace(/^\n+|\s+$/g, ""))
    .filter((t) => t !== "")
    .join("\n\n");
}
