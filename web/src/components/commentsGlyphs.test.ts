// DK-COMMENTS: no text-glyph button remains in the comments or versions panels, and the two CSS guards for
// the resolved row and the owned desktop sheet. Source-text pins (no jsdom; same fs trick as dkfix.source.test).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

// A glyph that used to be (part of) a button label or a status mark drawn as text.
const GLYPHS = /[⤓⤒⤢❝🏷🔒🔓⌫↗↩↺✓✎¶×●○]/u;

/** The source with `//` comments, block comments and JSX `{/* … *\/}` comments removed. */
function code(src: string): string {
  return src
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .split("\n")
    .map((l) => l.replace(/(^|\s)\/\/.*$/, ""))
    .join("\n");
}

describe("comments + versions panels carry no text glyphs", () => {
  it("CommentsPanel.tsx has none outside comments", () => {
    const hits = code(read("./CommentsPanel.tsx")).split("\n").filter((l) => GLYPHS.test(l));
    expect(hits).toEqual([]);
  });

  it("VersionsPanel.tsx keeps them only in the phone-only sourceGlyph", () => {
    const src = code(read("./VersionsPanel.tsx")).replace(/function sourceGlyph[\s\S]*?\n\}\n/, "");
    const hits = src.split("\n").filter((l) => GLYPHS.test(l));
    expect(hits).toEqual([]);
  });
});

describe("desk/comments.css", () => {
  const css = read("../styles/desk/comments.css");

  it("keeps the resolved row at full opacity", () => {
    const rule = css.match(/\.cp__row--resolved \{([^}]*)\}/);
    expect(rule, "a .cp__row--resolved rule exists").not.toBeNull();
    expect(rule![1]).toMatch(/opacity:\s*1;/);
    expect(css).not.toMatch(/opacity:\s*0?\.\d/);
  });

  it("draws the resolved mark as a real element, not generated text, and keeps a private draft's meta visible", () => {
    expect(css).not.toMatch(/content:\s*"[^"]*resolved/);
    expect(css).toMatch(/\.cp__row-resolved \{/);
    expect(css).toMatch(/\.cp__compose-meta:not\(:has\(\.cp__compose-note\.is-active/);
    // The collapse never keys on bare focus: a click that focuses a button must not move it (mousedown
    // would expand the composer and the click would miss). It applies to an EMPTY whole-artifact draft only.
    expect(css).not.toMatch(/\.cp__compose:not\(:focus-within\)/);
    expect(css).not.toMatch(/\.cp__file-scope:not\(:focus-within\)\s/);
    expect(css).toMatch(/\.cp__file-scope:not\(:focus-within\):has\(\.cm-placeholder\) \.cme__body/);
  });

  it("has no raw hex colour and no raw font-size", () => {
    expect(css.match(/#[0-9a-fA-F]{3,8}\b/g)).toBeNull();
    expect(css.match(/font-size:\s*[0-9.]+(px|rem|em)/g)).toBeNull();
  });

  it("is desktop only: every rule sits inside a min-width: 861px media query", () => {
    let rest = css.replace(/\/\*[\s\S]*?\*\//g, "");
    const open = "@media (min-width: 861px) {";
    while (rest.includes(open)) {
      const at = rest.indexOf(open);
      let depth = 0;
      let end = at + open.length - 1;
      for (let i = end; i < rest.length; i++) {
        if (rest[i] === "{") depth++;
        else if (rest[i] === "}" && --depth === 0) {
          end = i;
          break;
        }
      }
      rest = rest.slice(0, at) + rest.slice(end + 1);
    }
    expect(rest.trim()).toBe("");
  });
});
