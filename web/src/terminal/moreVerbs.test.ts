// DK-TERM-A - the desktop More menu's verbs: one order, one icon each, End last. The phone More sheet
// (`phone/MoreSheet.tsx`) does not export its row list (PH2 owns that file and did not), so the phone's order is
// pinned here as a literal, mapped to the desktop ids. If the sheet's order changes, this test is where the two
// are reconciled on purpose.

import { describe, expect, it } from "vitest";
import { Icon } from "@kb/ui/icons";
import {
  ATTACH_VERB,
  BAR_GROUPS,
  BAR_GUIDE,
  BAR_VERBS,
  CLOSE_VERB,
  END_VERB,
  FONT_RESET_VERB,
  FROM_EARLIER_VERB,
  MORE_VERBS,
  MORE_VERB_IDS,
  SLIM_AWAY,
  TO_EARLIER_VERB,
  VERBS_GROUP,
  VIEW_GROUP,
  barGroup,
  barGroups,
  barTestId,
  barVerb,
  coloursLabel,
  endLabel,
  type MoreVerbId,
} from "./moreVerbs";

// The phone sheet's rows, top to bottom (MoreSheet.tsx): Fit to phone, Release grid, Text size, Edit quick
// replies, Commands, Suggestions, host items, Full screen, Icon guide, End terminal. Only the verbs the desktop
// shares are listed, mapped to their desktop ids.
const PHONE_SHARED_ORDER: MoreVerbId[] = ["fit", "release", "commands", "fullscreen", "guide", "end"];
// The words both surfaces use for the same verb. Fit is "to window" on a desktop and "to phone" on a phone, and
// End reads "End"/"Remove" with the terminal's state, so those two are intentionally not compared.
const PHONE_LABELS: Partial<Record<MoreVerbId, string>> = {
  release: "Release grid",
  commands: "Commands",
  fullscreen: "Full screen",
  guide: "Icon guide",
};

describe("moreVerbs", () => {
  it("the desktop order: Conversation, Fit, Release, the text sizes, Commands, Change model, Find, Upload files, the earlier messages, Expand output, the two full screens, Hide bar, Move to group, the second terminal, then View, then Close and End", () => {
    expect(MORE_VERB_IDS).toEqual([
      "conversation",
      "conversationOnly",
      "fit",
      "release",
      "fontDown",
      "fontUp",
      "fontReset",
      "commands",
      "model",
      "find",
      "attach",
      "fromEarlier",
      "toEarlier",
      "expand",
      "fullscreen",
      "fullscreenWhole",
      "hideBar",
      "moveGroup",
      "beside",
      "swapSides",
      "openAs",
      "colours",
      "screenReader",
      "readouts",
      "guide",
      "close",
      "end",
    ]);
    expect(VERBS_GROUP.map((v) => v.id)).toEqual(["conversation", "fit", "release", "fontDown", "fontUp", "commands", "find", "expand", "fullscreen"]);
    expect(VIEW_GROUP.map((v) => v.id)).toEqual(["openAs", "colours", "screenReader", "readouts", "guide"]);
  });

  it("the verbs both surfaces share appear in the phone sheet's order, with the same words, and End is last on both", () => {
    const desktop = MORE_VERB_IDS.filter((id) => PHONE_SHARED_ORDER.includes(id));
    expect(desktop).toEqual(PHONE_SHARED_ORDER);
    for (const [id, label] of Object.entries(PHONE_LABELS)) {
      expect(MORE_VERBS.find((v) => v.id === id)!.label, id).toBe(label);
    }
    expect(MORE_VERB_IDS[MORE_VERB_IDS.length - 1]).toBe("end");
    expect(PHONE_SHARED_ORDER[PHONE_SHARED_ORDER.length - 1]).toBe("end");
  });

  it("every verb has a unique id and an icon; only End is destructive", () => {
    expect(new Set(MORE_VERB_IDS).size).toBe(MORE_VERB_IDS.length);
    for (const v of MORE_VERBS) expect(v.icon, v.id).toBeTruthy();
    expect(MORE_VERBS.filter((v) => v.tone === "danger").map((v) => v.id)).toEqual(["end"]);
    expect(END_VERB.tone).toBe("danger");
  });

  it("there is no Raw terminal verb: the terminal's own scroll is always the raw one", () => {
    expect(MORE_VERB_IDS as readonly string[]).not.toContain("raw");
    expect(MORE_VERBS.map((v) => v.label)).not.toContain("Raw terminal");
    expect(BAR_VERBS.map((v) => v.id as string)).not.toContain("raw");
    expect(BAR_GUIDE.map((g) => g.name)).not.toContain("Raw terminal");
  });

  it("Default text size is a row only, right after the two sizes: it has no icon in the bar", () => {
    expect(FONT_RESET_VERB).toMatchObject({ id: "fontReset", label: "Default text size" });
    expect(FONT_RESET_VERB.bar).toBeUndefined();
    expect(MORE_VERB_IDS.indexOf("fontReset")).toBe(MORE_VERB_IDS.indexOf("fontUp") + 1);
    expect(VERBS_GROUP).not.toContain(FONT_RESET_VERB);
    expect(BAR_VERBS.map((v) => v.id as string)).not.toContain("fontReset");
  });

  it("Upload files is a row only, right after Find: it has no icon in the bar", () => {
    expect(ATTACH_VERB).toMatchObject({ id: "attach", label: "Upload files", icon: "Paperclip" });
    expect(ATTACH_VERB.bar).toBeUndefined();
    expect(MORE_VERB_IDS.indexOf("attach")).toBe(MORE_VERB_IDS.indexOf("find") + 1);
    expect(BAR_VERBS.map((v) => v.id as string)).not.toContain("attach");
  });

  it("the earlier messages are rows only, after Upload files", () => {
    for (const v of [FROM_EARLIER_VERB, TO_EARLIER_VERB]) expect(v.bar).toBeUndefined();
    expect(FROM_EARLIER_VERB.label).toBe("From an earlier message...");
    expect(TO_EARLIER_VERB.label).toBe("Switch to the earlier way");
  });

  it("the Colours row says what the terminal is drawn in now", () => {
    expect(coloursLabel("light")).toBe("Colours: light");
    expect(coloursLabel("dark")).toBe("Colours: dark");
  });

  it("End says Remove for a pane reported dead and End otherwise", () => {
    expect(endLabel(false)).toBe("End");
    expect(endLabel(true)).toBe("Remove");
  });

});

describe("the title bar's icon toolbar (derived from the same list)", () => {
  it("every ACTION of the menu is a bar icon; the View settings and help stay in the menu only", () => {
    const inBar = BAR_VERBS.map((v) => v.id);
    for (const v of [...VERBS_GROUP, END_VERB]) expect(inBar, v.id).toContain(v.id);
    for (const v of VIEW_GROUP) expect(inBar, v.id).not.toContain(v.id);
  });

  it("the bar, left to right: view, grid, text, tools, window, end, then More and Close", () => {
    expect(BAR_VERBS.map((v) => v.id)).toEqual([
      "conversation",
      "fit",
      "release",
      "fontDown",
      "fontUp",
      "commands",
      "terminals",
      "find",
      "expand",
      "fullscreen",
      "panels",
      "end",
      "more",
      "close",
    ]);
    expect(BAR_GROUPS.map((g) => g.id)).toEqual(["view", "grid", "text", "tools", "window", "end", "tail"]);
    expect(BAR_GROUPS.find((g) => g.id === "text")!.label).toBe("Text");
    // Every group's icons are contiguous and the groups come in the declared order.
    const order = BAR_GROUPS.map((g) => g.id);
    const seen = BAR_VERBS.map((v) => order.indexOf(v.bar.group));
    expect(seen).toEqual([...seen].sort((a, b) => a - b));
    expect(barGroup("view").map((v) => v.id)).toEqual(["conversation"]);
    expect(barGroup("text").map((v) => v.id)).toEqual(["fontDown", "fontUp"]);
    expect(barGroup("tools").map((v) => v.id)).toEqual(["commands", "terminals", "find", "expand"]);
    expect(barGroup("tail").map((v) => v.id)).toEqual(["more", "close"]);
  });

  it("the ordinary icons fold End first and Fit last; Conversation, the switcher, Full screen and Panels only after all of them, in that order; More and Close never", () => {
    const spared = BAR_VERBS.filter((v) => v.bar.keep === 0).map((v) => v.id);
    expect(spared.sort()).toEqual(["close", "conversation", "fullscreen", "more", "panels", "terminals"]);
    const foldOrder = BAR_VERBS.filter((v) => v.bar.keep > 0)
      .sort((a, b) => b.bar.keep - a.bar.keep)
      .map((v) => v.id);
    expect(foldOrder).toEqual(["end", "expand", "release", "fontDown", "fontUp", "find", "commands", "fit"]);
    // The reader's main door outlasts every ordinary icon (a held Fit too): it folds with the last ones, and first of them.
    const lastOrder = BAR_VERBS.filter((v) => v.bar.keep === 0 && (v.bar.last ?? 0) > 0)
      .sort((a, b) => (b.bar.last ?? 0) - (a.bar.last ?? 0))
      .map((v) => v.id);
    expect(lastOrder).toEqual(["conversation", "terminals", "fullscreen", "panels"]);
    expect(BAR_VERBS.filter((v) => v.bar.keep === 0 && v.bar.last === undefined).map((v) => v.id)).toEqual(["more", "close"]);
    // Folded, it is still a row of the menu.
    expect(MORE_VERB_IDS).toContain("conversation");
    // Whatever can fold is a row of the menu, so folding never hides an action.
    for (const v of BAR_VERBS.filter((x) => x.bar.keep > 0)) expect(MORE_VERB_IDS, v.id).toContain(v.id);
  });

  it("the slim bar of full screen: Conversation, Terminals, Find, More and the way out in the corner; every other verb is a row of More", () => {
    expect(barGroups(false)).toBe(BAR_GROUPS);
    const slim = barGroups(true).flatMap((g) => barGroup(g.id).filter((v) => v.bar.full !== undefined));
    expect(slim.map((v) => v.id)).toEqual(["conversation", "terminals", "find", "more", "fullscreen"]);
    // The groups with nothing in it come last, and all are there: the header folds an icon out of them, focus and all.
    expect(barGroups(true).map((g) => g.id)).toEqual(["view", "tools", "tail", "window", "grid", "text", "end"]);
    expect(SLIM_AWAY).toEqual(["fit", "release", "fontDown", "fontUp", "commands", "expand", "panels", "end", "close"]);
    // Nothing is lost: what the slim bar does not show is a row. The side panels are not on screen there.
    for (const id of SLIM_AWAY.filter((x) => x !== "panels")) expect(MORE_VERB_IDS, id).toContain(id);
    // More and the way out never fold; the others do, Find first.
    expect(slim.filter((v) => v.bar.full!.keep === 0 && v.bar.full!.last === undefined).map((v) => v.id)).toEqual(["more", "fullscreen"]);
    expect(slim.filter((v) => v.bar.full!.keep > 0).map((v) => v.id)).toEqual(["find"]);
    expect(barVerb("conversation").bar.full!.last).toBeGreaterThan(barVerb("terminals").bar.full!.last!);
    // The way out says its word; its row of More and its accessible name say the whole of it.
    expect(barVerb("fullscreen").bar.on).toMatchObject({ label: "Exit full screen", word: "Exit" });
    expect(barVerb("close").label).toBe(CLOSE_VERB.label);
  });

  it("the two text sizes are one unit: same group, same keep, side by side; no other two foldable icons tie", () => {
    const down = barVerb("fontDown").bar;
    const up = barVerb("fontUp").bar;
    expect(down.unit).toBe("text");
    expect(up.unit).toBe("text");
    expect(down.keep).toBe(up.keep);
    expect(down.group).toBe(up.group);
    const ids = BAR_VERBS.map((v) => v.id);
    expect(ids.indexOf("fontUp")).toBe(ids.indexOf("fontDown") + 1);
    // A strict order between the steps: one keep per unit, one per icon outside a unit.
    const steps = new Map<string, number>();
    for (const v of BAR_VERBS.filter((x) => x.bar.keep > 0)) steps.set(v.bar.unit ?? v.id, v.bar.keep);
    expect(new Set(steps.values()).size).toBe(steps.size);
    expect(BAR_VERBS.filter((v) => v.bar.unit !== undefined).map((v) => v.id)).toEqual(["fontDown", "fontUp"]);
  });

  it("the Conversation icon says what it opens, in its tooltip and in the guide", () => {
    const what = "Read the session as a conversation. The prompt stays under it.";
    expect(barVerb("conversation").bar.hint).toBe(what);
    expect(BAR_GUIDE.find((g) => g.name === "Conversation")!.what).toBe(what);
  });

  it("no two icons the bar can show are the same glyph, pressed variants included", () => {
    const glyphs = BAR_VERBS.flatMap((v) => [v.icon, ...(v.bar.on ? [v.bar.on.icon] : [])]);
    expect(new Set(glyphs).size).toBe(glyphs.length);
    for (const g of glyphs) expect(Object.keys(Icon), g).toContain(g);
    // The pairs that used to be look-alikes each have a glyph of their own.
    expect(barVerb("fit").icon).not.toBe("Frame");
    expect(barVerb("expand").icon).not.toBe("Chevron");
    expect(barVerb("fontDown").icon).toBe("TextSmaller");
    expect(barVerb("fontUp").icon).toBe("TextLarger");
  });

  it("a menu row and its bar icon are one verb: the same name and the same glyph", () => {
    for (const v of BAR_VERBS) {
      const row = MORE_VERBS.find((m) => m.id === v.id);
      if (row === undefined) continue;
      expect(v.label, v.id).toBe(row.label);
      expect(v.icon, v.id).toBe(row.icon);
    }
    expect(barVerb("end").tone).toBe("danger");
  });

  it("the buttons older tests and specs know keep their test ids; a new one is kb-term-bar-<id>", () => {
    const ids = Object.fromEntries(BAR_VERBS.map((v) => [v.id, barTestId(v)]));
    expect(ids).toMatchObject({
      fit: "kb-term-fit",
      release: "kb-term-release",
      commands: "kb-term-commands-btn",
      find: "kb-term-find-toggle",
      fullscreen: "kb-term-fullscreen",
      conversation: "kb-term-bar-conversation",
      fontDown: "kb-term-bar-fontDown",
      fontUp: "kb-term-bar-fontUp",
      expand: "kb-term-bar-expand",
      end: "kb-term-bar-end",
    });
    expect(new Set(Object.values(ids)).size).toBe(BAR_VERBS.length);
  });

  it("the Icon guide lists every icon the bar can show, by the words the buttons use, and nothing else", () => {
    expect(BAR_GUIDE.map((g) => g.name)).toEqual([
      "Conversation",
      "Fit to window",
      "Release grid",
      "Smaller text",
      "Larger text",
      "Commands",
      "Terminals",
      "Find",
      "Expand output",
      "Full screen",
      "Exit full screen",
      "Panels",
      "End",
      "More",
      "Close",
    ]);
    const glyphs = BAR_VERBS.flatMap((v) => [v.icon, ...(v.bar.on ? [v.bar.on.icon] : [])]);
    expect(BAR_GUIDE.map((g) => g.icon)).toEqual(glyphs);
    for (const g of BAR_GUIDE) expect(g.what.length, g.name).toBeGreaterThan(8);
  });
});
