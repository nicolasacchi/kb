// GSPA2 - source pins for the drops: text a guest wrote never reaches a title attribute, an aria-label, the document
// title, a toast, storage or the clipboard, and the only Markdown renderer is the one in preview/, with raw HTML off.
import { describe, expect, it } from "vitest";

const here = import.meta.glob("./*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const preview = import.meta.glob("./preview/*.{ts,tsx}", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
const hooks = import.meta.glob("../../hooks/useGuestDrops.ts", { query: "?raw", import: "default", eager: true }) as Record<string, string>;
// Comments may name what the code must not do; only code is checked.
const code = (s: string): string => s.replace(/\/\*[\s\S]*?\*\//g, "").replace(/^\s*\/\/.*$/gm, "");
const dropFiles = ["./DropPanel.tsx", "./DropsWaiting.tsx", "./DropsDecided.tsx", "./GuestDropsInbox.tsx"];

describe("the drop components", () => {
  it("are all there to be checked", () => {
    for (const f of dropFiles) expect(typeof here[f], f).toBe("string");
  });

  it("give a guest-written string to no title attribute, aria-label, document title, toast, storage or clipboard", () => {
    const sources = [...dropFiles.map((f) => [f, here[f]] as const), ["useGuestDrops", Object.values(hooks)[0]] as const];
    for (const [name, raw] of sources) {
      const src = code(raw);
      expect(src, name).not.toMatch(/\btitle=\{/);
      expect(src, name).not.toMatch(/aria-label=\{/);
      expect(src, name).not.toMatch(/useDocumentTitle|document\.title/);
      expect(src, name).not.toMatch(/\btoast\b/i);
      expect(src, name).not.toMatch(/localStorage|sessionStorage|clipboard|writeText/);
      expect(src, name).not.toContain("dangerouslySetInnerHTML");
      expect(src, name).not.toContain("innerHTML");
      expect(src, name).not.toContain("react-markdown");
    }
  });
});

describe("the preview", () => {
  const src = code(Object.values(preview).join("\n"));
  it("is the one place a Markdown renderer is imported, and it takes no raw-HTML plugin", () => {
    expect(Object.keys(preview).length).toBeGreaterThan(0);
    expect(Object.values(preview).join("\n")).toContain("react-markdown");
    expect(src).not.toContain("rehype-raw");
    expect(src).not.toContain("dangerouslySetInnerHTML");
    expect(src).not.toContain("innerHTML");
  });
  it("gives a link no href and an image no src, and never a title or aria-label", () => {
    expect(src).not.toMatch(/<a\b/);
    expect(src).not.toMatch(/<img\b/);
    expect(src).not.toMatch(/\bhref=/);
    expect(src).not.toMatch(/\bsrc=/);
    expect(src).not.toMatch(/\btitle=\{|aria-label=\{/);
  });
});
