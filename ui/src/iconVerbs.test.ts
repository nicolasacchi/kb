import { describe, expect, it } from "vitest";
import { Icon } from "./icons";
import { ICON_VERBS, SHARED_WITH_WORD, iconFor, type IconVerb } from "./iconVerbs";

const entries = Object.entries(ICON_VERBS) as [IconVerb, string][];

describe("ui/iconVerbs", () => {
  it("every value is a real Icon key", () => {
    for (const [verb, icon] of entries) expect(Object.keys(Icon), verb).toContain(icon);
  });

  it("no icon stands for two verbs unless the pair is on the sharedWithWord list", () => {
    const byIcon = new Map<string, IconVerb[]>();
    for (const [verb, icon] of entries) byIcon.set(icon, [...(byIcon.get(icon) ?? []), verb]);
    for (const [icon, verbs] of byIcon) {
      if (verbs.length < 2) continue;
      const allowed = (SHARED_WITH_WORD as Record<string, readonly string[] | undefined>)[icon];
      expect(allowed, `${icon} is shared by ${verbs.join(", ")} but is not on the list`).toBeDefined();
      expect([...verbs].sort(), icon).toEqual([...allowed!].sort());
    }
  });

  it("every sharedWithWord entry names real verbs that really use that icon", () => {
    for (const [icon, verbs] of Object.entries(SHARED_WITH_WORD)) {
      expect(Object.keys(Icon)).toContain(icon);
      for (const v of verbs!) expect(ICON_VERBS[v], `${v} -> ${icon}`).toBe(icon);
    }
  });

  it("gives each collision of the first draft its own glyph", () => {
    expect(ICON_VERBS.readerTools).toBe("Tools");
    expect(ICON_VERBS.libraryDensity).toBe("Density");
    expect(ICON_VERBS.composerFormat).toBe("Format");
    expect(ICON_VERBS.savedQueries).toBe("Bookmark");
    expect(ICON_VERBS.slateMark).toBe("Flag");
    expect(ICON_VERBS.openInTerminal).toBe("TerminalHub");
    expect(ICON_VERBS.repoHome).toBe("Home");
    expect(ICON_VERBS.readingMode).toBe("Type");
  });

  it("maps the DK-U0a desktop verbs to their own glyphs", () => {
    expect(ICON_VERBS.hideFromIndex).toBe("EyeOff");
    expect(ICON_VERBS.undo).toBe("Undo");
    expect(ICON_VERBS.panelLeft).toBe("PanelLeft");
    expect(ICON_VERBS.reviewTour).toBe("Route");
    expect(ICON_VERBS.workThis).toBe("Target");
    expect(ICON_VERBS.snapshot).toBe("Camera");
  });

  it("maps the terminal bar's own verbs to glyphs no other verb uses", () => {
    expect(ICON_VERBS.fitToWindow).toBe("FitWindow");
    expect(ICON_VERBS.expandOutput).toBe("Unfold");
    expect(ICON_VERBS.commandPalette).toBe("Commands");
    expect(ICON_VERBS.textSmaller).toBe("TextSmaller");
    expect(ICON_VERBS.textLarger).toBe("TextLarger");
    const uses = (icon: string) => entries.filter(([, i]) => i === icon).map(([v]) => v);
    expect(uses("FitWindow")).toEqual(["fitToWindow"]);
    expect(uses("Unfold")).toEqual(["expandOutput"]);
    expect(uses("Commands")).toEqual(["commandPalette"]);
    expect(uses("TextSmaller")).toEqual(["textSmaller"]);
    expect(uses("TextLarger")).toEqual(["textLarger"]);
  });

  it("iconFor reads the registry", () => {
    expect(iconFor("readerTools")).toBe("Tools");
  });
});
