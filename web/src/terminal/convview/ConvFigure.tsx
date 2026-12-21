// CVRICH1 - a `mermaid` or `svg` fence of an answer, drawn. The figure owns its chrome in every
// mode (label, Source toggle, Copy, Expand for mermaid); the body is the drawing or the caller's
// own code body (`children`), so the find marks and the code look stay the Markdown renderer's.
//
// SECURITY: neither kind adds a raw-markup sink to the page.
//   mermaid - drawn by `Sketch`, the sandboxed frame (`sandbox="allow-scripts"`, opaque origin).
//     This module never imports mermaid: the renderer lives in the frame's own Vite entry.
//   svg - drawn through `<img src="data:image/svg+xml,...">`. An SVG loaded as an image runs no
//     script and loads no external resource, so there is no sanitizer to get wrong and no raw-SVG
//     sink in the page: the source never becomes DOM of this document.
//
// THEME: an SVG image cannot see the page's styles and the frame cannot see the view's, so the
// figure reads the Conversation view's palette (the `--kbcv-*` properties `convTheme.ts` puts on
// the view's root) from its own computed style and hands it over: as ONE `<style>` spliced in as
// the first child of the root `<svg>` (the palette names an authored figure uses), and as
// `dark` / `light` for the frame (is the view's background darker than its text). Both are
// re-read when the app theme is applied and when the view's root restyles.
//
// THE FRAME MAY NEVER LOAD: its script graph is fetched from an opaque origin, without cookies
// (an auth proxy in front of the daemon refuses that; an old daemon sends no CORS header for the
// assets). A mounted frame that has not said it is ready within FRAME_READY_MS gives way to the
// source with a note; it stays mounted, so a late ready still brings the diagram back.

import {
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
  type RefObject,
} from "react";
import { Icon } from "@kb/ui/icons";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import Sketch, { SKETCH_MAX_HEIGHT, SKETCH_MIN_HEIGHT, type SketchState, type SketchTheme } from "../../components/slate/Sketch";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { copyTextOk, keepFocus } from "./ConvText";
import { contrastRatio } from "./convTheme";
import "./convFigure.css";

export type FigureKind = "mermaid" | "svg";

/** "mermaid" / "svg" for that fence language (case-insensitive), else null. */
export function figureKindOf(lang: string): FigureKind | null {
  const l = lang.toLowerCase();
  return l === "mermaid" || l === "svg" ? l : null;
}

export const SVG_MAX_BYTES = 262_144;
/** How long a mounted mermaid frame may take to report ready before the source is shown instead. */
export const FRAME_READY_MS = 8000;
/** The frame's height cap while a mermaid figure is expanded. */
const TALL_MAX_HEIGHT = 1600;
const COPIED_MS = 1500;
const SVG_NS = "http://www.w3.org/2000/svg";

// ----- the svg source: where its root start tag is -----

const isSpace = (c: number): boolean => c === 32 || c === 9 || c === 10 || c === 13;

/** Is the UTF-8 size of `s` at most `max` bytes? Counted, never encoded. */
function utf8Within(s: string, max: number): boolean {
  // One code unit is one to three bytes, so most answers need no count at all.
  if (s.length > max) return false;
  if (s.length * 3 <= max) return true;
  let n = 0;
  for (let i = 0; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    // Half of a surrogate pair is 2 of its 4 bytes.
    n += c < 0x80 ? 1 : c < 0x800 || (c & 0xf800) === 0xd800 ? 2 : 3;
  }
  return n <= max;
}

/** The index of the `>` that closes a tag opened before `from`, honouring quoted values; -1 when it never closes. */
function tagClose(s: string, from: number): number {
  let quote = 0;
  for (let i = from; i < s.length; i += 1) {
    const c = s.charCodeAt(i);
    if (quote) {
      if (c === quote) quote = 0;
    } else if (c === 34 || c === 39) quote = c;
    else if (c === 62) return i;
  }
  return -1;
}

interface SvgRoot {
  /** Where the document starts (leading whitespace is dropped: an XML declaration must come first). */
  from: number;
  /** The index of the `>` that ends the root start tag. */
  close: number;
  /** The root tag names a default namespace of its own. */
  xmlns: boolean;
}

/**
 * The root `<svg>` start tag of a drawable source, else null. Before it: whitespace, processing
 * instructions (the XML declaration), comments and one plain DOCTYPE. A DOCTYPE with an internal
 * subset is refused (it can declare entities), and so is a self-closing root (nothing to draw).
 */
function svgRootOf(source: string): SvgRoot | null {
  if (!utf8Within(source, SVG_MAX_BYTES)) return null;
  let i = 0;
  while (i < source.length && isSpace(source.charCodeAt(i))) i += 1;
  const from = i;
  for (;;) {
    while (i < source.length && isSpace(source.charCodeAt(i))) i += 1;
    if (source.startsWith("<?", i)) {
      const e = source.indexOf("?>", i + 2);
      if (e < 0) return null;
      i = e + 2;
    } else if (source.startsWith("<!--", i)) {
      const e = source.indexOf("-->", i + 4);
      if (e < 0) return null;
      i = e + 3;
    } else if (source.startsWith("<!", i) && source.slice(i + 2, i + 9).toLowerCase() === "doctype") {
      const e = tagClose(source, i + 9);
      if (e < 0 || source.slice(i, e).includes("[")) return null;
      i = e + 1;
    } else break;
  }
  if (!source.startsWith("<svg", i)) return null;
  const next = source.charCodeAt(i + 4);
  if (!(isSpace(next) || next === 62 || next === 47)) return null;
  const close = tagClose(source, i + 4);
  if (close < 0 || source.charCodeAt(close - 1) === 47) return null;
  // Quoted values blanked, so a value that merely contains `xmlns=` does not count.
  const attrs = source.slice(i + 4, close).replace(/"[^"]*"|'[^']*'/g, '""');
  return { from, close, xmlns: /\sxmlns\s*=/.test(attrs) };
}

/** Can `source` be drawn as an svg figure? */
export function svgDrawable(source: string): boolean {
  return svgRootOf(source) !== null;
}

/** The image URL of a themed svg, or null when the source cannot be encoded (a lone surrogate). */
function svgDataUrl(source: string, root: SvgRoot, css: string): string | null {
  const themed =
    source.slice(root.from, root.close) +
    (root.xmlns ? "" : ` xmlns="${SVG_NS}"`) +
    ">" +
    (css ? `<style>${css}</style>` : "") +
    source.slice(root.close + 1);
  try {
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(themed)}`;
  } catch {
    return null;
  }
}

// ----- the view's look, read from the figure's own computed style -----

/**
 * The palette a figure may use, by name, and the Conversation view property each one takes its
 * value from (convview.css defines them all; convTheme.ts overrides them with the terminal's).
 */
const PALETTE: ReadonlyArray<readonly [name: string, from: string]> = [
  ["--fg", "--kbcv-fg"],
  ["--muted", "--kbcv-dim"],
  ["--border", "--kbcv-hair"],
  ["--surface", "--kbcv-tint"],
  ["--accent", "--kbcv-accent"],
  ["--success", "--kbcv-ansi-2"],
  ["--warning", "--kbcv-ansi-3"],
  ["--error", "--kbcv-ansi-1"],
  ["--c1", "--kbcv-accent"],
  ["--c2", "--kbcv-ansi-2"],
  ["--c3", "--kbcv-ansi-3"],
  ["--c4", "--kbcv-ansi-1"],
  ["--c5", "--kbcv-ansi-6"],
  ["--c6", "--kbcv-ansi-5"],
];

/**
 * A value the image can use on its own: colour syntax only (so it cannot end the `<style>` it is
 * written into) and no `var()` left in it (the image has no page to resolve one against).
 */
const concrete = (v: string): boolean => v !== "" && /^[#\w\s(),.%/+-]+$/.test(v) && !v.includes("var(");

/** The stylesheet spliced into an svg figure: the palette on `:root`, and `color` for `currentColor`. */
function paletteCss(host: HTMLElement): string {
  const cs = getComputedStyle(host);
  let vars = "";
  let fg = "";
  for (const [name, from] of PALETTE) {
    const v = cs.getPropertyValue(from).trim();
    if (!concrete(v)) continue;
    vars += `${name}:${v};`;
    if (name === "--fg") fg = v;
  }
  return (vars && `:root{${vars}}`) + (fg && `svg{color:${fg}}`);
}

const BLACK: [number, number, number] = [0, 0, 0];
/** The squared contrast against black at which a colour is as far from black as from white. */
const MID_SQ = 21;

/** Is the view dark? Its background against its text; one of them alone against mid grey; else dark. */
function appearanceOf(host: HTMLElement): SketchTheme {
  const cs = getComputedStyle(host);
  // Contrast against black rises with luminance, and is 0 for a colour that does not parse.
  const bg = contrastRatio(cs.getPropertyValue("--kbcv-bg"), BLACK);
  const fg = contrastRatio(cs.getPropertyValue("--kbcv-fg"), BLACK);
  if (bg && fg) return bg < fg ? "dark" : "light";
  if (bg) return bg * bg < MID_SQ ? "dark" : "light";
  if (fg) return fg * fg < MID_SQ ? "light" : "dark";
  return "dark";
}

/**
 * One reading of the host's look, null until the first read (a layout effect, so before paint).
 * Re-read when the app theme is applied and, a frame later, when the view's root restyles (that
 * is where convTheme.ts lands the terminal's palette, after the event). `read` must be stable;
 * null reads nothing. Call it from the component that renders the host: a child's layout effect
 * runs before an ancestor's ref is attached.
 */
function useLook(host: RefObject<HTMLElement | null>, read: ((el: HTMLElement) => string) | null): string | null {
  const [look, setLook] = useState<string | null>(null);
  useLayoutEffect(() => {
    const el = host.current;
    if (!el || !read) return;
    const refresh = (): void => setLook(read(el));
    refresh();
    let raf = 0;
    const later = (): void => {
      window.cancelAnimationFrame(raf);
      raf = window.requestAnimationFrame(refresh);
    };
    const now = (): void => {
      refresh();
      later();
    };
    window.addEventListener(THEME_APPLIED_EVENT, now);
    const view = el.closest(".kb-convview");
    let mo: MutationObserver | null = null;
    if (view && typeof MutationObserver !== "undefined") {
      mo = new MutationObserver(later);
      mo.observe(view, { attributes: true, attributeFilter: ["style"] });
    }
    return () => {
      window.removeEventListener(THEME_APPLIED_EVENT, now);
      window.cancelAnimationFrame(raf);
      mo?.disconnect();
    };
  }, [host, read]);
  return look;
}

/** True once the host has intersected the viewport (at once where there is no IntersectionObserver); it never goes back. */
function useSeen(host: RefObject<HTMLElement | null>, enabled: boolean): boolean {
  const [seen, setSeen] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const el = host.current;
    if (seen || !enabled || !el) return;
    const io = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) setSeen(true);
    });
    io.observe(el);
    return () => io.disconnect();
  }, [host, seen, enabled]);
  return seen;
}

// ----- the drawings -----

/**
 * The sandboxed frame. Mounted once the figure has been on screen and its theme is known, and
 * kept from then on: Source mode folds the wrapper to no height (it keeps its width, so a
 * re-render in the frame still lays out) instead of unmounting, and the diagram is not redrawn.
 */
function MermaidDrawing({
  source,
  theme,
  off,
  tall,
  onState,
}: {
  source: string;
  /** Null until the figure has been on screen and its look was read. */
  theme: SketchTheme | null;
  off: boolean;
  tall: boolean;
  onState: (state: SketchState) => void;
}): ReactElement | null {
  if (theme === null) {
    return off ? null : (
      <div className="kb-cvmd__figwait" data-testid="convfig-wait" style={{ height: SKETCH_MIN_HEIGHT }} aria-hidden="true" />
    );
  }
  return (
    <div className="kb-cvmd__figframe" data-testid="convfig-frame" data-off={off || undefined} aria-hidden={off || undefined}>
      <Sketch
        source={source}
        theme={theme}
        maxHeight={tall ? TALL_MAX_HEIGHT : SKETCH_MAX_HEIGHT}
        title="mermaid diagram"
        onState={onState}
      />
    </div>
  );
}

function SvgDrawing({
  source,
  root,
  css,
  onFail,
}: {
  source: string;
  root: SvgRoot;
  /** The palette stylesheet read from the view. */
  css: string;
  /** The image cannot be made or did not decode: the figure shows the source instead. */
  onFail: () => void;
}): ReactElement | null {
  const src = useMemo(() => svgDataUrl(source, root, css), [source, root, css]);
  useEffect(() => {
    if (src === null) onFail();
  }, [src]); // eslint-disable-line react-hooks/exhaustive-deps
  if (src === null) return null;
  return (
    <div className="kb-cvmd__figdraw">
      <img className="kb-cvmd__figimg" data-testid="convfig-img" alt="svg figure" decoding="async" src={src} onError={onFail} />
    </div>
  );
}

export function ConvFigure({
  kind,
  source,
  children,
  forceSource = false,
}: {
  kind: FigureKind;
  source: string;
  /** The bare code body of the same source (a <pre>). Shown in Source mode and when the figure cannot be drawn. */
  children: ReactNode;
  /** True while the find's query matches the source: Source mode is forced so the marks show. */
  forceSource?: boolean;
}): ReactElement {
  const host = useRef<HTMLDivElement | null>(null);
  const phone = useContext(ConvPhoneContext);
  const [wantSource, setWantSource] = useState(false);
  const [tall, setTall] = useState(false);
  // The svg source whose image failed; keyed by source so a changed fence is tried again.
  const [failed, setFailed] = useState<string | null>(null);
  const svg = useMemo(() => (kind === "svg" ? svgRootOf(source) : null), [kind, source]);
  const drawable = kind === "mermaid" || (svg !== null && failed !== source);
  const look = useLook(host, kind === "mermaid" ? appearanceOf : svg ? paletteCss : null);
  const seen = useSeen(host, kind === "mermaid");
  const theme: SketchTheme | null = kind === "mermaid" && seen && look !== null ? (look === "light" ? "light" : "dark") : null;

  // The mounted frame's word: waiting for it, heard from it, or the deadline passed first. The
  // deadline runs from the mount (theme known), only while waiting, and "ready" is final: a
  // frame that loaded once is never called unavailable, and a late one takes the note back.
  const [frame, setFrame] = useState<"waiting" | "ready" | "late">("waiting");
  const mounted = theme !== null;
  useEffect(() => {
    if (!mounted || frame !== "waiting") return;
    const t = window.setTimeout(() => setFrame("late"), FRAME_READY_MS);
    return () => window.clearTimeout(t);
  }, [mounted, frame]);
  const unavailable = frame === "late";
  const held = unavailable || forceSource;
  const showSource = !drawable || held || wantSource;

  const [copied, setCopied] = useState(false);
  const timer = useRef(0);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const onCopy = (): void => {
    void copyTextOk(source).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), COPIED_MS);
    });
  };

  return (
    <div className="kb-cvmd__fig" data-testid="convfig" data-kind={kind} ref={host}>
      <div className="kb-cvmd__fighead">
        <span className="kb-cvmd__figlabel">{kind}</span>
        <span className="kb-cvmd__figtools">
          <span className="kb-cvmd__figcopied" role="status" aria-live="polite" data-testid="convfig-copied">
            {copied ? "Copied" : ""}
          </span>
          {kind === "mermaid" && !showSource ? (
            <button
              type="button"
              className="kb-cvmd__figbtn"
              data-testid="convfig-expand"
              aria-pressed={tall}
              aria-label="Expand diagram"
              title={tall ? "Back to the usual height" : "Show more of a tall diagram"}
              onMouseDown={keepFocus}
              onClick={() => setTall((t) => !t)}
            >
              {tall ? <Icon.Collapse aria-hidden="true" focusable="false" /> : <Icon.Expand aria-hidden="true" focusable="false" />}
            </button>
          ) : null}
          {drawable ? (
            <button
              type="button"
              className="kb-cvmd__figbtn"
              data-testid="convfig-source"
              aria-pressed={showSource}
              aria-disabled={held || undefined}
              title={
                unavailable
                  ? "The drawing frame did not load"
                  : forceSource
                    ? "Held open by find"
                    : showSource
                      ? "Show the figure"
                      : "Show the source"
              }
              onMouseDown={keepFocus}
              onClick={held ? undefined : () => setWantSource((s) => !s)}
            >
              Source
            </button>
          ) : null}
          <button
            type="button"
            className="kb-cvmd__figbtn"
            data-testid="convfig-copy"
            aria-label="Copy source"
            title="Copy source"
            onMouseDown={keepFocus}
            onClick={onCopy}
          >
            <ConvIcon name={copied ? "codecopied" : "codecopy"} phone={phone} />
          </button>
        </span>
      </div>
      {kind === "mermaid" ? (
        <MermaidDrawing source={source} theme={theme} off={showSource} tall={tall} onState={() => setFrame("ready")} />
      ) : svg && look !== null && !showSource ? (
        <SvgDrawing source={source} root={svg} css={look} onFail={() => setFailed(source)} />
      ) : null}
      {unavailable ? (
        <p className="kb-cvmd__fignote" data-testid="convfig-unavailable">
          Diagram not drawn: the drawing frame did not load.
        </p>
      ) : null}
      {showSource ? children : null}
    </div>
  );
}
