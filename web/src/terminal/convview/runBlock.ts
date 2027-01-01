// RUN - the commands a code block of an answer holds. Pure.
//
// The page alone finds them: no agent is told how to write a block. What comes out is shown word for
// word in the confirm step and sent as it was shown, so nothing here may guess: a block that is ONE
// script (a heredoc, an open quote, a loop, a function) stays as it stands, byte for byte, and only
// simple one-line commands are cleaned of comments, blank lines and a leading `$ `.

import { isRefusedChar, isRunLang } from "./ConvRun";

/** The limits of the daemon (`crates/kb-server/src/terminal/runs.rs`). */
export const RUN_MAX_STEPS = 20;
const STEP_MAX_BYTES = 2000;
const ALL_MAX_BYTES = 32 * 1024;

export type RunShell = "sh" | "bash" | "zsh";

export type RunPlanRefusal = "hidden" | "covered" | "too-long" | "too-many" | "unclear";

export interface RunPlan {
  shell: RunShell;
  /** One step, byte for byte. */
  script: boolean;
  steps: string[];
  /** Why it cannot be run, or null. */
  refused: RunPlanRefusal | null;
  /** A block without a language: what each command starts with. Null where that settles nothing: no Run. */
  heads: RunHead[] | null;
}

/** The first word of a command. `bare`: it stands alone; `prose`: the words behind it read like a sentence. */
export interface RunHead {
  name: string;
  looks: "command" | "bare" | "prose";
}

export const PLAN_REFUSED_TEXT: Record<RunPlanRefusal, string> = {
  hidden: "This cannot be run: a character in it cannot be seen. Its code is shown. Ask the agent to write the command again.",
  covered:
    "kb covered a value here, because it looked like a password or a key. What is shown is not the whole command, so it cannot be run from here. Run it in a terminal.",
  "too-long": "This is too long to run here.",
  "too-many": `These are more than ${RUN_MAX_STEPS} commands. Run them in a terminal.`,
  unclear: "kb cannot tell the commands from their output here.",
};

/** What the secrets scrub of the daemon puts in place of a value (`is_marker` in `crates/kb-core/src/session_scrub.rs`). */
const COVERED = /\[masked\]|\[redacted:[a-z-]+\]/;

/** What the shell does itself: never found as a program. */
const BUILTINS: ReadonlySet<string> = new Set(
  (". : [ [[ alias bg bind break builtin cd command continue declare dirs disown echo enable eval exec exit export false fc fg getopts hash " +
    "jobs let local popd printf pushd pwd read readonly return set shift shopt source test times trap true type typeset ulimit umask unalias unset wait").split(" "),
);
const OPENS: ReadonlySet<string> = new Set(["if", "for", "while", "until", "select", "case", "{"]);
const CLOSES: ReadonlySet<string> = new Set(["fi", "done", "esac", "}"]);
/** A command follows these. */
const THEN_COMMAND: ReadonlySet<string> = new Set(["if", "while", "until", "then", "do", "else", "elif", "!", "{", "time"]);
const ASSIGNS = /^[A-Za-z_][A-Za-z0-9_]*\+?=/;
const PROMPT = /^\s*[$%] /;
/** The names the lookup takes. */
const NAME = /^(?!-)(?!\.{1,2}$)[A-Za-z0-9._+@[-]{1,64}$/;
/** Longer than the name of any program. */
const NAME_MAX_ASKED = 40;
/** A path that is a program by its form; the lookup takes names only. */
const PROGRAM_PATH = /(^|\/)s?bin\/[\w.+-]+$|^[\w./~-]*\/[\w.-]+\.sh$/;

/** Programs whose name is a word of its own: a sentence or a list may begin with it. */
const WORDS: ReadonlySet<string> = new Set(
  ("at cal clear cut date file find fold go groups head host install join kill last less link look make man more nice open paste reset screen " +
    "script sleep sort split tail test time top users wall watch what which who write yes").split(" "),
);
/** The first word of a line of Python or JavaScript, and a program where ImageMagick or a mail reader is installed. */
const KEYWORDS: ReadonlySet<string> = new Set(["import", "from"]);
/** What only a command has behind it: an option, a path, a file name, a number with its unit, a variable or a pattern. */
const LIKE_AN_ARGUMENT = /^-|\/|\w\.\w|^\d+[smhd]?$|[$*=~]/;
/** What these take, as the word behind them. */
const TAKES: Readonly<Record<string, RegExp>> = {
  go: /^(build|clean|env|fmt|generate|get|install|list|mod|run|test|tool|version|vet|work)$/,
  make: /^(all|build|check|clean|dev|dist|docs|fmt|format|install|lint|release|run|start|test|tests)$/,
};
/** No command has one of these right behind the program. */
const SENTENCE: ReadonlySet<string> = new Set("a an and are but can does for has in is it not of or should the to was were will with you your".split(" "));

/** How a command of an unmarked block reads. `first`: it begins its line; what stands behind a pipe is no sentence. */
function looksOf(name: string, args: readonly string[], first: boolean): RunHead["looks"] {
  if (args.length === 0 && !KEYWORDS.has(name)) return "bare";
  if (!first || BUILTINS.has(name)) return "command";
  if (KEYWORDS.has(name) || SENTENCE.has(args[0])) return "prose";
  if (!WORDS.has(name) || TAKES[name]?.test(args[0])) return "command";
  return args.some((a) => LIKE_AN_ARGUMENT.test(a)) ? "command" : "prose";
}

interface Scan {
  /** The commands, one for each line (a joined line is one). */
  lines: string[];
  /** A line break inside something that belongs together: this is one script. */
  script: boolean;
  /** Nothing is left open at the end. */
  complete: boolean;
  /** The first word of each command, pipes and lists included, line by line. */
  heads: RunHead[][];
}

/** Read `code` the way a shell splits it into lines. It is no parser: the runner checks the syntax. */
function scan(code: string): Scan {
  const lines: string[] = [];
  const heads: RunHead[][] = [];
  let from = 0;
  let own: Array<{ name: string; args: string[] }> = [];
  let word = "";
  let command = true;
  let target = false;
  let joins = false;
  let depth = 0;
  let cases = 0;
  /** A pattern of a `case` comes next, or its `esac`. */
  let pattern = false;
  let parens = 0;
  let script = false;
  let open = false;
  const docs: Array<{ end: string; tabs: boolean }> = [];
  const n = code.length;

  const endWord = (): void => {
    if (word === "") return;
    const w = word;
    word = "";
    joins = false;
    if (target) {
      target = false;
      return;
    }
    if (!command && !(pattern && w === "esac")) {
      own[own.length - 1]?.args.push(w);
      return;
    }
    if (ASSIGNS.test(w)) return;
    command = THEN_COMMAND.has(w);
    if (OPENS.has(w)) {
      depth += 1;
      if (w === "case") {
        cases += 1;
        pattern = true;
      }
    } else if (CLOSES.has(w)) {
      depth -= 1;
      if (w === "esac") {
        cases -= 1;
        pattern = false;
      }
    } else if (w === "function") script = true;
    else if (!command) own.push({ name: w, args: [] });
  };
  const endLine = (to: number): void => {
    lines.push(code.slice(from, to));
    heads.push(own.map(({ name, args }, i) => ({ name, looks: looksOf(name, args, i === 0) })));
    own = [];
    command = true;
    target = false;
  };

  let i = 0;
  while (i < n) {
    const c = code[i];
    if (c === "\\") {
      if (code[i + 1] !== "\n") word += code.slice(i, i + 2);
      i += 2;
    } else if (c === "'" || c === '"' || c === "`") {
      const start = i;
      i += 1;
      while (i < n && code[i] !== c) {
        if (code[i] === "\\" && c !== "'") i += 1;
        else if (code[i] === "\n") script = true;
        i += 1;
      }
      if (i >= n) open = true;
      i += 1;
      word += code.slice(start, i);
    } else if (c === "$" && code[i + 1] === "{") {
      const end = code.indexOf("}", i);
      const to = end === -1 ? n : end + 1;
      if (end === -1) open = true;
      if (code.slice(i, to).includes("\n")) script = true;
      word += code.slice(i, to);
      i = to;
    } else if (c === "#" && word === "") {
      while (i < n && code[i] !== "\n") i += 1;
    } else if (c === "\n") {
      endWord();
      i += 1;
      const wasDoc = docs.length > 0;
      for (const doc of docs.splice(0)) {
        let ended = false;
        while (i < n && !ended) {
          const nl = code.indexOf("\n", i);
          const line = code.slice(i, nl === -1 ? n : nl);
          ended = (doc.tabs ? line.replace(/^\t+/, "") : line) === doc.end;
          i = nl === -1 ? n : nl + 1;
        }
        if (!ended) open = true;
      }
      if (wasDoc || depth > 0 || parens > 0 || joins) {
        script = true;
        command = !pattern;
      } else {
        endLine(i - 1);
        from = i;
      }
    } else if (c === " " || c === "\t") {
      endWord();
      i += 1;
    } else if (c === "<" && code[i + 1] === "<" && code[i + 2] !== "<" && parens === 0) {
      endWord();
      const m = /^<<(-?)[ \t]*(\S+?)(?=[\s;&|<>()]|$)/.exec(code.slice(i, i + 200));
      if (m) docs.push({ end: m[2].replace(/['"\\]/g, ""), tabs: m[1] === "-" });
      i += m ? m[0].length : 2;
    } else if (c === "<" || c === ">") {
      // The number before it is a channel, not a command.
      if (/^\d+$/.test(word)) word = "";
      endWord();
      while (i < n && "<>&|".includes(code[i])) i += 1;
      target = true;
    } else if (c === ";" || c === "&" || c === "|") {
      endWord();
      const two = code[i + 1] === c;
      command = !(c === ";" && two);
      pattern ||= !command;
      target = false;
      joins = c === "|" || (c === "&" && two);
      i += two ? 2 : 1;
    } else if (c === "(") {
      const called = word !== "" && !word.endsWith("$") && !word.endsWith("=");
      if (called) {
        // `name()`: a function, whose body follows.
        word = "";
        script ||= !code.slice(i).match(/^\(\)[ \t]*\{[^\n]*\}/);
      }
      endWord();
      parens += 1;
      command = true;
      i += 1;
    } else if (c === ")") {
      const empty = code[i - 1] === "(";
      endWord();
      if (parens > 0) parens -= 1;
      else if (cases === 0) open = true;
      if (parens === 0) pattern = false;
      command = empty || (cases > 0 && parens === 0);
      i += 1;
    } else {
      word += c;
      i += 1;
    }
  }
  endWord();
  if (from < n) endLine(n);
  return { lines, script, complete: !open && depth === 0 && parens === 0 && !joins && docs.length === 0, heads };
}

/** A line the shell goes on reading: it ends with a backslash that is not escaped. */
const continues = (line: string): boolean => /(?:^|[^\\])(?:\\\\)*\\$/.test(line);

/** One line of a block that is no script, as it is run: joined, without its prompt mark and the blanks around it. */
function clean(line: string): string {
  const one = line.replace(/\\\n/g, "").replace(PROMPT, "");
  return (continues(one) ? one.slice(0, -1) : one).trim();
}

const isNothing = (line: string): boolean => line.trim() === "" || line.trimStart().startsWith("#");

/** A terminal's text: the lines behind a prompt are the commands, the others are what they printed. Null: unclear. */
function fromPrompts(code: string): string[] | null {
  const lines = code.split("\n");
  const out: string[] = [];
  for (let i = 0; i < lines.length; i += 1) {
    if (!PROMPT.test(lines[i])) continue;
    let text = lines[i].replace(PROMPT, "");
    while (continues(text) && i + 1 < lines.length) {
      i += 1;
      text = `${text.slice(0, -1)}${lines[i].replace(/^> /, "")}`;
    }
    if (isNothing(text)) continue;
    // What stands on the next lines belongs to it, and cannot be told from output.
    const s = scan(text);
    if (!s.complete || s.script) return null;
    out.push(clean(text));
  }
  return out;
}

const bytes = (s: string): number => new TextEncoder().encode(s).length;

function shellOf(lang: string): RunShell {
  const l = lang.toLowerCase();
  return l === "sh" || l === "zsh" ? l : "bash";
}

/** What Run would run of a block, or null when it is no block of commands. */
export function runPlan(block: string, lang: string): RunPlan | null {
  // Before anything else: a backslash joins a line only where the line break stands right behind it.
  const code = block.replace(/\r\n/g, "\n");
  const marked = isRunLang(lang);
  const session = lang.toLowerCase() === "console";
  if (!marked && !session && lang !== "") return null;
  const first = code.split("\n").find((l) => !isNothing(l));
  if (first === undefined) return null;
  const shell = shellOf(lang);
  const plan = (steps: string[], script: boolean, refused: RunPlanRefusal | null, heads: RunHead[] | null): RunPlan => ({ shell, script, steps, refused, heads });

  let steps: string[];
  let script = false;
  let heads: RunHead[] | null;
  const none: RunHead = { name: "", looks: "bare" };
  if (session || PROMPT.test(first)) {
    const found = fromPrompts(code);
    if (found === null) return marked || session ? plan([], false, "unclear", null) : null;
    steps = found;
    // The prompt says that it is one.
    heads = steps.map((s) => ({ name: scan(s).heads[0]?.[0]?.name ?? "", looks: "command" }));
  } else {
    const s = scan(code);
    script = s.script;
    if (script) {
      steps = [code];
      heads = s.complete ? s.heads.flat() : null;
    } else {
      const kept = s.lines.map((text, i) => ({ text, head: s.heads[i][0] ?? none })).filter((l) => !isNothing(l.text));
      steps = kept.map((l) => clean(l.text));
      heads = s.complete ? kept.map((l) => l.head) : null;
    }
  }
  if (steps.length === 0 || steps.every((s) => s === "")) return null;

  let refused: RunPlanRefusal | null = null;
  if (steps.some((s) => [...s].some((ch) => isRefusedChar(ch) && !(script && ch === "\n")))) refused = "hidden";
  else if (steps.some((s) => COVERED.test(s))) refused = "covered";
  else if (steps.length > RUN_MAX_STEPS) refused = "too-many";
  else if (steps.some((s) => !script && bytes(s) > STEP_MAX_BYTES) || steps.reduce((sum, s) => sum + bytes(s), 0) > ALL_MAX_BYTES) refused = "too-long";
  return plan(steps, script, refused, heads);
}

/** What the shell does itself, or only values are set (`A=1`). */
const isOwn = (h: RunHead): boolean => h.name === "" || BUILTINS.has(h.name);

/**
 * Whether `name` may be asked for: the form of a program's name, and not the one of a key or a password, which a plain
 * block may hold as well (long, or digits among letters of both cases).
 */
function isAskable(name: string): boolean {
  if (!NAME.test(name) || name.length > NAME_MAX_ASKED || name.includes("@")) return false;
  if (/[a-z]/.test(name) && /[A-Z]/.test(name) && /\d/.test(name)) return false;
  return !(name.match(/[A-Za-z0-9]{16,}/g) ?? []).some((run) => /\d/.test(run));
}

/** The words alone say no: a sentence, a list of bare words, or something that is no name of a program. */
const cannotBe = (heads: readonly RunHead[]): boolean =>
  !heads.some((h) => h.looks === "command" || PROGRAM_PATH.test(h.name)) ||
  heads.some((h) => !isOwn(h) && (h.looks === "prose" || !(PROGRAM_PATH.test(h.name) || isAskable(h.name))));

/** The names of a block without a language that only the machine can answer for: none of a block that is no commands anyway. */
export function namesToAsk(heads: readonly RunHead[]): string[] {
  if (cannotBe(heads)) return [];
  return [...new Set(heads.filter((h) => !isOwn(h) && !PROGRAM_PATH.test(h.name)).map((h) => h.name))];
}

/**
 * Whether a block without a language is commands: each one starts with something the shell does or a program of that
 * machine, at least one is a program, and it does not read like a sentence or a list. Null while a name is not answered yet.
 */
export function looksLikeCommands(heads: readonly RunHead[], known: ReadonlyMap<string, boolean>): boolean | null {
  if (cannotBe(heads)) return false;
  let programs = 0;
  let waits = false;
  for (const h of heads) {
    if (isOwn(h)) continue;
    const found = PROGRAM_PATH.test(h.name) || known.get(h.name);
    if (found === false) return false;
    if (found === undefined) waits = true;
    else programs += 1;
  }
  return waits ? null : programs > 0;
}

// ----- what is not as it looks -----

export interface RunMark {
  text: string;
  /** Show the code of this character behind it (or in its place): it cannot be seen, or looks like another one. */
  code?: string;
  /** It cannot be seen: the command is refused. */
  hidden?: true;
}

/** Dashes, quotes, slashes and full-width signs that are not the ones a shell reads. */
const LOOKS_LIKE = /[\u2010-\u2015\u2212\u2018-\u201f\u2024\u2044\u2215\u2236\uff01-\uff5e\u{1d400}-\u{1d7ff}]/u;
const OTHER_LETTER = /[\p{Script=Cyrillic}\p{Script=Greek}\p{Script=Armenian}\p{Script=Cherokee}]/u;
const LATIN = /\p{Script=Latin}/u;
/** Letters of other alphabets that are drawn as a Latin one. */
const DRAWN_LATIN = new Set("\u0430\u0435\u043e\u0440\u0441\u0443\u0445\u0456\u0458\u0455\u0501\u04bb\u051b\u051d\u0410\u0412\u0415\u041a\u041c\u041d\u041e\u0420\u0421\u0422\u0425\u0406\u0408\u0405\u0391\u0392\u0395\u0396\u0397\u0399\u039a\u039c\u039d\u039f\u03a1\u03a4\u03a5\u03a7\u03bf\u03bd");

const codeOf = (ch: string): string => `U+${(ch.codePointAt(0) as number).toString(16).toUpperCase().padStart(4, "0")}`;

/** `text` with the code of every character that cannot be seen or is not the one it looks like. */
export function markText(text: string): RunMark[] {
  const out: RunMark[] = [];
  const add = (m: RunMark): void => {
    const last = out[out.length - 1];
    if (m.code === undefined && last !== undefined && last.code === undefined) last.text += m.text;
    else out.push(m);
  };
  for (const piece of text.match(/[\p{L}\p{M}\p{N}]+|[^\p{L}\p{M}\p{N}]/gu) ?? []) {
    const letters = [...piece].filter((ch) => /\p{L}/u.test(ch));
    // A word of another alphabet is a word. One letter of it among Latin ones, or only letters that look Latin, is not.
    const strange = LATIN.test(piece) || (letters.length > 0 && letters.every((ch) => DRAWN_LATIN.has(ch)));
    for (const ch of piece) {
      if (ch !== "\n" && isRefusedChar(ch)) add({ text: "", code: codeOf(ch), hidden: true });
      else if (LOOKS_LIKE.test(ch) || (strange && OTHER_LETTER.test(ch))) add({ text: ch, code: codeOf(ch) });
      else add({ text: ch });
    }
  }
  return out;
}

/** A key of our own for the block: the same after a reload and on another device. `line`: where it stands in its text. */
export function blockKey(turnId: string, code: string, line: number): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < code.length; i += 1) h = Math.imul(h ^ code.charCodeAt(i), 0x01000193) >>> 0;
  return `${turnId.replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 90)}:${h.toString(36)}-${line}`;
}
