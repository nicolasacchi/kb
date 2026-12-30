// FUTERMPASTE — reading files out of a paste or a drop.

import { describe, expect, it } from "vitest";
import { dragHasFiles, droppedParts, isPicture, pastedAnyFiles, pastesNothing } from "./upload";
import { fakeDt } from "./upload.testkit";

const img = new File([new Uint8Array(4)], "a.png", { type: "image/png" });
const pdf = new File([new Uint8Array(4)], "a b.pdf", { type: "application/pdf" });

describe("isPicture", () => {
  it("is one of the four types an agent shows as a chip", () => {
    for (const type of ["image/png", "image/jpeg", "image/gif", "image/webp"]) expect(isPicture({ type }), type).toBe(true);
    for (const type of ["image/svg+xml", "text/html", "application/pdf", ""]) expect(isPicture({ type }), type).toBe(false);
  });
});

describe("the files of a paste", () => {
  it("a clipboard with files and no text is a paste of files, pictures or not", () => {
    expect(pastedAnyFiles(fakeDt({ types: ["Files"], files: [img] }))).toEqual([img]);
    expect(pastedAnyFiles(fakeDt({ types: ["Files"], files: [img, pdf] }))).toEqual([img, pdf]);
  });

  it("a browser that fills only `files` is read too", () => {
    expect(pastedAnyFiles({ types: ["Files"], files: [pdf], items: [] } as unknown as DataTransfer)).toEqual([pdf]);
  });

  it("a clipboard that also carries text is a TEXT paste (a spreadsheet cell)", () => {
    expect(pastedAnyFiles(fakeDt({ types: ["text/plain", "Files"], files: [img], text: "12.50" }))).toEqual([]);
    expect(pastedAnyFiles(fakeDt({ types: ["text/plain", "Files"], files: [img] }))).toEqual([]);
    expect(pastedAnyFiles(fakeDt({ types: ["text/plain"], text: "a.png" }))).toEqual([]);
    expect(pastedAnyFiles(null)).toEqual([]);
  });

  it.each([
    ["a path", "/work/a.png"],
    ["a name", "a.png"],
    ["an address", "file:///work/a.png\r\n"],
    ["two, percent-encoded, with an empty line", "file:///work/a.png\nfile:///work/a%20b.pdf\n\n"],
  ])("text that only names the copied files gives way to them: %s", (_what, text) => {
    expect(pastedAnyFiles(fakeDt({ types: ["text/plain", "Files"], files: [img, pdf], text }))).toEqual([img, pdf]);
  });

  it("one line that names none of them keeps it a text paste", () => {
    expect(pastedAnyFiles(fakeDt({ types: ["text/plain", "Files"], files: [img], text: "/work/a.png\nand this" }))).toEqual([]);
    expect(pastedAnyFiles(fakeDt({ types: ["text/plain", "Files"], files: [img], text: "file:///work/%zz.png" }))).toEqual([]);
  });

  it("pastesNothing: neither a file nor text", () => {
    expect(pastesNothing(fakeDt({ types: [], text: "" }))).toBe(true);
    expect(pastesNothing(fakeDt({ types: ["text/html"], text: "" }))).toBe(true);
    expect(pastesNothing(fakeDt({ types: ["text/plain"], text: "x" }))).toBe(false);
    expect(pastesNothing(fakeDt({ types: ["text/plain"] }))).toBe(false);
    expect(pastesNothing(fakeDt({ types: ["Files"], files: [img], text: "" }))).toBe(false);
    expect(pastesNothing(null)).toBe(false);
  });
});

describe("the files of a drop", () => {
  it("every file is taken; a drag of text is not one of files", () => {
    expect(droppedParts(fakeDt({ types: ["Files"], files: [img, pdf] }))).toEqual({ files: [img, pdf], folders: [] });
    expect(droppedParts({ types: ["Files"], files: [img] } as unknown as DataTransfer).files).toEqual([img]);
    expect(droppedParts(null)).toEqual({ files: [], folders: [] });
    expect(dragHasFiles(fakeDt({ types: ["Files"] }))).toBe(true);
    expect(dragHasFiles(fakeDt({ types: ["text/plain"] }))).toBe(false);
  });

  it("a folder is named and left out of the files", () => {
    const got = droppedParts(fakeDt({ types: ["Files"], files: [img], folders: ["src"] }));
    expect(got.folders).toEqual(["src"]);
    expect(got.files).toEqual([img]);
  });
});
