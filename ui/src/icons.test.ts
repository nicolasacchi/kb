import { createElement, type ComponentType } from "react";
import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { DEFAULT_ICON_SIZES, Icon, createIconSet } from "./icons";

const EXPECTED_NAMES = [
  "Agents",
  "Anchor",
  "Archive",
  "Arrow",
  "ArrowDown",
  "ArrowLeft",
  "ArrowUp",
  "Atlas",
  "Backspace",
  "BookOpen",
  "Bookmark",
  "Brain",
  "Branch",
  "BranchPlus",
  "Bridge",
  "Calendar",
  "Callout",
  "Camera",
  "Check",
  "ChevDown",
  "Chevron",
  "ClipboardCheck",
  "Clock",
  "Cmd",
  "Code",
  "Collapse",
  "Commands",
  "Comment",
  "Contents",
  "Contrast",
  "Copy",
  "Density",
  "Doc",
  "Dot",
  "Download",
  "Enter",
  "Entity",
  "Expand",
  "External",
  "Eye",
  "EyeOff",
  "Facts",
  "File",
  "Filter",
  "FitWindow",
  "Flag",
  "Flame",
  "Folder",
  "Fork",
  "Format",
  "Frame",
  "Graph",
  "Grid",
  "Group",
  "History",
  "Home",
  "ImageFrame",
  "Inbox",
  "Info",
  "Keyboard",
  "Layers",
  "Link",
  "List",
  "ListBullet",
  "ListOrdered",
  "Lock",
  "Mark",
  "Minus",
  "Moon",
  "More",
  "Note",
  "OpenInReader",
  "Palette",
  "Panel",
  "PanelLeft",
  "Paperclip",
  "Pause",
  "Pen",
  "Pin",
  "Play",
  "Plus",
  "Press",
  "PullRequest",
  "Question",
  "Quote",
  "Record",
  "Refresh",
  "Reply",
  "Route",
  "Scrollback",
  "Search",
  "Send",
  "Settings",
  "Share",
  "Slate",
  "Sort",
  "Spark",
  "SplitView",
  "Star",
  "Stop",
  "Sun",
  "Swap",
  "Tab",
  "Table",
  "Tag",
  "Target",
  "Tasks",
  "Terminal",
  "TerminalHub",
  "TextLarger",
  "TextSmaller",
  "ThumbDown",
  "ThumbUp",
  "Tools",
  "Trash",
  "Type",
  "Undo",
  "Unfold",
  "UnifiedView",
  "Unlink",
  "Unlock",
  "Upload",
  "User",
  "Warn",
  "Wrap",
  "Wrench",
  "X",
];

describe("ui/icons", () => {
  it("exports exactly the expected, sorted set of icon names", () => {
    expect(Object.keys(Icon).sort()).toEqual(EXPECTED_NAMES);
  });

  it("every icon renders an <svg>", () => {
    for (const [name, Glyph] of Object.entries(Icon)) {
      const html = renderToString(createElement(Glyph));
      expect(html.startsWith("<svg"), `Icon.${name} renders an svg`).toBe(true);
    }
  });

  it("forwards props to the svg (className, aria-label)", () => {
    const html = renderToString(
      createElement(Icon.Search, { className: "x", "aria-label": "find" }),
    );
    expect(html).toContain('class="x"');
    expect(html).toContain('aria-label="find"');
  });

  it("Inbox is its own tray glyph, not the hamburger List", () => {
    const html = (G: ComponentType) => renderToString(createElement(G));
    expect(html(Icon.Inbox)).not.toBe(html(Icon.List));
    expect(html(Icon.Inbox)).toContain('viewBox="0 0 16 16"');
  });

  it("TerminalHub is an svg and differs from Terminal", () => {
    const html = (G: ComponentType) => renderToString(createElement(G));
    expect(html(Icon.TerminalHub).startsWith("<svg")).toBe(true);
    expect(html(Icon.TerminalHub)).not.toBe(html(Icon.Terminal));
  });

  it("TerminalHub draws two stacked windows: a complete front rect and a back window path", () => {
    const out = renderToString(createElement(Icon.TerminalHub));
    expect(out).toContain('width="14"');
    // exactly one complete rounded window (the front one)...
    expect(out.match(/<rect /g)?.length).toBe(1);
    // ...plus the back window's visible edges, the chevron and the cursor dash.
    expect(out.match(/<path /g)?.length).toBe(3);
    expect(out).toContain("M6 4.5V2.7");
    // every coordinate stays inside the 16 grid
    for (const n of out.match(/-?\d+(?:\.\d+)?/g) ?? []) expect(Math.abs(Number(n))).toBeLessThanOrEqual(16);
  });

  it("Refresh keeps its whole arc in the box, and the arc ends in the arrowhead", () => {
    const [arc, head] = [...renderToString(createElement(Icon.Refresh)).matchAll(/ d="([^"]*)"/g)].map((m) => m[1] ?? "");
    const m = /^M([\d.]+) ([\d.]+)A([\d.]+) \3 0 ([01]) ([01]) ([\d.]+) ([\d.]+)L([\d.]+) ([\d.]+)$/.exec(arc ?? "");
    expect(m, arc).not.toBeNull();
    const [x1, y1, r, large, sweep, x2, y2, tipX, tipY] = (m ?? []).slice(1).map(Number) as [number, number, number, number, number, number, number, number, number];
    // The centre the two flags pick, of the two circles of radius r through both points (SVG 1.1, F.6.5).
    const [dx, dy] = [(x1 - x2) / 2, (y1 - y2) / 2];
    const k = (large === sweep ? -1 : 1) * Math.sqrt(r * r / (dx * dx + dy * dy) - 1);
    const [cx, cy] = [k * dy + (x1 + x2) / 2, -k * dx + (y1 + y2) / 2];
    for (const c of [cx, cy]) {
      expect(c - r - 0.7).toBeGreaterThanOrEqual(0);
      expect(c + r + 0.7).toBeLessThanOrEqual(16);
    }
    expect(head).toBe(`M${tipX} 2.8V${tipY}H9.8`);
  });

  it("every size-table name is a real icon", () => {
    for (const name of Object.keys(DEFAULT_ICON_SIZES)) {
      expect(Object.keys(Icon)).toContain(name);
    }
  });

  it("createIconSet overrides the default size of the named icons only", () => {
    const set = createIconSet({ Search: 16, X: 12 });
    const size = (G: ComponentType) =>
      /width="(\d+)"/.exec(renderToString(createElement(G)))?.[1];
    expect(size(Icon.Search)).toBe("14");
    expect(size(set.Search)).toBe("16");
    expect(size(Icon.X)).toBe("14");
    expect(size(set.X)).toBe("12");
    expect(size(set.Grid)).toBe(size(Icon.Grid));
  });

  describe("PHUI0 and PH2 glyphs", () => {
    // PH2-0A: Bookmark already existed and was skipped; the other 20 are new.
    const PH2_NEW = [
      "Filter", "Sort", "Home", "Lock", "Unlock", "Tag", "Reply", "Quote", "ListBullet", "ListOrdered",
      "Callout", "Wrap", "Calendar", "Archive", "Question", "Contents", "Tools", "Density", "Format", "Flag",
    ];
    const PHUI0_NEW = ["ArrowUp", "ArrowDown", "Backspace", "Enter", "Tab", "Send", "Keyboard", "Frame", "Minus", "Stop", "Upload", "User", "Wrench", "Info", "Scrollback"];
    const DK_NEW = ["EyeOff", "Undo", "PanelLeft", "Route", "Target", "Camera"];
    // TERMUI: the terminal title bar's Fit to window, Expand output, Commands and the two text sizes.
    const TERM_NEW = ["FitWindow", "Unfold", "Commands", "TextSmaller", "TextLarger"];
    const NEW = [...PHUI0_NEW, ...PH2_NEW, ...DK_NEW, ...TERM_NEW];
    const html = (G: ComponentType) => renderToString(createElement(G));

    it("each new name renders an svg and has a size entry", () => {
      for (const name of NEW) {
        expect(html((Icon as Record<string, ComponentType>)[name]).startsWith("<svg"), name).toBe(true);
        expect(Object.keys(DEFAULT_ICON_SIZES), name).toContain(name);
      }
    });

    it("each new glyph keeps every coordinate inside 0..16", () => {
      const ARGS: Record<string, number> = { m: 2, l: 2, h: 1, v: 1, a: 7, c: 6, s: 4, q: 4, t: 2, z: 0 };
      const inside = (v: number, what: string) => expect(v >= 0 && v <= 16, what).toBe(true);
      for (const name of NEW) {
        const out = html((Icon as Record<string, ComponentType>)[name]);
        let checked = 0;
        // Paths: walk the commands tracking the absolute pen position.
        for (const m of out.matchAll(/ d="([^"]*)"/g)) {
          let x = 0, y = 0, sx = 0, sy = 0;
          for (const seg of m[1].matchAll(/([a-zA-Z])([^a-zA-Z]*)/g)) {
            const cmd = seg[1], low = cmd.toLowerCase(), rel = cmd === low;
            const nums = (seg[2].match(/-?\d*\.?\d+/g) ?? []).map(Number);
            const n = ARGS[low];
            if (n === 0) { x = sx; y = sy; continue; }
            for (let i = 0; i + n <= nums.length; i += n) {
              const a = nums.slice(i, i + n);
              if (low === "h") x = rel ? x + a[0] : a[0];
              else if (low === "v") y = rel ? y + a[0] : a[0];
              else {
                const ex = a[n - 2], ey = a[n - 1];
                // control points of c/s/q are absolute or relative to the pen too
                for (let k = 0; low !== "a" && k < n; k += 2) {
                  inside(rel ? x + a[k] : a[k], `${name} ${m[1]} x`);
                  inside(rel ? y + a[k + 1] : a[k + 1], `${name} ${m[1]} y`);
                }
                x = rel ? x + ex : ex;
                y = rel ? y + ey : ey;
              }
              inside(x, `${name} ${m[1]} x`);
              inside(y, `${name} ${m[1]} y`);
              if (low === "m") { sx = x; sy = y; }
              checked++;
            }
          }
        }
        for (const m of out.matchAll(/<rect ([^>]*)>/g)) {
          const g = (k: string) => Number(new RegExp(`(?:^|\\s)${k}="([^"]*)"`).exec(m[1])?.[1] ?? 0);
          inside(g("x"), `${name} rect x`);
          inside(g("y"), `${name} rect y`);
          inside(g("x") + g("width"), `${name} rect x+width`);
          inside(g("y") + g("height"), `${name} rect y+height`);
          checked++;
        }
        for (const m of out.matchAll(/<circle ([^>]*)>/g)) {
          const g = (k: string) => Number(new RegExp(`(?:^|\\s)${k}="([^"]*)"`).exec(m[1])?.[1] ?? 0);
          inside(g("cx") - g("r"), `${name} circle left`);
          inside(g("cx") + g("r"), `${name} circle right`);
          inside(g("cy") - g("r"), `${name} circle top`);
          inside(g("cy") + g("r"), `${name} circle bottom`);
          checked++;
        }
        expect(checked, name).toBeGreaterThan(0);
      }
    });

    it("each new glyph renders a distinct drawing from every other icon", () => {
      const all = Object.entries(Icon).map(([name, G]) => [name, html(G)] as const);
      for (const name of NEW) {
        const mine = all.find(([n]) => n === name)![1];
        const twin = all.find(([n, out]) => n !== name && out === mine);
        expect(twin?.[0], `${name} duplicates ${twin?.[0]}`).toBeUndefined();
      }
    });
  });
});
