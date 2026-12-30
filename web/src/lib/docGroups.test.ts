import { describe, expect, it } from "vitest";
import type { DocSummary, FolderNode } from "../api/client";
import { countFolders, findFolder, folderWords, groupDocs, GROUP_SAMPLE, groupTotal } from "./docGroups";

const doc = (id: string, folder: string) => ({ id, folder }) as unknown as DocSummary;
const node = (path: string, count: number, children: FolderNode[] = []) => ({ path, count, children }) as unknown as FolderNode;
const seen = (docs: DocSummary[]) => groupDocs(docs)?.map((g) => [g.folder, g.docs.map((d) => d.id).join("")]);

describe("groupDocs", () => {
  it("makes a box per top folder, placed by its newest document, and keeps the order of the rows", () => {
    expect(seen([doc("a", "home"), doc("b", "work/x"), doc("c", ""), doc("d", "home"), doc("e", "work")])).toEqual([
      ["home", "ad"],
      ["work", "be"],
      ["", "c"],
    ]);
  });

  it("makes no box when everything is in one place", () => {
    expect(groupDocs([doc("a", ""), doc("b", "")])).toBeNull();
    expect(groupDocs([doc("a", "home"), doc("b", "home")])).toBeNull();
    expect(groupDocs([])).toBeNull();
  });

  it("opens up a folder that holds more than half of the documents, and marks its own box as exact", () => {
    const docs = [doc("a", "docs/one"), doc("b", "docs/two"), doc("c", "docs"), doc("d", "docs/one/deep"), doc("e", "home")];
    expect(seen(docs)).toEqual([
      ["docs/one", "ad"],
      ["docs/two", "b"],
      ["docs", "c"],
      ["home", "e"],
    ]);
    expect(groupDocs(docs)!.map((g) => g.exact)).toEqual([false, false, true, false]);
  });

  it("never cuts a box in two because older rows arrived", () => {
    const first = Array.from({ length: GROUP_SAMPLE }, (_, i) => doc(`f${i}`, i % 2 ? "home" : `work/${i % 4}`));
    const before = groupDocs(first)!.map((g) => g.folder);
    const later = Array.from({ length: 900 }, (_, i) => doc(`l${i}`, `work/${i % 3}`));
    const after = groupDocs([...first, ...later])!.map((g) => g.folder);
    expect(after.slice(0, before.length)).toEqual(before);
  });
});

describe("the counts", () => {
  const tree = [node("docs", 40, [node("docs/one", 25), node("docs/two", 5)]), node("home", 8)];

  it("are the rows themselves once all of them are here", () => {
    expect(groupTotal({ folder: "docs", exact: false, docs: [doc("a", "docs")] }, tree, false)).toBe(1);
  });

  it("come from the folder tree while rows are still on the server; an exact box leaves its subfolders out", () => {
    const g = (folder: string, exact: boolean) => ({ folder, exact, docs: [doc("a", folder)] });
    expect(groupTotal(g("docs", false), tree, true)).toBe(40);
    expect(groupTotal(g("docs", true), tree, true)).toBe(10);
    expect(groupTotal(g("docs/two", false), tree, true)).toBe(5);
  });

  it("are not guessed", () => {
    expect(groupTotal({ folder: "gone", exact: false, docs: [] }, tree, true)).toBeNull();
    expect(groupTotal({ folder: "", exact: false, docs: [] }, tree, true)).toBeNull();
  });

  it("findFolder, countFolders and folderWords read the same tree", () => {
    expect(findFolder(tree, "docs/two")?.count).toBe(5);
    expect(findFolder(tree, "doc")).toBeNull();
    expect(countFolders(tree)).toBe(4);
    expect(folderWords("docs/one")).toBe("docs / one");
  });
});
