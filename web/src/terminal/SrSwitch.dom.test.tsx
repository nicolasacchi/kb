// SRLABEL — the More-menu screen-reader switch must not live on the visually-hidden class.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const css = read("./terminal.css");
const panel = read("./TerminalPanel.tsx");
const header = read("./TermHeader.tsx");

function blocks(): { sel: string; body: string }[] {
  const out: { sel: string; body: string }[] = [];
  const re = /([^{}]+)\{([^{}]*)\}/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(css))) out.push({ sel: m[1]!.trim(), body: m[2]! });
  return out;
}

describe("SRLABEL screen reader switch", () => {
  it("the label is not on the visually-hidden class; the compact phase word still is", () => {
    const i = panel.indexOf('data-testid="kb-term-screen-reader-label"');
    expect(i).toBeGreaterThan(0);
    const tag = panel.slice(panel.lastIndexOf("<label", i), i);
    expect(tag).not.toMatch(/className="kb-term__sr"/);
    expect(tag).toContain("kb-term__sr-switch");
    expect(header).toContain('<span className="kb-term__sr">{phase}</span>');
  });

  it("only the exact .kb-term__sr rule hides; the switch class never clips and is 44px on coarse pointers", () => {
    const all = blocks();
    const exact = all.filter((b) => b.sel === ".kb-term__sr");
    expect(exact.length).toBe(1);
    expect(exact[0]!.body).toContain("clip-path");
    for (const b of all) {
      if (b.sel.includes("kb-term__sr-switch")) {
        expect(b.body).not.toMatch(/clip-path|width:\s*1px|position:\s*absolute/);
      }
    }
    const coarse = all.filter((b) => b.sel.endsWith(".kb-term__sr-switch") && /min-height:\s*44px/.test(b.body));
    expect(coarse.length).toBe(1);
  });
});
