# Self-hosted fonts (A-w4/X1, wave-1 wire-don't-build)

The SPA self-hosts every font family it uses — `tokens.css` no longer
`@import`s from `fonts.googleapis.com` and `index.html` no longer
preconnects there. This directory is served verbatim under `/fonts/<file>`
(Vite's `public/` passthrough), and `src/styles/tokens.css` declares the
`@font-face` rules that point at the files here.

| family          | declared weights (normal) | italic | subsets            | license      | upstream                                    |
| --------------- | ------------------------- | ------ | ------------------ | ------------ | -------------------------------------------- |
| Inter Tight     | 300-600 and 700, one variable file | —      | latin, latin-ext   | SIL OFL 1.1  | https://github.com/rsms/inter                |
| JetBrains Mono  | 400-600, one variable file; 700, static | 400, 700, static | latin (700, italic), latin + latin-ext (400-600) | SIL OFL 1.1  | https://github.com/JetBrains/JetBrainsMono   |
| Source Serif 4  | 400-600, one variable file | 400    | latin, latin-ext   | SIL OFL 1.1  | https://github.com/adobe-fonts/source-serif  |

The upright faces are variable fonts, so ONE file per family and subset serves
every weight in its declared range; the terminal faces below add generated
static files. Filenames follow `<Family>-<Weight>-<style>-<subset>.woff2`, e.g.
`InterTight-400-normal-latin-ext.woff2`, where the weight of a variable file is
its default, not its only one. Two `unicode-range`-scoped `@font-face` rules per
face let the browser fetch only the subset a page's characters actually need
(basic Latin vs. Latin Extended-A/B + assorted punctuation) rather than paying
for both up front.

Never add a second name for the same bytes: the browser downloads every url
separately. A new weight of a variable face is a wider range in `tokens.css`.
`src/styles/fontFaces.test.ts` fails on two files with the same content and on a
stylesheet weight no declared face covers. The one exception is
`SourceSerif4-600-normal-*.woff2`, a copy of the 400 files that the SPA never
loads: the daemon's own reading sheet (`crates/kb-core/src/house_fonts.css`)
asks for that name from artifact pages.

`--font-sans` (Inter Tight), `--font-mono` (JetBrains Mono), and
`--font-serif` (Source Serif 4) in `tokens.css` all fall back to system
fonts, so the SPA still renders correctly if this directory is ever emptied
— self-hosting is about not depending on a CDN at runtime, not a hard
requirement to build.

Why self-hosted at all: the SPA must load offline-ish (corpus-local,
loopback-served, sometimes air-gapped installs) without depending on any
third-party CDN — the same reasoning behind the empty API base URL and the
lack of a service worker.

Each face, except the powerline glyphs of the terminal symbol face (MIT, see
`licenses/`), is distributed under the SIL Open Font License 1.1 by its
upstream project (linked above); redistributing the built `.woff2` subsets
alongside this SPA is permitted under that license. See each upstream repo
for the full `OFL.txt` text.

## Terminal faces (generated in CI, never by hand)

The web terminal paints real bold and italic JetBrains Mono and a small
self-hosted symbol subset, all with the 400 face's 0.6 em advance so the
terminal cell does not change (`terminal-metrics.json`, checked by the build
and by `fonts.assets.test.ts`).

| file                                      | face                        | source in the pinned archive                           | licence |
| ----------------------------------------- | --------------------------- | ------------------------------------------------------ | ------- |
| `JetBrainsMono-700-normal-latin.woff2`    | JetBrains Mono 700          | JetBrains Mono release zip, `JetBrainsMono-Bold.ttf`    | SIL OFL 1.1 |
| `JetBrainsMono-400-italic-latin.woff2`    | JetBrains Mono 400 italic   | `JetBrainsMono-Italic.ttf`                              | SIL OFL 1.1 |
| `JetBrainsMono-700-italic-latin.woff2`    | JetBrains Mono 700 italic   | `JetBrainsMono-BoldItalic.ttf`                          | SIL OFL 1.1 |
| `KbTermSymbols-box.woff2`         | "KB Terminal Symbols": box drawing and block elements U+2500-259F (JetBrains Mono has no braille, so braille stays on system fonts) | `JetBrainsMono-Regular.ttf` | SIL OFL 1.1 |
| `KbTermSymbols-powerline.woff2`           | "KB Terminal Symbols": powerline U+E0A0-E0A3, U+E0B0-E0D7 | Nerd Fonts `NerdFontsSymbolsOnly.zip`, `SymbolsNerdFontMono-Regular.ttf` | see `licenses/` |

Licence texts as shipped in each archive are in `licenses/`.

How they are made: `fonts.lock` lists the exact-version upstream release
archives and their sha256 pins; `requirements-fonts.txt` pins fonttools and
brotli by version and hash; `build-terminal-fonts.py` holds the exact subset
arguments. The `fonts-regen` workflow downloads the archives, verifies every
pin (a missing pin or a mismatch fails the run), subsets, checks the cell
metrics, and commits the result as a bot commit. To change a face or an
upstream version: edit `fonts.lock` (and the script's ranges), put the
`fonts-print-hashes` label on the PR to print the new sha256 values, pin them
in a reviewed commit, then put the `regen-fonts` label on the PR. After the
workflow is on the default branch the same two modes are `gh workflow run
fonts-regen.yml -f mode=print-hashes|regen`.
