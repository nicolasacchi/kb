import { describe, expect, it, vi } from "vitest";
import { readerMoreRows, type ReaderMoreActions, type ReaderMoreState } from "./readerPhone";

const STATE: ReaderMoreState = {
  codeFontSize: 13,
  fontSizeMin: 10,
  fontSizeMax: 20,
  provenanceMode: "off",
  wrap: false,
  paramHints: true,
  lenses: false,
  sticky: true,
};

function actions(): ReaderMoreActions {
  return {
    setFontSize: vi.fn(),
    setProvenance: vi.fn(),
    setWrap: vi.fn(),
    setParamHints: vi.fn(),
    setLenses: vi.fn(),
    setSticky: vi.fn(),
  };
}

const labelOf = (r: { kind?: string; label?: string; id?: string }) => ("label" in r && r.label ? r.label : r.id);

describe("readerMoreRows", () => {
  it("lists text size, provenance, wrap, hints, lenses, sticky, then Add to set, in that order", () => {
    const rows = readerMoreRows(STATE, actions(), { addToSet: "node" });
    expect(rows.map(labelOf)).toEqual([
      "Text size",
      "Provenance",
      "Wrap lines",
      "Parameter hints",
      "Code lenses",
      "Sticky scope",
      "add-to-set",
    ]);
  });

  it("omits Add to set when there is no open file to add", () => {
    expect(readerMoreRows(STATE, actions()).map(labelOf)).not.toContain("add-to-set");
  });

  it("text size is a stepper whose buttons disable at the font-size bounds", () => {
    const at = (n: number) => {
      const r = readerMoreRows({ ...STATE, codeFontSize: n }, actions())[0];
      if (r.kind !== "stepper") throw new Error("not a stepper");
      return r;
    };
    expect(at(13).canDecrease).toBe(true);
    expect(at(13).canIncrease).toBe(true);
    expect(at(10).canDecrease).toBe(false);
    expect(at(20).canIncrease).toBe(false);
    const a = actions();
    const r = readerMoreRows(STATE, a)[0];
    if (r.kind !== "stepper") throw new Error("not a stepper");
    r.onDecrease();
    r.onIncrease();
    expect(a.setFontSize).toHaveBeenNthCalledWith(1, 12);
    expect(a.setFontSize).toHaveBeenNthCalledWith(2, 14);
    expect(r.value).toBe("13 px");
  });

  it("provenance is an off / dots / age segment carrying the current mode", () => {
    for (const mode of ["off", "dots", "age"] as const) {
      const a = actions();
      const r = readerMoreRows({ ...STATE, provenanceMode: mode }, a)[1];
      if (r.kind !== "segment") throw new Error("not a segment");
      expect(r.options.map((o) => o.value)).toEqual(["off", "dots", "age"]);
      expect(r.value).toBe(mode);
      expect(r.attrs).toEqual({ "data-kbc-provenance-mode": mode });
      r.onSelect("age");
      expect(a.setProvenance).toHaveBeenCalledWith("age");
    }
  });

  it("wrap, hints, lenses and sticky are switches that keep their e2e hooks and report the next value", () => {
    const a = actions();
    const rows = readerMoreRows(STATE, a).slice(2, 6);
    const hooks = rows.map((r) => (r.kind === "switch" ? Object.keys(r.attrs ?? {})[0] : null));
    expect(hooks).toEqual([
      "data-kbc-wrap-toggle",
      "data-kbc-param-hints-toggle",
      "data-kbc-lenses-toggle",
      "data-kbc-sticky-toggle",
    ]);
    const checked = rows.map((r) => (r.kind === "switch" ? r.checked : null));
    expect(checked).toEqual([false, true, false, true]);
    for (const r of rows) if (r.kind === "switch") r.onToggle(!r.checked);
    expect(a.setWrap).toHaveBeenCalledWith(true);
    expect(a.setParamHints).toHaveBeenCalledWith(false);
    expect(a.setLenses).toHaveBeenCalledWith(true);
    expect(a.setSticky).toHaveBeenCalledWith(false);
  });
});
