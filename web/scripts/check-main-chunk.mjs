// v0.44 X2 (A11.f1) - the build-time guard that mermaid stays out of the SPA
// shell's STATIC graph. CVRICH1 - and KaTeX, by the same walk. TERMLINKFAST -
// and Markdown and xterm.
//
// Why: chunking is configured by hand (`output.codeSplitting` groups in
// vite.config.ts). SL4 found that naming a mermaid bucket hoisted Vite's
// shared preload helper into the 3 MB mermaid chunk, so every route chunk
// carried a hard `import "./mermaid-*.js"` and the shell paid for a diagram
// renderer it never calls. That property used to be a comment; this makes it
// a failing build. Mermaid is now one file that only the sketch frame runs, as
// text (components/slate/sketchRenderer.ts); a second one means that something
// imports the package and the build carries it twice.
//
// KaTeX (CVRICH1) is the same promise for the Conversation view's math: the
// renderer, remark-math and rehype-katex load through the one `import()` in
// src/terminal/convview/mdMath.ts, and the `markdown` vendor group in
// vite.config.ts steps around them. A static import of the kit, or a math
// package matched back into that group, would put KaTeX in the shell.
//
// Markdown (TERMLINKFAST) got into the shell without any import of it: React was
// in its chunk, because a vendor group also takes what its modules import. xterm
// belongs to the lazy terminal panel, in a chunk apart from the panel's own code,
// so that an edit of the panel does not cost every device xterm again.
//
// How: walk the STATIC import closure (plus modulepreload links) of
// dist/index.html. Each library is identified by CONTENT, not by chunk name
// (names are bundler-chosen): mermaid is the chunk(s) under dist/assets that
// carry the `mermaidAPI` name, KaTeX the chunk(s) that carry the prefix of
// its parse-error message, Markdown the one with a construct list of micromark,
// xterm the one with the class name of its accessibility tree. None of them may
// be in the shell's static closure.
// Dynamic `import(...)` edges are ignored on purpose: they are lazy by
// definition. The guard also fails when it finds no chunk at all for a
// library, so a rename of that export or message cannot silently turn it
// into a no-op.
import { readFileSync, readdirSync, existsSync } from "node:fs";
import { dirname, join, normalize } from "node:path";
import { brotliCompressSync, constants } from "node:zlib";

const DIST = process.argv[2] ?? "dist";
// `marker` must survive minification; `hint` names what to look at when it is gone.
const LAZY_ONLY = [
  { name: "mermaid", marker: "mermaidAPI", hint: "did its export name change?", files: 1 },
  { name: "KaTeX", marker: "KaTeX parse error: ", hint: "did its parse-error message change?" },
  // THEMES: the names and samples of all the themes are for the picker; a page needs only `themes/index.gen.ts`.
  { name: "the theme catalogue", marker: "omp classic", hint: "did that theme leave the registry?" },
  { name: "Markdown", marker: "attentionMarkers", hint: "did micromark rename that construct list?" },
  // `apart`: text of our own code that must not be in the same chunk (terminal/engine.ts, its parking box).
  { name: "xterm", marker: "xterm-accessibility-tree", hint: "did that class name change?", apart: "data-kb-term-parking" },
];

function htmlRoots(file) {
  const html = readFileSync(join(DIST, file), "utf8");
  const roots = new Set();
  for (const m of html.matchAll(/<(?:script|link)\b[^>]*\b(?:src|href)="([^"]+\.js)"[^>]*>/g)) {
    if (/<link/.test(m[0]) && !/rel="modulepreload"/.test(m[0])) continue;
    roots.add(normalize(m[1].replace(/^\//, "")));
  }
  return roots;
}

// Static import specifiers only: `import"./x.js"`, `import ... from"./x.js"`,
// `export ... from"./x.js"`. A dynamic `import("./x.js")` has a `(` and is skipped.
const STATIC_RE = /(?:^|[;{}()\s])(?:import|export)\s*(?:[\w$*{][^"'`;]*?\bfrom\s*)?["']([^"']+\.js)["']/g;

function closure(roots) {
  const seen = new Set();
  const queue = [...roots];
  while (queue.length) {
    const rel = queue.pop();
    if (seen.has(rel)) continue;
    const abs = join(DIST, rel);
    if (!existsSync(abs)) continue;
    seen.add(rel);
    const src = readFileSync(abs, "utf8");
    for (const m of src.matchAll(STATIC_RE)) {
      const spec = m[1];
      if (!spec.startsWith(".")) continue;
      queue.push(normalize(join(dirname(rel), spec)));
    }
  }
  return seen;
}

const shell = closure(htmlRoots("index.html"));

// FRAMESRETRY - the shell's size has a ceiling: every page loads these files before its first drawing.
// Brotli at the quality of ui/scripts/precompress.mjs, so the sum is what a browser downloads.
// A change that needs more raises the limit itself, and says why.
const MAX_SHELL_BR = { scripts: 320 * 1024, styles: 80 * 1024 };
const styles = [...readFileSync(join(DIST, "index.html"), "utf8").matchAll(/<link\b[^>]*>/g)]
  .filter(([tag]) => tag.includes('rel="stylesheet"'))
  .map(([tag]) => /href="\/?([^"]+\.css)"/.exec(tag)?.[1])
  .filter((rel) => rel !== undefined);
for (const [kind, files] of [["scripts", [...shell]], ["styles", styles]]) {
  const bytes = files.reduce((sum, rel) => {
    const params = { [constants.BROTLI_PARAM_QUALITY]: 10 };
    return sum + brotliCompressSync(readFileSync(join(DIST, rel)), { params }).length;
  }, 0);
  const told = `shell static ${kind}: ${files.length} files, ${Math.ceil(bytes / 1024)} KiB br (limit ${MAX_SHELL_BR[kind] / 1024})`;
  if (files.length === 0 || bytes > MAX_SHELL_BR[kind]) {
    console.error(`::error::check-main-chunk: ${told}`);
    process.exit(1);
  }
  console.log(`check-main-chunk: ${told}`);
}

const assets = readdirSync(join(DIST, "assets"))
  .filter((f) => f.endsWith(".js"))
  .map((f) => {
    const rel = normalize(join("assets", f));
    return { rel, src: readFileSync(join(DIST, rel), "utf8") };
  });

for (const { name, marker, hint, apart, files } of LAZY_ONLY) {
  // Mermaid's self-contained build carries its own copy of other libraries; it must not stand in for ours.
  const chunks = assets
    .filter((a) => a.src.includes(marker) && (name === "mermaid" || !a.src.includes("mermaidAPI")))
    .map((a) => a.rel);
  if (chunks.length === 0) {
    console.error(`::error::check-main-chunk: no chunk under dist/assets contains "${marker}"; the guard cannot find ${name} (${hint})`);
    process.exit(1);
  }
  if (files !== undefined && chunks.length !== files) {
    console.error(`::error::check-main-chunk: ${name} is in ${chunks.length} files, not ${files}: ` + chunks.join(", "));
    process.exit(1);
  }
  const leaked = chunks.filter((f) => shell.has(f));
  if (leaked.length > 0) {
    console.error(`::error::${name} is reachable from the SPA shell's static import graph via: ` + leaked.join(", "));
    process.exit(1);
  }
  if (apart !== undefined) {
    const mixed = assets.filter((a) => a.src.includes(marker) && a.src.includes(apart)).map((a) => a.rel);
    if (mixed.length > 0 || !assets.some((a) => a.src.includes(apart))) {
      console.error(
        `::error::${name} is not in a chunk of its own: ` + (mixed.length > 0 ? mixed.join(", ") : `no chunk contains "${apart}"; the guard cannot tell`),
      );
      process.exit(1);
    }
  }
  console.log(
    `check-main-chunk: shell static graph ${shell.size} chunks; ${name} lives in ${chunks.join(", ")} and is not among them`,
  );
}

// What every page loads before its first drawing, for a comparison of two builds. Told, not limited.
const size = (rel) => readFileSync(join(DIST, rel)).length;
const kb = (n) => `${Math.round(n / 1000)} KB`;
const biggest = [...shell].map((rel) => [size(rel), rel]).sort((a, b) => b[0] - a[0]);
console.log(
  `check-main-chunk: shell static scripts ${kb(biggest.reduce((n, [bytes]) => n + bytes, 0))} in ${shell.size} files; the largest: ` +
    biggest.slice(0, 5).map(([bytes, rel]) => `${rel} ${kb(bytes)}`).join(", "),
);
