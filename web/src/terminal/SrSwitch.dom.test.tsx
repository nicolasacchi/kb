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
  it("DK-TERM-A: the switch is a checkbox row of the More menu, never on the visually-hidden class", () => {
    const i = panel.indexOf('"data-testid": "kb-term-screen-reader"');
    expect(i).toBeGreaterThan(0);
    const row = panel.slice(i - 200, i + 300);
    expect(row).toContain("menuitemcheckbox");
    expect(row).toContain('"aria-checked"');
    expect(row).not.toContain("kb-term__sr");
    // The header draws no visually-hidden phase word any more (the state is a named mark).
    expect(header).not.toContain('className="kb-term__sr"');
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
