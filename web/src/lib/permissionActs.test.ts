// PERMCARD - the closed list of acts that are hard to undo: what is on it, and what only looks like it.
import { describe, expect, it } from "vitest";
import { HARD_ACTS, HARD_ACT_WORDS, hardActs, isOutside } from "./permissionActs";

const FOLDER = "/home/me/work/demo";
const bash = (text: string): string => hardActs({ tool: "Bash", text, folder: FOLDER }).join(",");

describe("a command", () => {
  it.each([
    ["rm -rf build", "delete"],
    ["sudo -u x rm y", "delete"],
    ["A=1 timeout 5 rm x", "delete"],
    ["cd /x && rm y", "delete"],
    ["echo \"$(rm x)\" done", "delete"],
    ["bash -c 'rm x'", "delete"],
    ["ls | xargs -n 1 rm", "delete"],
    ["for f in a; do rm $f; done", "delete"],
    ["find . -name x -delete", "delete"],
    ["git -C /x reset --hard", "delete"],
    ["git clean -fd", "delete"],
    ["git checkout -- a", "delete"],
    ["git branch -D old", "delete"],
    ["gh repo delete x", "delete"],
    ["curl -X DELETE https://a", "delete"],
    ["docker volume prune", "delete"],
    ["git push --force origin x", "force-push"],
    ["git push -fu origin x", "force-push"],
    ["git push --force-with-lease=x", "force-push"],
    ["git push origin +main", "force-push"],
    ["ls > /etc/x", "outside"],
    ["echo hi > ~/x", "outside"],
    ["tee /etc/hosts", "outside"],
    ["cp a ../other/b", "outside"],
    ["npm publish", "publish"],
    ["cargo publish -p x", "publish"],
    ["docker push x", "publish"],
    ["gh release create v1", "publish"],
    ["gh pr merge 3", "publish"],
    ["gh pr comment 3 --body x", "send"],
    ["curl -d x https://a", "send"],
    ["curl -XPOST https://a", "send"],
    ["scp a host:b", "send"],
    ["git push -f && rm x", "delete,force-push"],
    // What stands after a command in a command is read too: this is how a commit message is given.
    ["git commit -m \"$(cat <<'EOF'\nfix: rm it\nEOF\n)\" && git push --force", "force-push"],
    ["echo \"$(date)\" && rm x", "delete"],
    ["echo `date` && rm x", "delete"],
    ["echo $((1 + 2)); (cd a && ls); rm x", "delete"],
    ["rm $(cat list)", "delete"],
    ["while read f; do rm $f; done", "delete"],
    ["curl -sX DELETE https://a", "delete"],
    ["curl -sXPOST https://a", "send"],
    ["gh api -XDELETE repos/x", "delete"],
    ["gh -R a/b pr comment 3 --body x", "send"],
    ["cd web && ls > /etc/x", "outside"],
  ])("%s", (text, acts) => {
    expect(bash(text)).toBe(acts);
  });

  it.each([
    "echo 'rm -rf x'",
    "git commit -m \"rm it; git push --force\"",
    "cat <<EOF\nrm -rf x\nEOF\nls",
    "ls # rm x",
    "grep rm file",
    "git push origin main",
    "git checkout main",
    "git restore --staged a",
    "npm publish --dry-run",
    "npm test",
    "curl https://a",
    "scp host:a b",
    "gh pr view 3",
    "ls 2>/dev/null",
    "ls 2>&1",
    "ls > out",
    "ls >> /etc/x",
    "ls > /tmp/x",
    "cp a b",
    // It only asks, or only says what it would do.
    "command -v rm",
    "git clean -nfd",
    "git push --dry-run --force",
    "rsync -n --delete a b",
    "git rm --cached a",
    // From a folder inside the project this file is in the project.
    "cd web && ls > ../out",
    "ls > \"$(mktemp)\"",
    "git commit -m \"$(cat msg) && rm x\"",
  ])("%s is not on the list", (text) => {
    expect(bash(text)).toBe("");
  });

  it("an unknown folder gives no answer about outside", () => {
    expect(hardActs({ tool: "Bash", text: "ls > /etc/x" })).toEqual([]);
  });
});

describe("a file tool", () => {
  it("is marked for a file outside the folder of the session, on both programs; reading one is not", () => {
    for (const tool of ["Write", "Edit", "edit", "NotebookEdit"]) {
      expect(hardActs({ tool, text: "/etc/x", folder: FOLDER }), tool).toEqual(["outside"]);
      expect(hardActs({ tool, text: `${FOLDER}/src/a.ts`, folder: FOLDER }), tool).toEqual([]);
    }
    expect(hardActs({ tool: "Read", text: "/etc/x", folder: FOLDER })).toEqual([]);
  });

  it("a folder whose name only begins like the project's is another one", () => {
    expect(isOutside(`${FOLDER}-old/a`, FOLDER)).toBe(true);
    expect(isOutside(`${FOLDER}/../demo/a`, FOLDER)).toBe(false);
    expect(isOutside("src/a", FOLDER)).toBe(false);
    expect(isOutside("$HOME/a", FOLDER)).toBe(false);
  });
});

describe("a tool of an MCP server", () => {
  it.each([
    ["mcp__s__delete_page", ["delete"]],
    ["mcp__s__createComment", ["send"]],
    ["mcp__s__send-message", ["send"]],
    ["mcp__s__merge_pull_request", ["publish"]],
    ["mcp__s__list_releases", []],
    ["mcp__s__get_deleted", []],
    ["mcp__delete__get", []],
  ])("%s", (tool, acts) => {
    expect(hardActs({ tool })).toEqual(acts);
  });
});

it("every act says what it does, and none says that anything is safe", () => {
  expect(Object.keys(HARD_ACT_WORDS)).toEqual([...HARD_ACTS]);
  for (const words of Object.values(HARD_ACT_WORDS)) {
    expect(words).toMatch(/^This .*\.$/);
    expect(words).not.toMatch(/safe|danger/i);
  }
  expect(hardActs({ tool: "constructor", text: "rm x" })).toEqual([]);
});
