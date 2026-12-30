// Where a new project goes, what its folder is called, and what is refused before
// anything is sent. Pure rules, no DOM.
import { describe, expect, it } from "vitest";
import { TermsApiError } from "../../api/terms";
import { folderRefusal } from "./foldersApi";
import { FOLDER_NAME_MAX_BYTES, folderIssue, joinFolder, placeIssue, plainFolder, splitFolder, usualPlace } from "./newFolder";

const at = (...cwds: string[]) => usualPlace(cwds.map((cwd) => ({ cwd })));

describe("where projects go", () => {
  it("is the folder most of them are in, and the first of two with as many", () => {
    expect(at("/home/me/a", "/home/me/work/b", "/home/me/work/c")).toBe("/home/me/work");
    expect(at("/home/me/a", "/home/me/work/b")).toBe("/home/me");
    expect(at("/home/me/work/b/", "/home/me/a", "/home/me/work/c")).toBe("/home/me/work");
  });

  it("is the home folder when they say nothing", () => {
    for (const none of [[], ["/home/me"], ["/home/me/", "/srv", "work/a", ""]]) expect(at(...none)).toBe("~");
  });
});

describe("the folder's name", () => {
  it.each([
    ["My garden", "my-garden"],
    ["  Città  Più Bella! ", "citta-piu-bella"],
    ["Straße & Smørrebrød", "strasse-smorrebrod"],
    ["a/b\\c", "a-b-c"],
    ["../../etc", "etc"],
    [".hidden", "hidden"],
    ["v2.0_beta", "v2.0_beta"],
    ["--help", "help"],
    ["a\u0000b\nc", "a-b-c"],
    ["庭の計画", "庭の計画"],
    // A mark that makes another letter stays.
    ["ガーデン", "ガーデン"],
    ["???", ""],
  ])("%j is %j", (name, folder) => {
    expect(plainFolder(name)).toBe(folder);
  });

  it("is bounded, never cuts a letter in two, and is one the host takes", () => {
    for (const long of ["n".repeat(300), "庭".repeat(300), `${"n".repeat(99)} more`]) {
      const folder = plainFolder(long);
      expect(new TextEncoder().encode(folder).length).toBeLessThanOrEqual(FOLDER_NAME_MAX_BYTES);
      expect(folder).not.toContain("\ufffd");
      expect(folderIssue(folder)).toBeNull();
    }
  });

  it("one that was typed is refused as the host would refuse it", () => {
    for (const bad of ["", "a/b", ".git", "-n", "a\tb", "n".repeat(101)]) expect(folderIssue(bad)).not.toBeNull();
    for (const good of ["Garden beds", "a.b", "é"]) expect(folderIssue(good)).toBeNull();
  });
});

describe("the place", () => {
  it("is absolute or in the home folder, and plain", () => {
    for (const good of ["~", "~/work", "/srv/w", "/"]) expect(placeIssue(good, "a")).toBeNull();
    for (const bad of ["", "work", "~me", "~/../x", "/w/./x", "/w\n", `/${"d".repeat(511)}`]) expect(placeIssue(bad, "a")).not.toBeNull();
  });

  it("and the name are joined and taken apart again", () => {
    expect([joinFolder("/", "a"), joinFolder("~/w", "a")]).toEqual(["/a", "~/w/a"]);
    expect(splitFolder("/w/a//")).toEqual({ parent: "/w", name: "a" });
    expect(splitFolder("/a")).toEqual({ parent: "/", name: "a" });
    expect([splitFolder("/"), splitFolder("a/b")]).toEqual([null, null]);
  });
});

describe("a refusal in plain words", () => {
  it.each([
    [409, "urn:kb:errors:terminal-runner-too-old", "terminal service must be updated"],
    [404, "urn:kb:errors:terminal-not-found", "The folder it goes in is not there."],
    [403, "urn:kb:errors:terminal-denied", "may not make a folder there"],
    [422, "urn:kb:errors:terminal-not-a-file", "Choose another name"],
    [404, "urn:kb:errors:not-found", "kb must be updated"],
    [502, "urn:kb:errors:terminal-bad-reply", "Bad Gateway: x"],
  ])("%i %s", (status, type, says) => {
    expect(folderRefusal(new TermsApiError(status, type, "Bad Gateway: x"))).toContain(says);
  });
});
