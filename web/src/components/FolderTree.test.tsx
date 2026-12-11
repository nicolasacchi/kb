import { afterEach, describe, expect, it, vi } from "vitest";
import { renderToString } from "react-dom/server";
import FolderTree from "./FolderTree";
import type { FolderNode } from "../api/client";

// DK-LIB-A: the chevrons are the shared icons on every viewport; a desktop row also carries a Folder icon, a phone
// row stays bare.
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

describe("FolderTree icons", () => {
  it("desktop draws the Chevron icon (no unicode glyph) and a Folder icon in each row", () => {
    const h = html();
    expect(h).not.toContain("▸");
    expect(h).not.toContain("▾");
    expect(h).toContain("<svg");
    // two top-level rows, each with the folder icon
    expect(h.match(/rail-folder-ico/g)).toHaveLength(2);
  });

  it("a phone draws the Chevron icon and no glyph, and its rows carry no Folder icon", () => {
    mobile.on = true;
    const h = html();
    expect(h).toContain("<svg");
    expect(h).not.toContain("▸");
    expect(h).not.toContain("▾");
    expect(h).not.toContain("rail-folder-ico");
  });

  it("an open branch draws ChevDown on both, and differs from the closed tree", () => {
    for (const phone of [false, true]) {
      mobile.on = phone;
      const open = renderToString(<FolderTree nodes={nodes} active="pm/sub" onSelect={() => {}} />);
      expect(open).toContain('aria-label="collapse"');
      expect(open).toContain("<svg");
      expect(open).not.toContain("▾");
      expect(open).not.toBe(html());
    }
  });
});
