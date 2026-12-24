// CVRICH1 - the lazy half of the Conversation view's math: KaTeX, its stylesheet and fonts, and
// the two unified plugins. Reached ONLY through `import()` in `mdMath.ts`; a static import of
// this file from anywhere in the shell fails the build (`scripts/check-main-chunk.mjs`).
//
// SECURITY: `trust: false` is the line that keeps a transcript's TeX inert. KaTeX then refuses
// every command that could carry a URL or markup (`\href`, `\url`, `\includegraphics`,
// `\htmlClass`, `\htmlId`, `\htmlStyle`, `\htmlData`) and prints its name instead. KaTeX escapes
// the source it prints, rehype-katex parses KaTeX's own output string into a hast tree (in a
// browser inside an inert `<template>`, never the live document), and React builds elements
// from that tree: transcript text never reaches the page as markup.
// `maxExpand` and `maxSize` bound what one formula can cost or cover.
//
// ONE KATEX: rehype-katex asks for katex 0.16, whose class names the 0.18 stylesheet no longer
// styles. The `overrides` entry in package.json gives both the same copy.
//
// ERRORS: rehype-katex never throws. A formula KaTeX cannot parse is rendered a second time
// with `throwOnError: false`: its source in a `katex-error` span whose title is the parse error.

import rehypeKatex from "rehype-katex";
import remarkMath from "remark-math";
import "katex/dist/katex.min.css";
import { remarkMathGuard, type MathKit } from "./mdMath";

export const kit: MathKit = {
  remarkPlugins: [[remarkMath, { singleDollarTextMath: true }], remarkMathGuard],
  rehypePlugins: [
    [rehypeKatex, { strict: "ignore", trust: false, maxExpand: 1000, maxSize: 40, output: "htmlAndMathml" }],
  ],
};
