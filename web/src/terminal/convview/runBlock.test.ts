// RUNS - the commands a block holds: what is split, what stays one script, what is refused, and when
// a block without a language is taken for commands. Everything here is invented.

import { describe, expect, it } from "vitest";
import type { TermRun } from "../../api/generated/TermRun";
import { blockKey, looksLikeCommands, markText, namesToAsk, runPlan, RUN_MAX_STEPS, type RunHead } from "./runBlock";
import { clampGrid, guessGrid } from "./runGrid";
import { resultText, runStatus, stepMark } from "./runWords";

const steps = (code: string, lang = "bash"): string[] | null => {
  const p = runPlan(code, lang);
  return p === null || p.script ? null : p.steps;
};
const isScript = (code: string, lang = "bash"): boolean => {
  const p = runPlan(code, lang);
  // Byte for byte.
  return p !== null && p.script && p.steps.length === 1 && p.steps[0] === code;
};

describe("one line, one command", () => {
  it("two commands are two steps, in order", () => {
    expect(steps('vault create --name "Demo"\nvault grant demo --role viewer')).toEqual(['vault create --name "Demo"', "vault grant demo --role viewer"]);
  });

  it("comments and blank lines go, a hash inside a line and an apostrophe in a comment do not matter", () => {
    expect(steps("# don't skip this\n\ncd web   # it's here\nnpm test\n")).toEqual(["cd web   # it's here", "npm test"]);
    expect(steps("echo a#b\necho $#")).toEqual(["echo a#b", "echo $#"]);
  });

  it("a backslash joins the next line; an escaped one does not", () => {
    expect(steps("tool run \\\n  --quiet\nmake")).toEqual(["tool run   --quiet", "make"]);
    expect(steps("echo one\\\\\necho two")).toEqual(["echo one\\\\", "echo two"]);
    expect(steps("tool run \\")).toEqual(["tool run"]);
  });

  it("line breaks of Windows are line breaks: a backslash joins over them too", () => {
    expect(steps("terraform plan \\\r\n  -target=x\r\nls\r\n")).toEqual(["terraform plan   -target=x", "ls"]);
    expect(runPlan("for f in a; do\r\n  ls\r\ndone", "sh")).toMatchObject({ script: true, steps: ["for f in a; do\n  ls\ndone"], refused: null });
    expect(runPlan("ls\rid", "sh")?.refused).toBe("hidden");
  });

  it("what is complete on one line stays a command of its own", () => {
    const lines = ["for f in *; do echo $f; done", "if [ -f x ]; then rm x; fi", "greet() { echo hi; }", "case $x in a) echo 1;; esac", "echo $(date) > out.txt 2>&1", "cat <<< word"];
    expect(steps(lines.join("\n"))).toEqual(lines);
  });
});

describe("one script stays as it stands", () => {
  it.each([
    ["a heredoc", "cat > a.txt <<'EOF'\n# keep\n\n$ y\nEOF\necho done"],
    ["an indented heredoc", "cat <<-END\n\tone\n\tEND\nls"],
    ["an open quote", "git commit -m 'one\n\n# two'"],
    ["a heredoc inside a quote", "git commit -m \"$(cat <<'EOF'\nsay \"hi\"\nEOF\n)\""],
    ["a loop", "for f in a b; do\n  echo $f\ndone"],
    ["a test", "if true; then\n  ls\nfi"],
    ["a function", "greet() {\n  echo hi\n}\ngreet"],
    ["a pipe that goes on", "cat a |\n  sort"],
    ["a list that goes on", "make &&\n  make install"],
    ["a choice", "case $1 in\n  a) ls ;;\n  *) pwd ;;\nesac"],
    ["a group", "(\n  cd a\n  ls\n)"],
  ])("%s", (_what, code) => {
    expect(isScript(code)).toBe(true);
  });
});

describe("a block that shows a terminal", () => {
  it("the lines behind a prompt are the commands, the rest is output", () => {
    expect(steps("$ ls\nREADME.md\n$ npm test\n9 passed, don't worry", "console")).toEqual(["ls", "npm test"]);
    expect(steps("$ tool \\\n> --all\nok")).toEqual(["tool --all"]);
  });
  it("console without a prompt offers nothing; a command that runs over several lines is not guessed", () => {
    expect(runPlan("README.md\nsrc", "console")).toBeNull();
    expect(runPlan("$ cat <<EOF\n> a\n> EOF", "console")?.refused).toBe("unclear");
  });
});

describe("what is offered and refused", () => {
  it("other languages and empty blocks offer nothing", () => {
    for (const lang of ["python", "text", "json", "diff"]) expect(runPlan("ls", lang), lang).toBeNull();
    expect(runPlan("# only a comment\n\n", "sh")).toBeNull();
  });
  it("the shell is the one of the language", () => {
    expect(["sh", "zsh", "bash", "shell", "console", ""].map((l) => runPlan("$ ls", l)?.shell)).toEqual(["sh", "zsh", "bash", "bash", "bash", "bash"]);
  });
  it("a hidden character refuses, also in a script, where a line break is none", () => {
    expect(runPlan("rm -r ./a\u200b-old", "sh")?.refused).toBe("hidden");
    // The page has the text after the secrets scrub: run as it stands, the program would get the marker as its value.
    expect(runPlan("export STORE_KEY_PROVIDER=[masked]\nstore login", "sh")?.refused).toBe("covered");
    expect(runPlan("curl -H 'X-Key: [redacted:api-key]' localhost", "sh")?.refused).toBe("covered");
    expect(runPlan("cat <<EOF\nA_TOKEN=[masked]\nEOF", "sh")?.refused).toBe("covered");
    expect(runPlan("ls [mask]*", "sh")?.refused).toBeNull();
    expect(runPlan("cat <<EOF\na\u202eb\nEOF", "sh")?.refused).toBe("hidden");
    expect(runPlan("cat <<EOF\na\tb\nEOF", "sh")?.refused).toBeNull();
  });
  it("too many and too long", () => {
    expect(runPlan(Array.from({ length: RUN_MAX_STEPS }, () => "ls").join("\n"), "sh")?.refused).toBeNull();
    expect(runPlan(Array.from({ length: RUN_MAX_STEPS + 1 }, () => "ls").join("\n"), "sh")?.refused).toBe("too-many");
    expect(runPlan(`echo ${"\u00e8".repeat(1000)}`, "sh")?.refused).toBe("too-long");
  });
});

describe("a block without a language", () => {
  const known = (...names: string[]): Map<string, boolean> => new Map([...names.map((n): [string, boolean] => [n, true]), ["Error:", false], ["Name", false], ["the", false], ["to", false]]);
  const heads = (code: string): RunHead[] => runPlan(code, "")!.heads!;
  const names = (code: string): string[] => heads(code).map((h) => h.name);
  const cmds = (...all: string[]): RunHead[] => all.map((name) => ({ name, looks: "command" }));

  it("is commands when each line starts with a builtin or a program, and one is a program", () => {
    expect(names("cd web\nA=1 npm test | tee log")).toEqual(["cd", "npm"]);
    expect(namesToAsk(heads("cd web\nA=1 npm test"))).toEqual(["npm"]);
    expect(looksLikeCommands(heads("cd web\nnpm test"), known("npm"))).toBe(true);
    expect(looksLikeCommands(heads("cd web\nexport A=1"), known())).toBe(false);
    expect(looksLikeCommands(heads("./make-key.sh shop"), known())).toBe(true);
    expect(names("case $1 in\n  a) npm test ;;\n  *) pwd ;;\nesac")).toEqual(["npm", "pwd"]);
  });
  it("a table, a tree, a list of files or a message is not", () => {
    expect(looksLikeCommands(heads("Name  Size\nnpm   3"), known("npm"))).toBe(false);
    expect(looksLikeCommands(heads("src/a.ts\nsrc/b.ts"), known())).toBe(false);
    expect(looksLikeCommands(cmds("\u251c\u2500\u2500"), known())).toBe(false);
  });
  it("waits while a name is not answered", () => {
    expect(looksLikeCommands(cmds("npm", "docker"), known("npm"))).toBeNull();
  });
  it("never asks for what the lookup refuses", () => {
    for (const no of ["-x", "..", "a b", "a/b", "x".repeat(65)]) expect(namesToAsk(cmds("npm", no)), no).toEqual([]);
    expect(namesToAsk(cmds("npm", "npm", "cd", "./a/make-key.sh"))).toEqual(["npm"]);
  });
  it("never asks for a key or a password, nor for the other words beside one", () => {
    const keys = [`ghp_${"a1B2".repeat(9)}`, "hunter2-Prod@2026", "Zx9kQ2", `AKIA${"0123456789ABCDEF"}`, "0a1b2c3d4e5f60718293", "sk-proj-abc".padEnd(41, "d")];
    for (const key of keys) {
      for (const code of [key, `${key} is the key`, `npm test\n${key} x`]) {
        expect(namesToAsk(heads(code)), code).toEqual([]);
        expect(looksLikeCommands(heads(code), known("npm", key)), code).toBe(false);
      }
    }
    // A word alone may be anything.
    expect(namesToAsk(heads("hunter2"))).toEqual([]);
    for (const name of ["python3.12", "docker-compose", "x86_64-linux-gnu-gcc-13", "g++", "NetworkManager"]) expect(namesToAsk(heads(`${name} --version`))).toEqual([name]);
  });
  it.each([
    "make sure to restart the server", "file not found", "find the file first", "git\nnode\npython", "import os\nimport sys", "import React from 'react'",
    "import a from './a'", "from x import y", "time to go\nmake all", "npm is a tool", "which one is it", "go to the page",
  ])("a sentence, a list or a piece of code is not: %s", (code) => {
    const all = known(..."make file find git node python import from go npm which".split(" "));
    expect(looksLikeCommands(heads(code), all)).toBe(false);
  });
  it.each(["make test", "cd web\nmake", "find . -name '*.log'", "go build ./...", "sleep 5\nnpm test", "file a.png", "cat a.txt | sort | head", "make -j4\nmake install", "$ make"])("a command with such a word is: %s", (code) => {
    const all = known(..."make find go sleep npm file cat sort head".split(" "));
    expect(looksLikeCommands(heads(code), all)).toBe(true);
  });
});

describe("the codes", () => {
  const codes = (t: string): Array<string | undefined> => markText(t).filter((m) => m.code !== undefined).map((m) => m.code);
  it("names what cannot be seen and what looks like something else", () => {
    expect(markText("a\u200bb")).toEqual([{ text: "a" }, { text: "", code: "U+200B", hidden: true }, { text: "b" }]);
    expect(codes("c\u0430t x")).toEqual(["U+0430"]);
    expect(codes("\u0441\u0430\u0440 x")).toEqual(["U+0441", "U+0430", "U+0440"]);
    expect(codes("rm \u2013r")).toEqual(["U+2013"]);
    expect(codes("rm a\u2003b c\u1160 \u2800")).toEqual(["U+2003", "U+1160", "U+2800"]);
  });
  it("leaves words of a language alone", () => {
    expect(codes('git commit -m "perch\u00e9 \u043f\u0440\u0438\u0432\u0435\u0442"')).toEqual([]);
  });
});

describe("the key of a block", () => {
  it("is the same for the same block, another for another, and fits the daemon", () => {
    const a = blockKey("t-0a1b2c3d4e5f", "ls", 3);
    expect(blockKey("t-0a1b2c3d4e5f", "ls", 3)).toBe(a);
    expect(new Set([a, blockKey("t-0a1b2c3d4e5f", "ls", 9), blockKey("t-0a1b2c3d4e5f", "ls -a", 3), blockKey("t-1", "ls", 3)]).size).toBe(4);
    expect(blockKey(`a b/${"x".repeat(300)}`, "ls", 3)).toMatch(/^[A-Za-z0-9._:-]{1,120}$/);
  });
});

describe("the grid", () => {
  it("stays inside what the daemon takes", () => {
    expect(clampGrid(3, 1)).toEqual({ cols: 20, rows: 5 });
    expect(clampGrid(Number.NaN, 9999)).toEqual({ cols: 20, rows: 200 });
    expect(guessGrid(780, 234, 13)).toEqual({ cols: 100, rows: 13 });
  });
});

const step = (text: string, state: TermRun["steps"][number]["state"], code: number | null = null): TermRun["steps"][number] => ({ text, state, code, signal: null, started_at: null, ended_at: null });
const mk = (o: Partial<TermRun>): TermRun => ({
  run: "r1", term: "term1", block: "b", shell: "bash", script: false, cwd: "/work/shop", steps: [step("ls", "done", 0)], state: "done",
  go_on: null, password: false, still_running: false, started_at: 1, ended_at: 2, ...o,
});

describe("the words", () => {
  it("say how it ended, and where", () => {
    const failed = mk({ state: "failed", steps: [step("a", "done", 0), step("b", "failed", 2), step("c", "waiting")] });
    expect(runStatus(failed).text).toBe("Failed: it stopped at command 2 (exit code 2)");
    expect([0, 1, 2].map((i) => stepMark(failed, i)?.word)).toEqual(["done", "failed", "not run"]);
    expect(runStatus(mk({ state: "running", password: true })).text).toBe("Waiting for your password");
    expect(runStatus(mk({ state: "stopped", still_running: true })).text).toContain("still running");
    expect(runStatus(mk({ state: "stopped" })).text).toBe("Stopped");
    expect(runStatus(mk({ state: "later" as "running" })).text).toBe("Running");
  });
  it("the text for the agent has the end of the output only", () => {
    expect(resultText(mk({}), { text: "$ ls\na\n", cut: false }, 200)).toBe("I ran this. Done.\n$ ls\na");
    expect(resultText(mk({}), { text: "1\n2\n3\n", cut: false }, 2)).toBe("I ran this. Done. This is the end of the output:\n2\n3");
    expect(resultText(mk({}), { text: "", cut: false }, 2)).toBe("I ran this. Done. It printed nothing.");
  });
});
