# Fonts for covers and figures

`src/draw.rs` draws every SVG with these files and never with the machine's
fonts, so the same book has the same bytes everywhere. resvg reads TTF, not
WOFF2, so they are static TTF cuts of the faces the SPA already ships in
`web/public/fonts`.

| file                                                      | upstream                                                              |
| --------------------------------------------------------- | --------------------------------------------------------------------- |
| `Serif-400.ttf`, `Serif-600.ttf`, `Serif-400-italic.ttf`  | [Source Serif 4](https://github.com/adobe-fonts/source-serif) 4.004   |
| `Sans-400.ttf`, `Sans-700.ttf`                            | [Inter Tight](https://github.com/rsms/inter-tight) 3.004              |
| `Mono-400.ttf`                                            | [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) 2.304    |

They hold Latin, Latin Extended-A and general punctuation. The web faces have
no Greek, arrows or mathematical signs, which figures are full of, so those
come from JetBrains Mono in every file.

The licence is the SIL Open Font License 1.1 (`OFL.txt`). It keeps the name
"Source" for Adobe's own files, so the changed fonts call themselves KB Serif
and KB Sans.

## Making them again

With fonttools 4.69 and brotli, from the root of the repository:

```bash
set -euo pipefail
web=$PWD/web/public/fonts
out=$PWD/crates/kb-ebook/fonts
export SOURCE_DATE_EPOCH=0
cd "$(mktemp -d)"

curl -sSfL -o jbm.zip https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip
echo "6f6376c6ed2960ea8a963cd7387ec9d76e3f629125bc33d1fdcd7eb7012f7bbf  jbm.zip" | sha256sum -c
unzip -q -j jbm.zip fonts/ttf/JetBrainsMono-Regular.ttf

trim="--layout-features=kern,liga,onum,lnum --no-hinting --name-IDs=0,1,2,3,4,5,6,13,14"
latin=U+0020-007E,U+00A0-00FF,U+0131,U+0152,U+0153,U+02C6-02DD,U+2000-206F,U+20AC,U+2122,U+2191,U+2193,U+2212,U+2215,U+FFFD
extended=U+0100-0130,U+0132-0151,U+0154-017F,U+0192,U+0218-021B
symbols=U+0370-03FF,U+2070-209F,U+2190,U+2192,U+2194-2211,U+2213,U+2214,U+2216-22FF,U+25A0-25FF,U+2713,U+2717

# face <file> <web font> <axes> <units per em>
face() {
  fonttools varLib.instancer "$web/$2-latin.woff2" $3 -o latin.ttf
  fonttools varLib.instancer "$web/$2-latin-ext.woff2" $3 -o extended.ttf
  fonttools subset latin.ttf --unicodes=$latin $trim --output-file=1.ttf
  fonttools subset extended.ttf --unicodes=$extended $trim --output-file=2.ttf
  fonttools subset JetBrainsMono-Regular.ttf --unicodes=$symbols $trim --output-file=symbols.ttf
  fonttools ttLib.scaleUpem symbols.ttf $4 --output-file 3.ttf
  fonttools merge 1.ttf 2.ttf 3.ttf --output-file="$out/$1"
}
# The semibold is the title face of the covers: a larger optical size.
face Serif-400.ttf SourceSerif4-400-normal "wght=400 opsz=20" 1000
face Serif-600.ttf SourceSerif4-400-normal "wght=600 opsz=32" 1000
face Serif-400-italic.ttf SourceSerif4-400-italic "opsz=20" 1000
face Sans-400.ttf InterTight-400-normal "wght=400" 2048
face Sans-700.ttf InterTight-400-normal "wght=700" 2048
fonttools subset JetBrainsMono-Regular.ttf --unicodes=$latin,$extended,$symbols,U+2500-259F $trim --output-file="$out/Mono-400.ttf"

cd "$out"
python3 - <<'PY'
import glob
from fontTools.ttLib import TTFont

for path in glob.glob("Serif-*.ttf") + glob.glob("Sans-*.ttf"):
    font = TTFont(path, recalcTimestamp=False)
    for name in font["name"].names:
        if name.nameID in (1, 3, 4, 6):
            name.string = "KB Serif" if path.startswith("Serif") else "KB Sans"
    font.save(path)
PY
```
