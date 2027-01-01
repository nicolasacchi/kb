// The language a text is coloured in, by its name, or by what it says where the name says nothing. Pure: the parsers
// are in `sourceColours.ts`, a chunk that is loaded with the first file.

import { endingOf } from "./fileKinds";

const ENDINGS = {
  c: "c h",
  cpp: "cc cpp cxx hh hpp hxx ino",
  csharp: "cs",
  css: "css scss less",
  diff: "diff patch",
  docker: "dockerfile",
  go: "go mod",
  html: "html htm xhtml vue svelte astro",
  ini: "ini properties service socket timer target path mount slice desktop network netdev container",
  java: "java",
  js: "js mjs cjs jsx",
  json: "json jsonl ndjson json5 jsonc webmanifest map ipynb",
  kotlin: "kt kts",
  lua: "lua",
  nginx: "nginx",
  python: "py pyi pyw",
  ruby: "rb rake gemspec",
  rust: "rs",
  shell: "sh bash zsh ksh fish mk",
  sql: "sql",
  toml: "toml",
  ts: "ts mts cts",
  tsx: "tsx",
  xml: "xml svg xsl xsd plist rss atom",
  yaml: "yaml yml",
} as const;

export type Lang = keyof typeof ENDINGS;

const BY_ENDING: ReadonlyMap<string, Lang> = new Map((Object.keys(ENDINGS) as Lang[]).flatMap((lang) => ENDINGS[lang].split(" ").map((word) => [word, lang] as const)));
/** Files known by all of their name. A dot in front does not count. */
const NAMES: Readonly<Partial<Record<Lang, string>>> = {
  docker: "dockerfile containerfile",
  ini: "editorconfig gitconfig gitmodules npmrc",
  json: "composer.lock",
  nginx: "caddyfile",
  ruby: "gemfile rakefile",
  shell: "envrc bashrc bash_profile zshrc zshenv zprofile profile gitignore dockerignore makefile justfile pkgbuild",
  toml: "cargo.lock poetry.lock uv.lock",
};
const BY_NAME: ReadonlyMap<string, Lang> = new Map((Object.keys(NAMES) as Lang[]).flatMap((lang) => (NAMES[lang] ?? "").split(" ").map((word) => [word, lang] as const)));
const SHEBANG: ReadonlyArray<readonly [RegExp, Lang]> = [
  [/\b(?:ba|z|k|da|a)?sh\b/, "shell"],
  [/\bpython/, "python"],
  [/\b(?:node|bun|deno)\b/, "js"],
  [/\bruby\b/, "ruby"],
  [/\blua/, "lua"],
];

/** `.conf` is no language: a web server's blocks, a list of `key = value`, or commands with words after them. */
function confLang(text: string): Lang {
  const lines = text
    .slice(0, 20_000)
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "" && !/^[#;!]/.test(l));
  // Line by line: over the whole text the pattern would try each run of empty lines from each of its lines.
  if (lines.some((l) => /^(?:server|http|events|location|upstream)\b[^;]*\{/.test(l))) return "nginx";
  const keyed = lines.filter((l) => /^\[.+\]$/.test(l) || /^[\w.-]+\s*[=:]/.test(l)).length;
  return keyed * 2 > lines.length ? "ini" : "shell";
}

/** Null: it stays in one colour. */
export function languageOf(name: string, text: string): Lang | null {
  const base = name.slice(name.lastIndexOf("/") + 1).toLowerCase();
  if (/^\.env(?:\.|$)/.test(base)) return "shell";
  if (/^(?:dockerfile|containerfile)\./.test(base)) return "docker";
  const whole = BY_NAME.get(base.replace(/^\./, ""));
  if (whole !== undefined) return whole;
  const ext = endingOf(base);
  if (ext === "conf" || ext === "cfg" || ext === "cnf") return confLang(text);
  const known = BY_ENDING.get(ext);
  if (known !== undefined) return known;
  if (!text.startsWith("#!")) return null;
  const first = text.slice(0, 200).split("\n")[0];
  return SHEBANG.find(([re]) => re.test(first))?.[1] ?? null;
}
