import { defineConfig, type Plugin } from "vite";
import { resolve } from "node:path";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";

// The `markdown` vendor group by package path, and the packages inside that
// pattern which ONLY the lazy math stack imports (remark-math + rehype-katex
// and their private dependencies). See the CVRICH1 note above the groups.
const MARKDOWN_PKG =
  /node_modules[\\/](?:.*[\\/])?(?:react-markdown|remark-[^\\/]*|micromark[^\\/]*|mdast[^\\/]*|unist[^\\/]*|hast[^\\/]*)[\\/]/;
const MATH_ONLY_PKG =
  /node_modules[\\/](?:remark-math|micromark-extension-math|mdast-util-math|rehype-katex|hast-util-to-text|hast-util-from-html-isomorphic|hast-util-from-html|hast-util-from-dom|hast-util-from-parse5|hast-util-parse-selector|hastscript|unist-util-remove-position)[\\/]/;

// Stamp the git commit this bundle was built from into `__KB_BUILD_SHA__`.
// The daemon carries the same stamp (crates/kb-buildstamp/build.rs, injected
// into kb-server via `set_build_stamp` — PF-B1)
// and reports it on /api/identity; the shell compares the two and warns on
// drift — a fresh bundle served by a stale daemon is the white-screen footgun
// when the HTTP contract has changed. Absent git → "unknown" (comparison
// silently no-ops). `execFileSync` (no shell) keeps this injection-free.
function gitSha(): string {
  // The Docker build excludes .git (so `git` can't run), so the image build
  // passes the commit via KB_GIT_SHA — the same value the daemon binary's
  // KB_BUILD_SHA carries, keeping the drift comparison like-for-like.
  const injected = process.env.KB_GIT_SHA?.trim();
  if (injected) return injected;
  try {
    const git = (args: string[]) =>
      execFileSync("git", args, { encoding: "utf8" }).trim();
    const sha = git(["rev-parse", "--short=12", "HEAD"]);
    const dirty = git(["status", "--porcelain"]) ? "-dirty" : "";
    return sha + dirty;
  } catch {
    return "unknown";
  }
}

// dist/sketch.html with its script inside. The page is only ever framed with an
// opaque origin, and a script it asked for would be fetched without cookies: a
// login proxy in front of the daemon answers that with its login page. The build
// fails when the script needs a second file, which would be such a request.
function inlineSketch(): Plugin {
  const TAG = '<script type="module" src="/src/sketch/main.ts"></script>';
  return {
    name: "kb-inline-sketch",
    apply: "build",
    enforce: "post",
    generateBundle(_options, bundle) {
      const entry = Object.values(bundle).find((f) => f.type === "chunk" && f.isEntry && f.name === "sketch");
      if (entry?.type !== "chunk") return this.error("no chunk for the sketch entry");
      const needs = [...entry.imports, ...entry.dynamicImports];
      if (needs.length > 0) return this.error(`the sketch frame's script must be one file; it imports ${needs.join(", ")}`);
      if (/<\/script|<!--/i.test(entry.code)) return this.error("the sketch frame's script would end its own <script> tag");
      const html = readFileSync(resolve(__dirname, "sketch.html"), "utf8");
      if (!html.includes(TAG)) return this.error(`sketch.html has no ${TAG}`);
      delete bundle[entry.fileName];
      this.emitFile({
        type: "asset",
        fileName: "sketch.html",
        source: html.replace(TAG, () => `<script type="module">${entry.code}</script>`),
      });
    },
  };
}

// kb SPA build. Output goes into web/dist; the daemon serves it via
// ServeDir at "/". `base: "/"` keeps asset paths absolute so artifact
// subdomains (`<id>.artifacts.localhost`) don't break when the SPA
// reloads under a different host. Dev port aligns with the daemon
// default (4737) +1 so `npm run dev` and `kb daemon` can run side by
// side without colliding.
//
// Three build entries:
//   - main      → dist/assets/main-<hash>.js  (the React SPA shell)
//   - annotate  → dist/annotate.js            (the in-iframe annotator;
//                                              no hash so the daemon's
//                                              `/_kb/annotate.js` alias
//                                              resolves via direct name)
//   - sketch    → dist/sketch.html            (SL4 — the slate board's
//                                              mermaid frame; sandboxed,
//                                              opaque origin, its script
//                                              inside the page, never
//                                              imported by the SPA)
//
// The annotator must stay tiny (CI fails the build if `dist/annotate.js`
// exceeds 12 KiB — see the bundle-size guard in .github/workflows/ci.yml).
// Vanilla DOM only — never import React or any other SPA code.
//
// There is NO `output.format: "iife"` for the annotate entry: it is emitted
// by the same build as `main`/`sketch`, as a classic script, and stays
// collision-safe only because `src/scripts/annotate.ts` wraps its own body
// in an IIFE. Two guards: scripts/ci/check-annotate-bundle.cjs (a structural
// parse of dist/annotate.js, run by ci.yml's e2e job after the build -- it is NOT part of
// `npm run build`, whose only check of the output is scripts/check-main-chunk.mjs for the
// check of what stays out of the shell, below) and the behavioural
// tests/e2e/annotator-bundle-isolation.spec.ts (e2e job only) — keep the
// source IIFE.
export default defineConfig({
  plugins: [react(), inlineSketch()],
  base: "/",
  // CodeMirror 6 breaks subtly if two copies of @codemirror/state (or
  // @lezer/common) load — extensions/tags from one instance are unrecognised
  // by the other. Force a single copy. (The editor module is in the `main`
  // chunk only; never imported from `annotate.ts`, whose 12 KiB CI guard would
  // otherwise trip.)
  resolve: {
    dedupe: ["@codemirror/state", "@lezer/common", "react", "react-dom"],
    alias: { "@kb/ui": fileURLToPath(new URL("../ui/src", import.meta.url)) },
  },
  define: {
    __KB_BUILD_SHA__: JSON.stringify(gitSha()),
  },
  // SW2 — the kb-sse SharedWorker (src/workers/sse.worker.ts) imports
  // sse/core.ts; ES format keeps that worker bundle a module if Rollup
  // ever splits a chunk out of it. The worker is its own bundler pass, so
  // the annotate entryFileNames special-case below never sees it.
  worker: {
    format: "es",
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "es2022",
    // PF-S1 (operator ruling): prod bundles ship no maps — nobody debugged
    // prod from maps, and they dominated dist/ size + build IO on the
    // disk-bound host.
    sourcemap: false,
    rollupOptions: {
      input: {
        main: resolve(__dirname, "index.html"),
        annotate: resolve(__dirname, "src/scripts/annotate.ts"),
        // SL4 — the script of the slate board's sandboxed drawing frame,
        // loaded by URL into an `<iframe sandbox="allow-scripts">` with no
        // allow-same-origin. `inlineSketch` above puts it into
        // dist/sketch.html. Not the page itself: Vite adds a preload helper
        // shared with `main` to an HTML entry, a second file.
        sketch: resolve(__dirname, "src/sketch/main.ts"),
      },
      output: {
        entryFileNames: (chunkInfo) =>
          chunkInfo.name === "annotate"
            ? "annotate.js"
            : "assets/[name]-[hash].js",
        chunkFileNames: "assets/[name]-[hash].js",
        assetFileNames: "assets/[name]-[hash].[ext]",
        // Vendor-split node_modules into long-cache chunks so a heavy library
        // (CodeMirror, the markdown stack) loads once and is cached across
        // deploys, and the route-lazy chunks above don't each re-bundle it.
        // These are rolldown `codeSplitting` groups (Vite 8's replacement for
        // the deprecated function-form `manualChunks`); higher `priority`
        // wins when a module matches two groups, which reproduces the old
        // first-`if`-wins order. Runs only over the `main` entry's graph; the
        // `annotate` entry and the SharedWorker import none of this, so the
        // 12 KiB annotate.js CI guard is unaffected.
        //
        // SL4 — mermaid is in no chunk at all. Its own self-contained build is
        // copied to assets/ as a file (the one `?url` import in
        // `src/components/slate/sketchRenderer.ts`) and run only inside the
        // sketch frame. Nothing may `import` mermaid itself: that would bundle
        // it a second time. `web/scripts/check-main-chunk.mjs` (a step of
        // `npm run build`, so `just ci-spa` and the web CI jobs run it) fails
        // the build if a chunk with mermaid in it (found by one of its
        // error codes, not by size) is in the shell's static import closure, or if
        // there is more than the one file.
        //
        // CVRICH1 - KaTeX is in NO group either, for the same reason, and the
        // `markdown` group steps around the math stack: its pattern matches
        // `remark-*`/`micromark*`/`mdast*`/`hast*`/`unist*` by path, which
        // would put remark-math and the packages only it and rehype-katex
        // import (MATH_ONLY_PKG; micromark-extension-math imports katex
        // itself) into a chunk the shell loads statically. Left out, they
        // travel with the one `import()` in src/terminal/convview/mdMath.ts.
        // A package the eager Markdown stack starts to import must leave
        // MATH_ONLY_PKG; the same script fails the build on a KaTeX chunk
        // (found by its parse-error text) in the shell's static closure.
        //
        // TERMLINKFAST - react-vendor comes FIRST. A group also takes what its
        // modules import, whatever group that would match, so while `markdown`
        // came before it React itself lived in the markdown chunk (react-markdown
        // imports it) and every page loaded 150 KB of Markdown code to get it.
        //
        // xterm has a chunk of its own so that an edit of the terminal's panel
        // does not make every device load it again. Only the lazy panel imports
        // it. Its script files only: xterm.css stays in the panel's stylesheet,
        // before the rules that override it. Same script for both: it fails when
        // Markdown or xterm is in the shell's static closure, or when the panel's
        // own code is in xterm's chunk.
        codeSplitting: {
          groups: [
            {
              name: "react-vendor",
              test: /node_modules[\\/](?:react-router[^\\/]*|react-dom|react|scheduler)[\\/]/,
              priority: 50,
            },
            {
              name: "codemirror",
              // Not the language modes: only the file layer of the terminal reads them (files/sourceColours.ts).
              test: /node_modules[\\/](?:.*[\\/])?@(?:codemirror[\\/](?!legacy-modes)|lezer[\\/])/,
              priority: 40,
            },
            {
              name: "markdown",
              test: (id: string) => MARKDOWN_PKG.test(id) && !MATH_ONLY_PKG.test(id),
              priority: 30,
            },
            {
              name: "tanstack",
              test: /node_modules[\\/]@tanstack[\\/]/,
              priority: 20,
            },
            {
              name: "xterm",
              test: /node_modules[\\/]@xterm[\\/].*\.m?js$/,
              priority: 10,
            },
          ],
        },
      },
    },
  },
  server: {
    port: 4738,
    strictPort: true,
    fs: { allow: [".", "../ui"] },
    proxy: {
      "/api": "http://127.0.0.1:4737",
      "/a": "http://127.0.0.1:4737",
    },
  },
});
