// PERMCARD - which acts of a permission question are hard to undo. A CLOSED list, read from the text alone: no guess,
// no score. What is on it is named by what it does. What is not on it gets no mark, and nothing says that it is safe:
// kb does not know that. A command is read word by word, so a name inside a quoted text or a here-document counts for
// nothing. Pure.

/** Delete, force push, change a file outside the project, publish, send. */
export type HardAct = "delete" | "force-push" | "outside" | "publish" | "send";

export const HARD_ACTS: readonly HardAct[] = ["delete", "force-push", "outside", "publish", "send"];

export const HARD_ACT_WORDS: Readonly<Record<HardAct, string>> = {
  delete: "This deletes files or data.",
  "force-push": "This replaces the history on the server (force push).",
  outside: "This changes a file outside the folder it works in.",
  publish: "This publishes something for others.",
  send: "This sends something to a server or to other people.",
};

/** One command of a line, as words; `out`: the files that `>` empties and writes. */
interface Cmd {
  words: string[];
  out: string[];
}

const SEPARATORS = new Set([";", "&", "|", "\n"]);

/** A command around the one that is being read: `outer $(inner)`. */
interface Outer {
  cmd: Cmd;
  word: string;
  into: "out" | "skip" | null;
  quote: '"' | null;
  parens: number;
  close: ")" | "`";
}

/**
 * The commands of a shell text. Quotes keep words together. `$(`...`)` and backticks hold a command of their own; the
 * one around it goes on after them, with a `$` in the place of what the inner one will say.
 */
export function shellCommands(text: string): Cmd[] {
  const cmds: Cmd[] = [];
  let cmd: Cmd = { words: [], out: [] };
  let word: string | null = null;
  /** The next word is a file that is written, or one that is only read. */
  let into: "out" | "skip" | null = null;
  let quote: '"' | "'" | null = null;
  const heredocs: string[] = [];
  const outer: Outer[] = [];
  let parens = 0;
  const endWord = (): void => {
    if (word === null) return;
    if (into === "out") cmd.out.push(word);
    else if (into === null) cmd.words.push(word);
    into = null;
    word = null;
  };
  const endCmd = (): void => {
    endWord();
    into = null;
    if (cmd.words.length > 0 || cmd.out.length > 0) cmds.push(cmd);
    cmd = { words: [], out: [] };
  };
  const enter = (close: ")" | "`"): void => {
    outer.push({ cmd, word: `${word ?? ""}$`, into, quote: quote === '"' ? '"' : null, parens, close });
    cmd = { words: [], out: [] };
    word = null;
    into = null;
    quote = null;
    parens = 0;
  };
  const leave = (): void => {
    endCmd();
    const back = outer.pop();
    if (back !== undefined) ({ cmd, word, into, quote, parens } = back);
  };
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i];
    if (quote === "'") {
      if (c === "'") quote = null;
      else word = (word ?? "") + c;
      continue;
    }
    if (c === "\\") {
      // A line that goes on in the next one.
      if (text[i + 1] === "\n") endWord();
      else word = (word ?? "") + (text[i + 1] ?? "");
      i += 1;
      continue;
    }
    if (c === "$" && text[i + 1] === "(") {
      enter(")");
      i += 1;
      continue;
    }
    if (c === "`") {
      if (outer.at(-1)?.close === "`") leave();
      else enter("`");
      continue;
    }
    if (quote === '"') {
      if (c === '"') quote = null;
      else word = (word ?? "") + c;
      continue;
    }
    if (c === "'" || c === '"') {
      quote = c;
      word = word ?? "";
      continue;
    }
    if (c === "<") {
      const doc = /^<<-?\s*(['"]?)([A-Za-z_][\w.]*)\1/.exec(text.slice(i));
      endWord();
      if (doc !== null && text[i + 2] !== "<") {
        heredocs.push(doc[2]);
        i += doc[0].length - 1;
      } else {
        while (text[i + 1] === "<") i += 1;
        into = "skip";
      }
      continue;
    }
    if (c === ">") {
      // `2>` and `&>` name a stream, not a word.
      if (word !== null && /^\d$/.test(word)) word = null;
      endWord();
      const more = text[i + 1] === ">";
      if (more || text[i + 1] === "|") i += 1;
      if (text[i + 1] === "&") {
        i += 1;
        into = "skip";
      } else into = more ? "skip" : "out";
      continue;
    }
    if (c === "&" && text[i + 1] === ">") continue;
    if (c === "(") {
      endCmd();
      parens += 1;
      continue;
    }
    if (c === ")") {
      if (parens === 0 && outer.at(-1)?.close === ")") leave();
      else {
        endCmd();
        parens = Math.max(0, parens - 1);
      }
      continue;
    }
    if (SEPARATORS.has(c)) {
      endCmd();
      if (c === "\n" && heredocs.length > 0) {
        // The body of a here-document is text. Without its end the rest is.
        for (const end of heredocs.splice(0)) {
          for (;;) {
            const stop = text.indexOf("\n", i + 1);
            const line = text.slice(i + 1, stop === -1 ? text.length : stop);
            i = stop === -1 ? text.length : stop;
            if (line.trim() === end || stop === -1) break;
          }
        }
      }
      continue;
    }
    if (c === "#" && word === null) {
      const stop = text.indexOf("\n", i);
      i = stop === -1 ? text.length : stop - 1;
      continue;
    }
    if (/\s/.test(c)) endWord();
    else word = (word ?? "") + c;
  }
  while (outer.length > 0) leave();
  endCmd();
  return cmds;
}

/** Words that run the command after them, with the flags of theirs that take a value. */
const PREFIXES: Readonly<Record<string, readonly string[]>> = {
  sudo: ["-u", "-g"],
  doas: ["-u"],
  env: ["-u"],
  nice: ["-n"],
  ionice: ["-c", "-n"],
  nohup: [],
  time: [],
  command: [],
  exec: [],
  xargs: ["-I", "-n", "-P", "-d", "-L"],
  timeout: ["-s", "-k"],
  then: [],
  do: [],
  else: [],
  if: [],
  elif: [],
  while: [],
  until: [],
  "!": [],
  "{": [],
};
const SHELLS: ReadonlySet<string> = new Set(["bash", "sh", "zsh", "dash"]);

const base = (word: string): string => word.slice(word.lastIndexOf("/") + 1);

/** The words from the program on: without `FOO=1`, `sudo -u x`, `timeout 5`. */
function program(words: readonly string[]): string[] {
  let at = 0;
  while (at < words.length) {
    if (/^[A-Za-z_]\w*=/.test(words[at])) {
      at += 1;
      continue;
    }
    const name = base(words[at]);
    if (!Object.prototype.hasOwnProperty.call(PREFIXES, name)) break;
    at += 1;
    // `command -v rm` only asks where it is.
    if (name === "command" && /^-[vV]$/.test(words[at] ?? "")) return [];
    while (at < words.length && words[at].startsWith("-")) at += PREFIXES[name].includes(words[at]) ? 2 : 1;
    if (name === "timeout") at += 1;
  }
  return words.slice(at);
}

const has = (args: readonly string[], ...flags: string[]): boolean =>
  args.some((a) => flags.some((f) => a === f || (f.startsWith("--") && a.startsWith(`${f}=`))));
/** A short flag alone or among others: `-f`, `-fd`. */
const short = (args: readonly string[], letter: string): boolean => args.some((a) => /^-[A-Za-z]+$/.test(a) && a.includes(letter));
const plain = (args: readonly string[]): string[] => args.filter((a) => !a.startsWith("-"));

function gitActs(args: readonly string[]): HardAct[] {
  // `git -C dir -c name=value <verb>`
  let at = 0;
  while (at < args.length && args[at].startsWith("-")) at += args[at] === "-C" || args[at] === "-c" ? 2 : 1;
  const [verb, ...rest] = args.slice(at);
  const out: HardAct[] = [];
  // Only says what it would do.
  if ((verb === "push" || verb === "clean" || verb === "rm") && (has(rest, "--dry-run") || short(rest, "n"))) return out;
  if (verb === "push") {
    if (has(rest, "--force", "--force-with-lease", "--mirror") || short(rest, "f") || plain(rest).some((a) => a.startsWith("+"))) out.push("force-push");
    if (has(rest, "--delete", "--prune") || short(rest, "d") || plain(rest).some((a) => a.startsWith(":"))) out.push("delete");
  }
  const drops =
    (verb === "clean" && (short(rest, "f") || has(rest, "--force"))) ||
    (verb === "reset" && has(rest, "--hard")) ||
    (verb === "checkout" && (rest.includes("--") || short(rest, "f") || has(rest, "--force") || rest.includes("."))) ||
    (verb === "restore" && !(has(rest, "--staged") && !has(rest, "--worktree"))) ||
    (verb === "branch" && (short(rest, "D") || (short(rest, "d") && short(rest, "f")))) ||
    (verb === "stash" && (rest[0] === "drop" || rest[0] === "clear")) ||
    (verb === "worktree" && rest[0] === "remove") ||
    // `--cached` leaves the file where it is.
    (verb === "rm" && !has(rest, "--cached"));
  if (drops) out.push("delete");
  return out;
}

/** The method of a request: `-X POST`, `-sXPOST`, `<long> POST`, `<long>=POST`; "" when it is not said. */
function httpMethod(args: readonly string[], long: string): string {
  const at = args.findIndex((a) => a === long || /^-[A-Za-z]*X$/.test(a));
  if (at >= 0) return (args[at + 1] ?? "").toUpperCase();
  const one = args.find((a) => a.startsWith(`${long}=`) || /^-[A-Za-z]*X[A-Za-z]+$/.test(a)) ?? "";
  return (one.startsWith("--") ? one.slice(long.length + 1) : one.slice(one.indexOf("X") + 1)).toUpperCase();
}

function ghActs(args: readonly string[]): HardAct[] {
  const [noun, verb] = plain(args.filter((_, i) => i === 0 || !/^(-R|--repo)$/.test(args[i - 1])));
  if (noun === "api") {
    const method = httpMethod(args, "--method");
    if (method === "DELETE") return ["delete"];
    const writes = method !== "" ? method !== "GET" : has(args, "-f", "-F", "--field", "--raw-field", "--input");
    return writes ? ["send"] : [];
  }
  if (verb === "delete") return ["delete"];
  if ((noun === "release" && (verb === "create" || verb === "upload")) || (noun === "pr" && verb === "merge")) return ["publish"];
  const writes = ["create", "comment", "review", "edit", "close", "reopen", "ready"];
  return (noun === "pr" || noun === "issue" || noun === "gist") && writes.includes(verb ?? "") ? ["send"] : [];
}

function curlActs(args: readonly string[]): HardAct[] {
  const method = httpMethod(args, "--request");
  if (method === "DELETE") return ["delete"];
  if (["POST", "PUT", "PATCH"].includes(method)) return ["send"];
  // With `-G` the data is a part of the address.
  if (has(args, "-G", "--get")) return [];
  const data = ["-d", "-F", "-T", "--data", "--data-raw", "--data-binary", "--data-urlencode", "--json", "--form", "--upload-file"];
  return has(args, ...data) || args.some((a) => /^-[dFT]./.test(a)) ? ["send"] : [];
}

/** `host:path`: another machine. */
const isRemote = (arg: string | undefined): boolean => arg !== undefined && /^[^/:]+:/.test(arg);

const PUBLISHERS: ReadonlySet<string> = new Set(["npm", "pnpm", "yarn", "bun", "cargo", "poetry", "uv"]);
const DELETERS: ReadonlySet<string> = new Set(["rm", "rmdir", "unlink", "shred", "dropdb"]);
const MAILERS: ReadonlySet<string> = new Set(["mail", "mailx", "sendmail", "mutt", "msmtp"]);

function commandActs(words: readonly string[]): HardAct[] {
  const [first, ...args] = program(words);
  if (first === undefined) return [];
  const name = base(first);
  if (DELETERS.has(name)) return ["delete"];
  if (MAILERS.has(name)) return ["send"];
  if (PUBLISHERS.has(name)) return plain(args)[0] === "publish" && !has(args, "--dry-run") ? ["publish"] : [];
  switch (name) {
    case "git":
      return gitActs(args);
    case "gh":
      return ghActs(args);
    case "curl":
      return curlActs(args);
    case "wget":
      return has(args, "--post-data", "--post-file") ? ["send"] : [];
    case "find":
      return args.includes("-delete") || args.some((a, i) => /^-(exec|execdir|ok)$/.test(a) && DELETERS.has(base(args[i + 1] ?? ""))) ? ["delete"] : [];
    case "scp":
      return isRemote(plain(args).at(-1)) ? ["send"] : [];
    case "rsync": {
      if (has(args, "--dry-run") || short(args, "n")) return [];
      const out: HardAct[] = args.some((a) => a.startsWith("--delete")) ? ["delete"] : [];
      return isRemote(plain(args).at(-1)) ? [...out, "send"] : out;
    }
    case "docker":
    case "podman": {
      const [a, b] = plain(args);
      if (a === "push") return ["publish"];
      return a === "rm" || a === "rmi" || b === "rm" || b === "prune" ? ["delete"] : [];
    }
    case "kubectl":
      return plain(args)[0] === "delete" ? ["delete"] : [];
    case "terraform":
    case "tofu":
      return plain(args)[0] === "destroy" ? ["delete"] : [];
    case "twine":
      return args[0] === "upload" ? ["publish"] : [];
    case "gem":
      return args[0] === "push" ? ["publish"] : [];
    default:
      return [];
  }
}

/** Absolute, `~` and `..` made plain; null where that cannot be known. */
function absolute(path: string, folder: string): string | null {
  let p = path;
  if (p === "~" || p.startsWith("~/")) {
    const home = /^(\/(?:home|Users)\/[^/]+|\/root)(?=\/|$)/.exec(folder)?.[1];
    if (home === undefined) return null;
    p = home + p.slice(1);
  }
  // `$HOME/x`, `*.txt`
  if (/[$*?]/.test(p)) return null;
  if (!p.startsWith("/")) p = `${folder}/${p}`;
  const parts: string[] = [];
  for (const part of p.split("/")) {
    if (part === "..") parts.pop();
    else if (part !== "" && part !== ".") parts.push(part);
  }
  return `/${parts.join("/")}`;
}

/** Devices and the folders for scratch files are nobody's work. */
const SCRATCH_RE = /^\/(dev|tmp|var\/tmp)\//;

/** `path` is known to be outside `folder`. */
export function isOutside(path: string, folder: string | undefined): boolean {
  if (folder === undefined || !folder.startsWith("/") || path === "") return false;
  const root = folder.replace(/\/+$/, "");
  const at = absolute(path, root);
  return at !== null && at !== root && !at.startsWith(`${root}/`) && !SCRATCH_RE.test(at);
}

function shellActs(text: string, folder: string | undefined, depth = 0): HardAct[] {
  // After a `cd` nobody knows here where a relative path leads.
  let moved = false;
  return shellCommands(text).flatMap(({ words, out }) => {
    const [first, ...args] = program(words);
    const name = first === undefined ? "" : base(first);
    const inner = SHELLS.has(name) && depth < 3 ? args[args.findIndex((a) => /^-[a-z]*c$/.test(a)) + 1] : undefined;
    const nested = inner !== undefined && args.some((a) => /^-[a-z]*c$/.test(a)) ? shellActs(inner, folder, depth + 1) : [];
    const written = [...out];
    if (name === "tee" && !short(args, "a") && !has(args, "--append")) written.push(...plain(args));
    if ((name === "cp" || name === "mv") && plain(args).length > 1) written.push(plain(args).at(-1) ?? "");
    if (name === "cd" || name === "pushd" || name === "popd") moved = true;
    const outside: HardAct[] = written.some((p) => (!moved || /^[/~]/.test(p)) && isOutside(p, folder)) ? ["outside"] : [];
    return [...commandActs(words), ...nested, ...outside];
  });
}

const WRITERS: ReadonlySet<string> = new Set(["write", "edit", "multiedit", "notebookedit"]);

/** What the name of an MCP tool says that it does: its FIRST word, so `list_releases` is no release. */
function mcpActs(name: string): HardAct[] {
  const words = name
    .replace(/([a-z])([A-Z])/g, "$1_$2")
    .toLowerCase()
    .split(/[^a-z]+/)
    .filter((w) => w !== "");
  const [verb = "", ...rest] = words;
  if (["delete", "remove", "drop", "destroy", "purge", "trash"].includes(verb)) return ["delete"];
  if (["publish", "deploy", "release", "merge"].includes(verb)) return ["publish"];
  if (["send", "post", "reply", "email", "tweet"].includes(verb)) return ["send"];
  return ["create", "add"].includes(verb) && rest.some((w) => ["comment", "message", "email", "post", "reply"].includes(w)) ? ["send"] : [];
}

export interface HardQuestion {
  tool?: string;
  /** The command, or the path of a file tool, as it is shown. */
  text?: string;
  /** The folder that the session works in, in full. */
  folder?: string;
}

/** The hard acts of a question, in the order of the list; none where nothing on the list was found. */
export function hardActs({ tool, text = "", folder }: HardQuestion): HardAct[] {
  if (tool === undefined) return [];
  const name = tool.toLowerCase();
  let found: HardAct[] = [];
  if (name === "bash") found = shellActs(text, folder);
  // More than one line: the target is not known.
  else if (WRITERS.has(name)) found = !text.includes("\n") && isOutside(text, folder) ? ["outside"] : [];
  else if (name.startsWith("mcp__")) found = mcpActs(tool.split("__").slice(2).join("_"));
  return HARD_ACTS.filter((a) => found.includes(a));
}
