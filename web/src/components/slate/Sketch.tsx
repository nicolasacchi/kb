import { useEffect, useRef, useState } from "react";
import { connectRenderer } from "./sketchRenderer";

// The sandboxed drawing frame (design §10 "Drawings").
//
// SECURITY, and the reason this is an iframe at all: `sandbox="allow-scripts"`
// WITHOUT `allow-same-origin` gives the frame an OPAQUE origin — no cookies,
// no storage, no access to the parent DOM, and no way back into the SPA
// except a postMessage the parent validates. Mermaid is a large renderer
// that parses attacker-shaped text (a post body written by another session);
// running it inside the SPA document would mean adding a raw-SVG sink to the
// page that deliberately has none (CommentBody's "no rehype-raw" posture).
// So mermaid runs only in `web/sketch.html` (+ `src/sketch/main.ts`, a
// Vite entry of its own) and the SPA never imports it.
//
// The handshake, exactly as §9's last lines pin it:
//   frame → parent  { type: "kb-sketch/1", ready: true }
//   parent → frame  { type: "kb-sketch/1", source }        (targetOrigin "*")
//   frame → parent  { type: "kb-sketch/1", height }
// `targetOrigin` MUST be "*": the frame's origin is opaque, so there is no
// literal origin string to name. That is safe here precisely because the
// frame is sandboxed — the only thing we send it is text it was going to
// render anyway. In the other direction we CANNOT check `event.origin` (it
// is "null" for every opaque frame and for a hostile one alike), so the
// parent authenticates by OBJECT IDENTITY instead:
// `event.source === iframe.contentWindow` — a window reference no other
// document can forge.
//
// This frame shows a diagram; it does not run mermaid. The page's ONE renderer
// (sketchRenderer.ts, a hidden frame of the same sandboxed document) draws for
// all of them, and this component passes the messages between the two:
//   frame → parent  { want: true }            answered { renderer: true } once
//                                             the renderer is up, then `ready`;
//                                             { renderer: false } if it did not load
//   frame → parent  { draw, source, theme, width }
//   parent → frame  { drawn, svg | error }
// So `ready` still means "a diagram can be drawn here", and a renderer that never
// loads still means a frame that never says it.
//
// CVRICH1 - the Conversation view's figures reuse this frame and pass a
// `theme`; the parent-to-frame message then carries it as a third field. With
// no `theme` the message is byte-identical to the one above (the slate board
// sends none), and the frame keeps its dark default.

const PROTOCOL = "kb-sketch/1";
/// Height cap (§10): taller diagrams scroll inside the frame.
export const SKETCH_MAX_HEIGHT = 480;
/// The frame's height until the diagram reports its own.
export const SKETCH_MIN_HEIGHT = 48;

export type SketchTheme = "dark" | "light";
/// What the frame has told its parent so far: its script graph loaded
/// ("ready"), then a diagram (or its error text) was laid out ("drawn").
export type SketchState = "ready" | "drawn";

const envelope = (source: string, theme: SketchTheme | undefined) =>
  theme === undefined ? { type: PROTOCOL, source } : { type: PROTOCOL, source, theme };

export default function Sketch({
  source,
  seq,
  theme,
  maxHeight = SKETCH_MAX_HEIGHT,
  title,
  onState,
}: {
  source: string;
  /// The post's sequence number — the frame's accessible title.
  seq?: number;
  /// The mermaid theme to draw with; omitted = the frame's own dark default.
  theme?: SketchTheme;
  /// Height cap in px; taller diagrams scroll inside the frame.
  maxHeight?: number;
  /// The frame's accessible title, when the caller has a better one than `seq`.
  title?: string;
  /// "ready" once, on the frame's first ready message; "drawn" on every
  /// height report. A frame that never comes up reports neither, which
  /// is how a caller tells. Reported only: nothing here depends on it.
  onState?: (state: SketchState) => void;
}) {
  const ref = useRef<HTMLIFrameElement>(null);
  // The diagram's own reported height; the cap is applied at render, so a
  // changed `maxHeight` needs no new report from the frame.
  const [content, setContent] = useState(SKETCH_MIN_HEIGHT);
  const height = Math.max(SKETCH_MIN_HEIGHT, Math.min(maxHeight, content));
  const sourceRef = useRef(source);
  sourceRef.current = source;
  const themeRef = useRef(theme);
  themeRef.current = theme;
  const onStateRef = useRef(onState);
  onStateRef.current = onState;
  const readySeen = useRef(false);

  useEffect(() => {
    const renderer = connectRenderer((message) =>
      ref.current?.contentWindow?.postMessage({ type: PROTOCOL, ...message }, "*"),
    );
    function onMessage(e: MessageEvent) {
      // Object-identity check — see the module comment. An opaque origin
      // reports `event.origin === "null"`, which is unforgeable-adjacent at
      // best; the window reference is the real gate.
      const frame = ref.current;
      if (!frame || e.source !== frame.contentWindow) return;
      const d = e.data as {
        type?: string;
        ready?: boolean;
        height?: number;
        want?: boolean;
        draw?: number;
        source?: string;
        theme?: string;
        width?: number;
      } | null;
      if (!d || d.type !== PROTOCOL) return;
      if (d.want) {
        renderer.want();
        return;
      }
      if (typeof d.draw === "number") {
        renderer.draw({
          draw: d.draw,
          source: d.source ?? "",
          theme: d.theme ?? "dark",
          width: d.width ?? 0,
        });
        return;
      }
      if (d.ready) {
        frame.contentWindow?.postMessage(
          envelope(sourceRef.current, themeRef.current),
          "*",
        );
        if (!readySeen.current) {
          readySeen.current = true;
          onStateRef.current?.("ready");
        }
        return;
      }
      if (typeof d.height === "number" && Number.isFinite(d.height)) {
        setContent(Math.ceil(d.height));
        onStateRef.current?.("drawn");
      }
    }
    window.addEventListener("message", onMessage);
    return () => {
      window.removeEventListener("message", onMessage);
      renderer.close();
    };
  }, []);

  // A source (or theme) change after `ready` re-sends without remounting the
  // frame.
  useEffect(() => {
    ref.current?.contentWindow?.postMessage(envelope(source, theme), "*");
  }, [source, theme]);

  return (
    <div className="slate-sketch">
      <iframe
        ref={ref}
        className="slate-sketch__frame"
        // EXACTLY "allow-scripts" — asserted by the Playwright spec. Adding
        // allow-same-origin here would hand the frame the SPA's origin and
        // undo every guarantee in the module comment.
        sandbox="allow-scripts"
        src="/sketch.html"
        title={title ?? (seq === undefined ? "sketch" : `sketch #${seq}`)}
        style={{ height }}
        loading="lazy"
      />
    </div>
  );
}
