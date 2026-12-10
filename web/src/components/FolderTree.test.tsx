import { afterEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import FolderTree from "./FolderTree";
import type { FolderNode } from "../api/client";

// PHUI2 LIB: the tree's chevrons are unicode glyphs on desktop and shared icons on a phone.
const mobile = vi.hoisted(() => ({ on: false }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => mobile.on }));

const nodes = [
  { path: "pm", count: 3, children: [{ path: "pm/sub", count: 1, children: [] }] },
  { path: "ops", count: 2, children: [] },
] as unknown as FolderNode[];

const html = () => renderToString(<FolderTree nodes={nodes} active={null} onSelect={() => {}} />);

afterEach(() => {
  mobile.on = false;
});

describe("FolderTree chevrons", () => {
  it("desktop keeps the unicode glyph, byte for byte", () => {
    const h = html();
    expect(h).toContain(">▸</button>");
    expect(h).not.toContain("<svg");
  });

  it("a phone draws the shared Chevron icon and no glyph", () => {
    mobile.on = true;
    const h = html();
    expect(h).toContain("<svg");
    expect(h).not.toContain("▸");
    expect(h).not.toContain("▾");
  });

  it("an open branch on a phone draws ChevDown", () => {
    mobile.on = true;
    const open = renderToString(<FolderTree nodes={nodes} active="pm/sub" onSelect={() => {}} />);
    expect(open).toContain('aria-label="collapse"');
    expect(open).toContain("<svg");
    expect(open).not.toContain("▾");
    expect(open).not.toBe(html());
  });
});
