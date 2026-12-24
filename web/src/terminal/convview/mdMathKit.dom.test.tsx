// @vitest-environment jsdom
// CVRICH1 - the real math kit behind react-markdown: formulas render as KaTeX, prose keeps its
// dollars, a broken formula shows its source, and no TeX command can mint a link.

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { __setMathKit, ensureMath, mathEpoch, mathKit, normalizeMathDelims } from "./mdMath";
import { kit } from "./mdMathKit";

// Node's fs without Node typings (same trick as components/chrome/Header.dom.test.tsx).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};

function md(text: string): HTMLElement {
  return render(
    <Markdown remarkPlugins={[remarkGfm, ...kit.remarkPlugins]} rehypePlugins={kit.rehypePlugins}>
      {text}
    </Markdown>,
  ).container;
}

afterEach(() => {
  cleanup();
  __setMathKit(null);
});

describe("the math kit", () => {
  it("renders a dollar formula inline", () => {
    const box = md("so $x^2$ holds");
    expect(box.querySelector("p .katex")).not.toBeNull();
    expect(box.querySelector(".katex-display")).toBeNull();
  });

  // A second katex copy under rehype-katex would print class names this stylesheet does not know.
  it("prints class names that the imported stylesheet styles", () => {
    const base = md("so $x^2$ holds").querySelector(".katex-html > span")?.classList[0];
    expect(base).toBeTruthy();
    expect(fs.readFileSync("node_modules/katex/dist/katex.min.css", "utf8")).toContain(`.katex .${base}{`);
  });

  it("leaves shell names and prices as the text that was typed", () => {
    for (const text of ["set $HOME$ first", "costs $5 and $10", "from $5-$10 a seat"]) {
      const box = md(text);
      expect(box.querySelector(".katex")).toBeNull();
      expect(box.textContent).toBe(text);
      cleanup();
    }
  });

  it("keeps inline code and emphasis between two prices", () => {
    const box = md("pay $5, run `npm i` and **wait**, then $10");
    expect(box.querySelector(".katex")).toBeNull();
    expect(box.querySelector("code")?.textContent).toBe("npm i");
    expect(box.querySelector("strong")?.textContent).toBe("wait");
    expect(box.textContent).toBe("pay $5, run npm i and wait, then $10");
  });

  it("renders a $$ block and a math fence as display math", () => {
    expect(md("before\n\n$$\nE = mc^2\n$$\n\nafter").querySelector(".katex-display")).not.toBeNull();
    const fenced = md("```math\n\\int_0^1 x\\,dx\n```");
    expect(fenced.querySelector(".katex-display")).not.toBeNull();
    expect(fenced.querySelector("pre")).toBeNull();
  });

  it("renders the backslash delimiters once they are normalized", () => {
    expect(md(normalizeMathDelims("so \\(a+b\\) holds")).querySelector("p .katex")).not.toBeNull();
    const list = md(normalizeMathDelims("1. First:\n   \\[\n   x = \\frac{a}{b}\n   \\]\n2. Then"));
    expect(list.querySelectorAll("ol")).toHaveLength(1);
    expect(list.querySelectorAll("li")).toHaveLength(2);
    expect(list.querySelector("li .katex-display")).not.toBeNull();
  });

  it("shows a formula KaTeX cannot parse as its source, with the error as its title", () => {
    const bad = md("so $\\frac{a}$ breaks").querySelector(".katex-error");
    expect(bad?.textContent).toBe("\\frac{a}");
    expect(bad?.getAttribute("title")).toMatch(/KaTeX parse error/);
  });

  it("never turns a TeX command into a link or an image", () => {
    const box = md("$\\href{https://evil.example/}{x}$ and $\\url{https://evil.example/}$ and $\\includegraphics{https://evil.example/a.png}$");
    expect(box.querySelector("a, img, [href], [src]")).toBeNull();
  });
});

describe("ensureMath", () => {
  it("loads the kit chunk and moves the epoch", async () => {
    expect(mathKit()).toBeNull();
    expect(mathEpoch()).toBe(0);
    ensureMath();
    await vi.waitFor(() => expect(mathKit()).toBe(kit));
    expect(mathEpoch()).toBe(1);
  });
});
