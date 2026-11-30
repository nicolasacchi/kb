#!/usr/bin/env python3
"""Terminal font pipeline (run by .github/workflows/fonts-regen.yml; never by hand).

Subcommands (always run as `python3 -I build-terminal-fonts.py <cmd>`):

  fetch   download the pinned upstream archives listed in fonts.lock and verify
          each against its sha256 pin (FAILS CLOSED on a mismatch, a missing pin
          or a URL outside the allowlist). `--print-only` skips the comparison
          and prints the hashes instead, for the one reviewed pinning commit.
  report  non-writing diagnostics over the downloaded archives: member list,
          licence texts, glyph coverage of the wanted ranges, face metrics.
  build   subset the faces with pyftsubset-equivalent arguments, enforce the
          cell-metric equality, and write the woff2 files, licence texts and
          terminal-metrics.json next to this script.

The woff2 outputs are committed only by the workflow's bot commit.
"""

import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import urllib.request
import zipfile

HERE = pathlib.Path(__file__).resolve().parent

ALLOWED_URL_PREFIXES = (
    "https://github.com/JetBrains/JetBrainsMono/releases/download/",
    "https://github.com/ryanoasis/nerd-fonts/releases/download/",
)
MAX_ARCHIVE_BYTES = 64 << 20
HEX64 = re.compile(r"^[0-9a-f]{64}$")

# The code points of the existing latin @font-face rules in tokens.css.
LATIN = (
    "U+0000-00FF,U+0131,U+0152-0153,U+02BB-02BC,U+02C6,U+02DA,U+02DC,U+0304,U+0308,"
    "U+0329,U+2000-206F,U+20AC,U+2122,U+2191,U+2193,U+2212,U+2215,U+FEFF,U+FFFD"
)
# JetBrains Mono covers box drawing and block elements completely but has no braille
# (print-hashes report: U+2800-28FF 0/256), so braille stays on system fonts.
BOX = "U+2500-259F"
POWERLINE = "U+E0A0-E0A3,U+E0B0-E0D7"

BUDGET_BYTES = 160 * 1000
CELL_ADVANCE_EM = 0.6

# (output file, source archive key, member basename, unicodes, family label)
JBM_ZIP = "jetbrains-mono"
NERD_ZIP = "nerd-fonts-symbols"
OUTPUTS = [
    ("JetBrainsMono-700-normal-latin.woff2", JBM_ZIP, "JetBrainsMono-Bold.ttf", LATIN, "JetBrains Mono"),
    ("JetBrainsMono-400-italic-latin.woff2", JBM_ZIP, "JetBrainsMono-Italic.ttf", LATIN, "JetBrains Mono"),
    ("JetBrainsMono-700-italic-latin.woff2", JBM_ZIP, "JetBrainsMono-BoldItalic.ttf", LATIN, "JetBrains Mono"),
    ("KbTermSymbols-box.woff2", JBM_ZIP, "JetBrainsMono-Regular.ttf", BOX, "KB Terminal Symbols"),
    ("KbTermSymbols-powerline.woff2", NERD_ZIP, "SymbolsNerdFontMono-Regular.ttf", POWERLINE, "KB Terminal Symbols"),
]
REFERENCE_MEMBER = "JetBrainsMono-Regular.ttf"
COMMITTED_400 = "JetBrainsMono-400-normal-latin.woff2"

# Licence texts copied out of each archive (basename prefix, case-insensitive).
LICENSE_PREFIXES = ("license", "licence", "ofl", "copying")
CORE_KEYS = ("upm", "advance", "ascender", "descender", "lineGap")


def fail(msg):
    print(f"::error::{msg}")
    sys.exit(1)


# ---------------------------------------------------------------- fetch -----


def read_lock(path):
    rows = []
    for raw in pathlib.Path(path).read_text().splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split()
        if len(parts) not in (2, 3):
            fail(f"fonts.lock: malformed line {raw!r} (want: name url sha256)")
        name, url = parts[0], parts[1]
        sha = parts[2] if len(parts) == 3 else ""
        if not re.fullmatch(r"[A-Za-z0-9._-]+", name):
            fail(f"fonts.lock: bad archive name {name!r}")
        if not url.startswith(ALLOWED_URL_PREFIXES):
            fail(f"fonts.lock: {name}: URL outside the allowlist: {url}")
        rows.append((name, url, sha))
    if not rows:
        fail("fonts.lock: no entries")
    return rows


def download(url):
    req = urllib.request.Request(url, headers={"User-Agent": "kb-fonts-regen"})
    with urllib.request.urlopen(req, timeout=120) as resp:
        data = resp.read(MAX_ARCHIVE_BYTES + 1)
    if len(data) > MAX_ARCHIVE_BYTES:
        fail(f"{url}: larger than {MAX_ARCHIVE_BYTES} bytes")
    return data


def cmd_fetch(args):
    dest = pathlib.Path(args.dest)
    dest.mkdir(parents=True, exist_ok=True)
    rows = read_lock(args.lock)
    if not args.print_only:
        # Refuse BEFORE any network use when a pin is missing.
        for name, _url, sha in rows:
            if not HEX64.fullmatch(sha):
                fail(f"fonts.lock: {name} has no valid sha256 pin ({sha!r}); run the print-hashes mode and pin it in a reviewed commit")
    for name, url, sha in rows:
        data = download(url)
        got = hashlib.sha256(data).hexdigest()
        if args.print_only:
            print(f"PIN {name} {url} {got} ({len(data)} bytes)")
        elif got != sha:
            fail(f"{name}: sha256 mismatch: pinned {sha}, downloaded {got}")
        else:
            print(f"verified {name} sha256={got} ({len(data)} bytes)")
        (dest / name).write_bytes(data)


# ------------------------------------------------------------- font utils ---


def tt_font(path_or_file):
    from fontTools.ttLib import TTFont

    return TTFont(path_or_file, recalcTimestamp=False)


def face_metrics(font):
    cmap = font.getBestCmap()
    hhea = font["hhea"]
    os2 = font["OS/2"]
    w = cmap.get(0x57)
    return {
        "upm": font["head"].unitsPerEm,
        "advance": font["hmtx"][w][0] if w else None,
        "ascender": hhea.ascent,
        "descender": hhea.descent,
        "lineGap": hhea.lineGap,
        "typoAscender": os2.sTypoAscender,
        "typoDescender": os2.sTypoDescender,
        "typoLineGap": os2.sTypoLineGap,
        "winAscent": os2.usWinAscent,
        "winDescent": os2.usWinDescent,
    }


def parse_ranges(spec):
    out = []
    for part in spec.split(","):
        part = part.strip().upper().removeprefix("U+")
        lo, _, hi = part.partition("-")
        out.append((int(lo, 16), int(hi or lo, 16)))
    return out


def coverage(font, spec):
    cmap = font.getBestCmap()
    rows = []
    for lo, hi in parse_ranges(spec):
        n = sum(1 for cp in range(lo, hi + 1) if cp in cmap)
        rows.append((lo, hi, n))
    return rows


def archive_members(zpath):
    with zipfile.ZipFile(zpath) as z:
        return [i.filename for i in z.infolist() if not i.is_dir()]


def pick_member(zpath, basename, prefer_dir="/ttf/"):
    names = [n for n in archive_members(zpath) if n.rsplit("/", 1)[-1] == basename]
    preferred = [n for n in names if prefer_dir in n]
    names = preferred or names
    if len(names) != 1:
        fail(f"{zpath.name}: expected exactly one member named {basename}, found {names}")
    return names[0]


def load_member(zpath, basename):
    import io

    member = pick_member(zpath, basename)
    with zipfile.ZipFile(zpath) as z:
        return tt_font(io.BytesIO(z.read(member)))


def license_members(zpath, readme=False):
    prefixes = LICENSE_PREFIXES + (("readme",) if readme else ())
    return sorted({n for n in archive_members(zpath) if n.rsplit("/", 1)[-1].lower().startswith(prefixes)})


def archives(dl, lock):
    paths = {}
    for name, _url, _sha in read_lock(lock):
        key = JBM_ZIP if name.startswith("jetbrains") else NERD_ZIP if name.startswith("nerd") else name
        paths[key] = pathlib.Path(dl) / name
    for key in (JBM_ZIP, NERD_ZIP):
        if key not in paths or not paths[key].exists():
            fail(f"fonts.lock must name archives starting with 'jetbrains' and 'nerd'; missing {key}")
    return paths


# ----------------------------------------------------------------- report ---


def cmd_report(args):
    paths = archives(args.dl, args.lock)
    for key, zp in paths.items():
        print(f"::group::members of {zp.name}")
        for n in archive_members(zp):
            print(n)
        print("::endgroup::")
        for n in license_members(zp, readme=True):
            print(f"::group::licence-like member {n}")
            with zipfile.ZipFile(zp) as z:
                text = z.read(n).decode("utf-8", "replace")
            print(text if "readme" not in n.lower() else "\n".join(l for l in text.splitlines() if re.search(r"licen|copyright|OFL|MIT|Apache|CC0|Creative|public domain", l, re.I)))
            print("::endgroup::")
    ref = load_member(paths[JBM_ZIP], REFERENCE_MEMBER)
    print("metrics JetBrainsMono-Regular:", face_metrics(ref))
    for out, key, member, unicodes, _family in OUTPUTS:
        f = load_member(paths[key], member)
        print(f"{out}: source {member} metrics {face_metrics(f)}")
        rows = coverage(f, unicodes)
        print(f"  covered {sum(n for _, _, n in rows)}/{sum(hi - lo + 1 for lo, hi, _ in rows)} wanted code points")
        for lo, hi, n in rows:
            if hi - lo >= 15:
                print(f"    U+{lo:04X}-{hi:04X}: {n}/{hi - lo + 1}")
        if key == NERD_ZIP:
            adv = sorted({f["hmtx"][g][0] for cp, g in f.getBestCmap().items() if any(lo <= cp <= hi for lo, hi in parse_ranges(unicodes))})
            print(f"  advances in wanted range: {adv}")
    committed = HERE / COMMITTED_400
    if committed.exists():
        print("metrics committed 400 latin:", face_metrics(tt_font(str(committed))))


# ------------------------------------------------------------------ build ---


def subset(src_bytes, unicodes, out_path):
    import tempfile

    with tempfile.TemporaryDirectory() as td:
        src = pathlib.Path(td) / "src.ttf"
        src.write_bytes(src_bytes)
        cmd = [
            sys.executable, "-I", "-m", "fontTools.subset", str(src),
            f"--unicodes={unicodes}",
            "--flavor=woff2",
            "--layout-features=",
            "--no-hinting",
            "--desubroutinize",
            "--name-IDs=0,1,2,3,4,5,6,13,14",
            f"--output-file={out_path}",
        ]
        subprocess.run(cmd, check=True)


def rescale_to_cell(font, ref):
    """Scale every glyph horizontally so its advance is exactly 0.6 em, and take
    the reference (JetBrains Mono) vertical metrics, scaled to this face's upm."""
    from fontTools.pens.transformPen import TransformPen
    from fontTools.pens.ttGlyphPen import TTGlyphPen

    upm = font["head"].unitsPerEm
    target = round(upm * CELL_ADVANCE_EM)
    glyf, hmtx = font["glyf"], font["hmtx"]
    gs = font.getGlyphSet()
    fresh = {}
    for name in font.getGlyphOrder():
        adv = hmtx[name][0]
        if adv == 0 or adv == target:
            continue
        pen = TTGlyphPen(gs)
        gs[name].draw(TransformPen(pen, (target / adv, 0, 0, 1, 0, 0)))
        fresh[name] = pen.glyph()
    # Assign only after every glyph was drawn from the ORIGINAL outlines, so a
    # composite is never scaled twice through an already-scaled component.
    for name, g in fresh.items():
        glyf.glyphs[name] = g
        g.recalcBounds(glyf)
        hmtx[name] = (target, getattr(g, "xMin", 0) if g.numberOfContours else 0)
    for name in font.getGlyphOrder():
        if hmtx[name][0] not in (0, target):
            hmtx[name] = (target, hmtx[name][1])
    k = upm / ref["upm"]
    asc, desc, gap = round(ref["ascender"] * k), round(ref["descender"] * k), round(ref["lineGap"] * k)
    hhea, os2 = font["hhea"], font["OS/2"]
    hhea.ascent, hhea.descent, hhea.lineGap = asc, desc, gap
    os2.sTypoAscender, os2.sTypoDescender, os2.sTypoLineGap = asc, desc, gap
    os2.usWinAscent, os2.usWinDescent = max(asc, 0), abs(desc)


def cmd_build(args):
    import fontTools

    out_dir = pathlib.Path(args.out)
    paths = archives(args.dl, args.lock)
    ref_font = load_member(paths[JBM_ZIP], REFERENCE_MEMBER)
    ref = face_metrics(ref_font)

    committed = HERE / COMMITTED_400
    if committed.exists():
        c = face_metrics(tt_font(str(committed)))
        bad = [k for k in CORE_KEYS if c[k] != ref[k]]
        if bad:
            fail(f"committed {COMMITTED_400} differs from the pinned release Regular on {bad}: {c} vs {ref}; regenerate the 400/500/600 faces from the same release before shipping")
        soft = [k for k in ref if c.get(k) != ref[k]]
        if soft:
            print(f"::warning::committed {COMMITTED_400} differs from the release on non-core metrics {soft}")

    entries = []
    total = 0
    for out, key, member, unicodes, family in OUTPUTS:
        src_font = load_member(paths[key], member)
        with zipfile.ZipFile(paths[key]) as z:
            src_bytes = z.read(pick_member(paths[key], member))
        dest = out_dir / out
        subset(src_bytes, unicodes, dest)
        if family == "KB Terminal Symbols":
            f = tt_font(str(dest))
            if key == NERD_ZIP:
                rescale_to_cell(f, ref)
            f.flavor = "woff2"
            f.save(str(dest))
        f = tt_font(str(dest))
        cmap = f.getBestCmap()
        if not cmap:
            fail(f"{out}: no code points survived the subset (ranges {unicodes}); drop the file from OUTPUTS instead of shipping it empty")
        m = face_metrics(f)
        if family == "JetBrains Mono":
            bad = [k for k in ref if m[k] != ref[k]]
            if bad:
                fail(f"{out}: cell metrics differ from the 400 face on {bad}: {m} vs {ref}")
            # Every printable ASCII glyph must be exactly one cell; other glyphs
            # (zero-width combining marks, typographic spaces) legitimately differ
            # and are only reported.
            ascii_adv = {f["hmtx"][cmap[cp]][0] for cp in range(0x20, 0x7F) if cp in cmap}
            if ascii_adv != {ref["advance"]}:
                fail(f"{out}: printable ASCII advances {sorted(ascii_adv)} are not all {ref['advance']}")
            other = sorted({f["hmtx"][g][0] for g in cmap.values()} - {ref["advance"]})
            if other:
                print(f"note: {out}: non-cell advances present: {other}")
        else:
            adv = {f["hmtx"][g][0] for g in cmap.values()}
            limit = f["head"].unitsPerEm * CELL_ADVANCE_EM
            if max(adv) > limit + 1:
                fail(f"{out}: glyph advance {max(adv)} exceeds 0.6 em ({limit})")
            m["advance"] = max(adv)
        size = dest.stat().st_size
        total += size
        entries.append(
            {
                "family": family,
                "file": out,
                "source": f"{member} ({key})",
                "unicodes": unicodes,
                "codepoints": len(cmap),
                "bytes": size,
                **{k: m[k] for k in CORE_KEYS},
            }
        )
        print(f"wrote {out}: {size} bytes, {len(cmap)} code points, advance {m['advance']}/{m['upm']}")
    if total > BUDGET_BYTES:
        fail(f"new woff2 payload {total} bytes exceeds the {BUDGET_BYTES} byte budget")

    lic_dir = out_dir / "licenses"
    lic_dir.mkdir(exist_ok=True)
    copied = []
    for key, prefix in ((JBM_ZIP, "JetBrainsMono"), (NERD_ZIP, "NerdFontsSymbols")):
        with zipfile.ZipFile(paths[key]) as z:
            for n in license_members(paths[key], readme=key == NERD_ZIP):
                dest_name = f"{prefix}-{n.rsplit('/', 1)[-1]}"
                if not dest_name.lower().endswith((".txt", ".md")):
                    dest_name += ".txt"
                (lic_dir / dest_name).write_bytes(z.read(n))
                copied.append(dest_name)
    doc = {
        "schema": "kb-terminal-fonts/1",
        "tool": {"fonttools": fontTools.version},
        "cellAdvanceEm": CELL_ADVANCE_EM,
        "totalBytes": total,
        "licenses": sorted(copied),
        "faces": entries,
    }
    (out_dir / "terminal-metrics.json").write_text(json.dumps(doc, indent=2, sort_keys=True) + "\n")
    print(f"total new payload: {total} bytes; licences: {sorted(copied)}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("fetch")
    f.add_argument("--lock", default=str(HERE / "fonts.lock"))
    f.add_argument("--dest", required=True)
    f.add_argument("--print-only", action="store_true")
    f.set_defaults(fn=cmd_fetch)
    for name, fn in (("report", cmd_report), ("build", cmd_build)):
        p = sub.add_parser(name)
        p.add_argument("--lock", default=str(HERE / "fonts.lock"))
        p.add_argument("--dl", required=True)
        if name == "build":
            p.add_argument("--out", default=str(HERE))
        p.set_defaults(fn=fn)
    args = ap.parse_args()
    args.fn(args)


if __name__ == "__main__":
    main()
