// @vitest-environment jsdom
// FILEVIEW - a text with its numbers and colours: it stays the same text, and every colour reads in every theme.
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { contrastRatio } from "../convview/convTheme";
import { PART_LINES, partsOf, SourceText } from "./SourceText";
import { colour, WORK_MS, type Piece } from "./sourceColours";
import type { Lang } from "./fileLanguage";

beforeAll(async () => {
  await import("./sourceColours");
}, 60_000);
afterEach(cleanup);

const paint = (lang: Lang, text: string): Promise<Piece[][]> => new Promise((r) => void colour(lang, text, (p) => r(p(0, text.length))));
/** The classes of the pieces with these words in them. */
const classesOf = (lines: Piece[][], word: string): string[] => lines.flat().filter(([t]) => t.includes(word)).map(([, c]) => c);

describe("colour", () => {
  it.each<[Lang, string, string, string]>([
    ["toml", '# why\nname = "kb"\n', "why", "kb-syn-comment"],
    ["toml", 'name = "kb"\n', '"kb"', "kb-syn-string"],
    ["ini", "[Unit]\nAfter=x\n", "Unit", "kb-syn-type"],
    ["ini", "[Unit]\nAfter=x\n", "After", "kb-syn-property"],
    ["yaml", "name: kb\n", "name", "kb-syn-property"],
    ["json", '{"a": "b", "n": 12}', '"a"', "kb-syn-property"],
    ["json", '{"a": "b", "n": 12}', '"b"', "kb-syn-string"],
    ["json", '{"a": "b", "n": 12}', "12", "kb-syn-number"],
    ["rust", "// c\nfn main() {}\n", "fn", "kb-syn-keyword"],
    ["python", "def f():\n  return 1\n", "return", "kb-syn-keyword"],
    ["shell", "if true; then echo; fi # c\n", "# c", "kb-syn-comment"],
    ["ts", "const a: number = 1; // c", "// c", "kb-syn-comment"],
    ["css", "a { color: red; } /* c */", "/* c */", "kb-syn-comment"],
    ["html", "<p>x</p><script>const y = 1</script>", "const", "kb-syn-keyword"],
    ["docker", "FROM alpine\n", "FROM", "kb-syn-keyword"],
    ["sql", "SELECT 1", "SELECT", "kb-syn-keyword"],
    ["diff", "-old\n+new\n", "+new", "kb-syn-string"],
  ])("%s: %j, %s", async (lang, text, word, cls) => {
    expect(classesOf(await paint(lang, text), word)).toContain(cls);
  });

  it.each<Lang>(["c", "cpp", "csharp", "docker", "go", "ini", "java", "js", "kotlin", "lua", "nginx", "ruby", "shell", "tsx", "xml", "yaml"])("%s: the pieces are the text", async (lang) => {
    const text = "a = 'b' { <c d=\"e\"> }\n\n# f\n";
    expect((await paint(lang, text)).map((l) => l.map(([t]) => t).join("")).join("\n")).toBe(text);
  });
});

describe("colour, on a file made to hold it up", () => {
  // The modes need the square of a word's length: without the limit this is most of a minute in one step.
  it("a very long line stays in one colour, the next one has its own", async () => {
    const lines = await paint("c", `${"a".repeat(200_000)}\nint x; // why\n`);
    expect(lines[0].map(([, cls]) => cls)).toEqual([""]);
    expect(classesOf(lines, "// why")).toEqual(["kb-syn-comment"]);
  });

  it("gives up what takes too long", () => {
    vi.useFakeTimers();
    try {
      let now = 0;
      vi.spyOn(performance, "now").mockImplementation(() => (now += 500));
      const done = vi.fn();
      colour("ts", "const a = 1;\n".repeat(500), done);
      vi.runAllTimers();
      expect(done).not.toHaveBeenCalled();
      expect(now).toBeLessThan(WORK_MS * 3);
    } finally {
      vi.restoreAllMocks();
      vi.useRealTimers();
    }
  });
});

describe("SourceText", () => {
  it("the numbers are beside the text, not in it; the colours change no letter", async () => {
    const text = 'a = 1\n\n# <b>c</b>\n';
    const { container } = render(<SourceText name="a.toml" text={text} wrap />);
    const box = screen.getByTestId("see-source");
    expect(box.textContent).toBe(text);
    expect([...container.querySelectorAll("[data-n]")].map((e) => e.getAttribute("data-n"))).toEqual(["1", "2", "3"]);
    await waitFor(() => expect(container.querySelector(".kb-syn-comment")?.textContent).toBe("# <b>c</b>"));
    expect(box.textContent).toBe(text);
    expect(container.querySelector("b")).toBeNull();
  });

  it("a text in no known language stays in one colour", () => {
    const { container } = render(<SourceText name="a.xyz" text="if x" wrap={false} />);
    expect(container.querySelector("[class^='kb-syn']")).toBeNull();
    expect(screen.getByTestId("see-source").textContent).toBe("if x");
  });

  it("parts join without a gap, and each knows its first line", () => {
    for (const end of ["", "\n"]) {
      const text = Array.from({ length: PART_LINES * 2 + 5 }, (_, i) => `line ${i}`).join("\n") + end;
      const parts = partsOf(text);
      expect(parts.map((p) => p.first)).toEqual([1, PART_LINES + 1, PART_LINES * 2 + 1]);
      expect(parts.map((p) => text.slice(p.from, p.to)).join("")).toBe(text);
      expect(parts.at(-1)?.lines).toHaveLength(5);
    }
  });
});

// The stylesheets, read as text.
const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const read = (rel: string): string => nodeFs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

describe("the colours of the code", () => {
  const css = read("./sourceText.css");
  const themes = [...read("../../../../ui/src/themes/themes.gen.css").matchAll(/html:root\[data-kbc-theme="([^"]+)"\] \{([\s\S]*?)\n\}/g)];
  const roles = [...new Set([...css.matchAll(/color: var\((--[\w-]+)\)/g)].map((m) => m[1]))];

  it("are the roles of the theme, a class for each", () => {
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|rgb|hsl/i);
    const used = [...read("./sourceColours.ts").matchAll(/class: "([\w-]+)"/g)].map((m) => m[1]);
    for (const cls of used) expect(css).toContain(`.${cls} {`);
    expect(roles.length).toBeGreaterThan(10);
    expect(themes.length).toBeGreaterThan(5);
  });

  it.each(themes.map((m) => [m[1], m[2]] as const))("%s: each is at least 4.5:1 on the layer", (_id, block) => {
    const token = (name: string): string => new RegExp(`\\s${name}:\\s*([^;]+);`).exec(block)?.[1] ?? "";
    for (const role of roles) expect(contrastRatio(token(role), token("--bg-panel")), role).toBeGreaterThanOrEqual(4.5);
  });
});
