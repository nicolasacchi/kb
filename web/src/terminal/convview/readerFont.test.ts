import { describe, expect, it } from "vitest";
import { readerFont, READER_FONT_MAX, READER_FONT_MIN, stepReaderFont } from "./readerFont";

describe("the reader's text size", () => {
  it("is the terminal's until one is stored", () => {
    expect(readerFont(null, 13.4)).toMatchObject({ px: 13.4, shown: 13, auto: true });
    expect(readerFont(18, 13.4)).toMatchObject({ px: 18, shown: 18, auto: false });
  });

  it("a step from a terminal's size outside the limits lands on the nearest limit, and that side's button is off", () => {
    const small = readerFont(null, 7);
    expect(small).toMatchObject({ canSmaller: false, canLarger: true });
    expect(stepReaderFont(small.shown, 1)).toBe(READER_FONT_MIN);
    expect(readerFont(READER_FONT_MAX, 14)).toMatchObject({ canSmaller: true, canLarger: false });
    expect(stepReaderFont(READER_FONT_MAX, 1)).toBe(READER_FONT_MAX);
  });
});
