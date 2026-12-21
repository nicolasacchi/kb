// CVRICH1 - the math front door: which dollar spans are TeX, the `\(..\)` / `\[..\]` rewrite,
// the guard that hands prose its dollars back, and the lazy kit's lifecycle. Content is invented.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import remarkMath from "remark-math";
import remarkParse from "remark-parse";
import { unified } from "unified";
import {
  __setMathKit,
  __setMathLoader,
  ensureMath,
  hasMathCandidate,
  looksLikeTex,
  mathEpoch,
  mathKit,
  normalizeMathDelims,
  remarkMathGuard,
  subscribeMath,
  type MathKit,
} from "./mdMath";

describe("looksLikeTex", () => {
  it.each<[string, boolean, string]>([
    ["", false, "empty"],
    [" x ", false, "padded"],
    ["5 and ", false, "the span between two prices"],
    ["a\nb", false, "two lines"],
    [`\\a${"+".repeat(199)}`, false, "201 chars, command or not"],
    [`\\a${"+".repeat(198)}`, true, "200 chars with a command"],
    ["\\alpha", true, "a TeX command"],
    ["\\frac{a}{b} \\text{ if } a & b", true, "a command wins over the char set"],
    ["\\{a, b\\}", true, "a TeX control symbol"],
    ["50%", false, "a char outside the math set"],
    ["a & b", false, "a char outside the math set"],
    ["x → y", false, "non-ASCII"],
    ["5", false, "money"],
    ["1,000.50", false, "money"],
    ["HOME", false, "an env name"],
    ["PATH_INFO", false, "an env name with underscores"],
    ["foo", false, "a word"],
    ["ab", false, "a two-letter identifier"],
    ["x", true, "a single letter"],
    ["x1", true, "a letter and digits"],
    ["X_1", true, "a letter and a numeric subscript"],
    ["ig, and on", false, "three words"],
    ["see the docs", false, "words side by side"],
    ["x^2", true, "a power"],
    ["a+b=c", true, "an equation"],
    ["O(n)", true, "big O"],
    ["O(n log n)", true, "one word among symbols"],
    ["n_i", true, "a subscript"],
    ["2n+1", true, "digits and a letter"],
    ["f'(x)", true, "a prime"],
  ])("%j -> %s (%s)", (value, want) => {
    expect(looksLikeTex(value)).toBe(want);
  });
});

describe("hasMathCandidate", () => {
  it("is true for a dollar, either backslash delimiter or a math fence", () => {
    expect(hasMathCandidate("costs $5")).toBe(true);
    expect(hasMathCandidate("so \\(x\\) holds")).toBe(true);
    expect(hasMathCandidate("then \\[x\\]")).toBe(true);
    expect(hasMathCandidate("intro\n```math\nx^2\n```")).toBe(true);
    expect(hasMathCandidate("~~~ MATH\nx^2\n~~~")).toBe(true);
  });

  it("is false for plain prose and for other fences", () => {
    expect(hasMathCandidate("plain (text) [here]")).toBe(false);
    expect(hasMathCandidate("```mathematica\nx\n```")).toBe(false);
    expect(hasMathCandidate("the word math alone")).toBe(false);
  });
});

describe("normalizeMathDelims", () => {
  it("turns \\(..\\) on one line into a dollar span, trimmed", () => {
    expect(normalizeMathDelims("so \\(x^2\\) holds")).toBe("so $x^2$ holds");
    expect(normalizeMathDelims("so \\( a+b \\) and \\(n_i\\).")).toBe("so $a+b$ and $n_i$.");
  });

  it("turns \\[..\\] into a $$ block set off by blank lines", () => {
    expect(normalizeMathDelims("a \\[x^2\\] b")).toBe("a \n\n$$\nx^2\n$$\n\nb");
  });

  it("accepts a display body that spans lines", () => {
    expect(normalizeMathDelims("\\[\nE = mc^2\n\\]")).toBe("\n$$\nE = mc^2\n$$\n");
    expect(normalizeMathDelims("so:\n\\[\na \\\\\nb\n\\]\nnext")).toBe("so:\n\n$$\na \\\\\nb\n$$\n\nnext");
  });

  it("keeps a display block inside the list item it was written in", () => {
    expect(normalizeMathDelims("1. First:\n   \\[\n   x = \\frac{a}{b}\n   \\]\n2. Then")).toBe(
      "1. First:\n   \n   $$\n   x = \\frac{a}{b}\n   $$\n\n2. Then",
    );
  });

  it("returns the same string when there is nothing to rewrite", () => {
    for (const text of [
      "plain prose with (parens) and [brackets]",
      "```tex\n\\(x^2\\)\n\\[y\\]\n```\n",
      "~~~\n\\(x^2\\)\n~~~~\nafter",
      "- ```tex\n  \\(x^2\\)\n\n  \\[y\\]\n  ```",
      "use `\\(x^2\\)` and ``a ` \\[y\\]`` here",
      "an escaped backslash: \\\\(x^2\\\\) and \\\\[y\\\\]",
      "an opener alone: \\(x^2 and \\[y",
      "one line only: \\(x^2\nand\\)",
      "a paragraph ends it: \\[x\n\ny\\]",
      "escaped brackets in prose: foo\\(\\), \\(note\\), see \\[1\\]",
      "glued to a word: f\\(x\\) and m\\[i+1\\]\\[j+1\\]",
      "- \\[x\\] a task marker, and \\[ \\] an open one",
    ]) {
      expect(normalizeMathDelims(text)).toBe(text);
    }
  });

  it("rewrites outside code and leaves the code beside it alone", () => {
    expect(normalizeMathDelims("```\n\\(a+b\\)\n```\nthen \\(a+b\\) and `\\(a+b\\)`")).toBe(
      "```\n\\(a+b\\)\n```\nthen $a+b$ and `\\(a+b\\)`",
    );
  });

  it("reads a delimiter behind an escaped backslash pair, and a TeX line break before the closer", () => {
    expect(normalizeMathDelims("\\\\\\(x^2\\)")).toBe("\\\\$x^2$");
    expect(normalizeMathDelims("\\[a \\\\\\]")).toBe("\n$$\na \\\\\n$$\n");
  });
});

interface N {
  type: string;
  value?: string;
  children?: N[];
}

const leaves = (node: N): Array<[string, string]> =>
  node.children ? node.children.flatMap(leaves) : [[node.type, node.value ?? ""]];

describe("remarkMathGuard on a hand-built tree", () => {
  it("gives prose its dollars back, keeps TeX, and leaves display math alone", () => {
    const tree: N = {
      type: "root",
      children: [
        {
          type: "paragraph",
          children: [
            { type: "text", value: "set " },
            { type: "inlineMath", value: "HOME" },
            { type: "text", value: " then " },
            { type: "inlineMath", value: "x^2" },
            { type: "text", value: " or " },
            { type: "inlineMath", value: "ig, and on" },
          ],
        },
        { type: "math", value: "HOME" },
      ],
    };
    unified().use(remarkMathGuard).runSync(tree);
    expect(leaves(tree)).toEqual([
      ["text", "set $HOME$ then "],
      ["inlineMath", "x^2"],
      ["text", " or $ig, and on$"],
      ["math", "HOME"],
    ]);
  });
});

describe("remarkMathGuard behind the math parser", () => {
  const parsed = (text: string): Array<[string, string]> => {
    const proc = unified().use(remarkParse).use(remarkMath, { singleDollarTextMath: true }).use(remarkMathGuard);
    return leaves(proc.runSync(proc.parse(text), text) as N);
  };

  it("keeps a formula as math", () => {
    expect(parsed("let $x^2$ be")).toEqual([
      ["text", "let "],
      ["inlineMath", "x^2"],
      ["text", " be"],
    ]);
    expect(parsed("$$ E = mc^2 $$")).toEqual([["inlineMath", "E = mc^2"]]);
    expect(parsed("$$\nHOME\n$$")).toEqual([["math", "HOME"]]);
  });

  it("reads prices and shell names as the text that was typed", () => {
    expect(parsed("costs $5 and $10")).toEqual([["text", "costs $5 and $10"]]);
    expect(parsed("costs $ 5 and $ 10")).toEqual([["text", "costs $ 5 and $ 10"]]);
    expect(parsed("from $5-$10 a seat")).toEqual([["text", "from $5-$10 a seat"]]);
    expect(parsed("set $HOME$ now")).toEqual([["text", "set $HOME$ now"]]);
  });

  it("keeps the Markdown between two prose dollars", () => {
    expect(parsed("pay $5, run `npm i` and **wait**, then $10")).toEqual([
      ["text", "pay $5, run "],
      ["inlineCode", "npm i"],
      ["text", " and "],
      ["text", "wait"],
      ["text", ", then $10"],
    ]);
  });
});

describe("the lazy kit", () => {
  const fake: MathKit = { remarkPlugins: [], rehypePlugins: [] };

  beforeEach(() => {
    __setMathKit(null);
  });

  afterEach(() => {
    __setMathLoader(null);
    __setMathKit(null);
    vi.restoreAllMocks();
  });

  it("has epoch 0 and no kit, then epoch 1 and the kit, and tells a subscriber once", () => {
    const onChange = vi.fn();
    const unsubscribe = subscribeMath(onChange);
    expect(mathEpoch()).toBe(0);
    expect(mathKit()).toBeNull();

    __setMathKit(fake);
    expect(mathEpoch()).toBe(1);
    expect(mathKit()).toBe(fake);
    expect(onChange).toHaveBeenCalledTimes(1);

    unsubscribe();
    __setMathKit(null);
    expect(mathEpoch()).toBe(0);
    expect(onChange).toHaveBeenCalledTimes(1);
  });

  it("loads once, and tries a failed load again no sooner than 30 s later", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    const onChange = vi.fn();
    const unsubscribe = subscribeMath(onChange);
    // Every load the module starts; its own handlers are attached before the test awaits one.
    const loads: Array<Promise<{ kit: MathKit }>> = [];
    let offline = true;
    __setMathLoader(() => {
      const load = offline ? Promise.reject(new Error("offline")) : Promise.resolve({ kit: fake });
      loads.push(load);
      return load;
    });

    ensureMath();
    ensureMath();
    expect(loads).toHaveLength(1);
    await Promise.allSettled(loads);
    expect(mathKit()).toBeNull();
    expect(onChange).not.toHaveBeenCalled();

    offline = false;
    now.mockReturnValue(1_000_000 + 29_999);
    ensureMath();
    expect(loads).toHaveLength(1);

    now.mockReturnValue(1_000_000 + 30_000);
    ensureMath();
    expect(loads).toHaveLength(2);
    await Promise.allSettled(loads);
    expect(mathKit()).toBe(fake);
    expect(mathEpoch()).toBe(1);
    expect(onChange).toHaveBeenCalledTimes(1);

    ensureMath();
    expect(loads).toHaveLength(2);
    unsubscribe();
  });
});
