import { createElement, type ComponentType } from "react";
import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { Icon as Shared } from "@kb/ui/icons";
import { Icon } from "./iconSet";

const NEW = [
  "ArrowUp", "ArrowDown", "Backspace", "Enter", "Tab", "Send", "Keyboard", "Frame",
  "Minus", "Stop", "Upload", "User", "Wrench", "Info", "Scrollback",
];

// PH2-0A: the twenty glyphs added for the phone redesign (Bookmark already existed).
const PH2_NEW = [
  "Filter", "Sort", "Home", "Lock", "Unlock", "Tag", "Reply", "Quote", "ListBullet", "ListOrdered",
  "Callout", "Wrap", "Calendar", "Archive", "Question", "Contents", "Tools", "Density", "Format", "Flag",
];

// DK-U0a: the six desktop glyphs.
const DK_NEW = ["EyeOff", "Undo", "PanelLeft", "Route", "Target", "Camera"];

const size = (G: ComponentType) =>
  /width="(\d+)"/.exec(renderToString(createElement(G)))?.[1];

describe("web-code iconSet", () => {
  it("builds and carries every shared name, including the PHUI0 glyphs", () => {
    expect(Object.keys(Icon).sort()).toEqual(Object.keys(Shared).sort());
    for (const n of NEW) expect(Object.keys(Icon), n).toContain(n);
  });

  it("keeps its size overrides: Search 16, Folder 16, X 12", () => {
    expect(size(Icon.Search)).toBe("16");
    expect(size(Icon.Folder)).toBe("16");
    expect(size(Icon.X)).toBe("12");
  });

  it("new glyphs keep the shared default size", () => {
    for (const n of NEW) {
      const G = (Icon as Record<string, ComponentType>)[n];
      expect(size(G), n).toBe("14");
    }
  });

  it("carries the PH2 glyphs at the shared default size", () => {
    for (const n of [...PH2_NEW, ...DK_NEW]) {
      expect(Object.keys(Icon), n).toContain(n);
      expect(size((Icon as Record<string, ComponentType>)[n]), n).toBe("14");
    }
  });
});
