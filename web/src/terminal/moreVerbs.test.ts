// DK-TERM-A - the desktop More menu's verbs: one order, one icon each, End last. The phone More sheet
// (`phone/MoreSheet.tsx`) does not export its row list (PH2 owns that file and did not), so the phone's order is
// pinned here as a literal, mapped to the desktop ids. If the sheet's order changes, this test is where the two
// are reconciled on purpose.

import { describe, expect, it } from "vitest";
import { BAR_GUIDE, END_VERB, MORE_VERBS, MORE_VERB_IDS, VERBS_GROUP, VIEW_GROUP, endLabel, type MoreVerbId } from "./moreVerbs";

// The phone sheet's rows, top to bottom (MoreSheet.tsx): Fit to phone, Release grid, Font size, Edit quick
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
  it("the desktop order: Conversation, Raw terminal, Fit, Release, Commands, Find, Expand output, Full screen, then View, then End alone", () => {
    expect(MORE_VERB_IDS).toEqual([
      "conversation",
      "raw",
      "fit",
      "release",
      "commands",
      "find",
      "expand",
      "fullscreen",
      "screenReader",
      "readouts",
      "guide",
      "end",
    ]);
    expect(VERBS_GROUP.map((v) => v.id)).toEqual(["conversation", "raw", "fit", "release", "commands", "find", "expand", "fullscreen"]);
    expect(VIEW_GROUP.map((v) => v.id)).toEqual(["screenReader", "readouts", "guide"]);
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

  it("End says Remove for a stale or ended terminal and End otherwise", () => {
    expect(endLabel(false)).toBe("End");
    expect(endLabel(true)).toBe("Remove");
  });

  it("the Icon guide names the icon-only bar verbs by the words their aria-labels use", () => {
    expect(BAR_GUIDE.map((g) => g.name)).toEqual(["Terminals", "Find", "Full screen", "Panels", "More", "Close"]);
    for (const g of BAR_GUIDE) expect(g.what.length, g.name).toBeGreaterThan(8);
  });
});
