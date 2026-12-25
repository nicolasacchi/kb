import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { useTocSpyState } from "../hooks/useTocSpyState";
import { artifactOrigin, isOriginOfArtifact } from "../lib/artifactHost";
import { artifactHref } from "../lib/artifactHref";
import { isTocHeadings, type TocHeading } from "../lib/frameMessages";
import { toast } from "../lib/toast";
import { Icon } from "@kb/ui/icons";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import AddToListButton from "./lists/AddToListButton";
import type { ReadingSummary } from "../api/reading";

// v0.12 P3 — TOC mini-spy overlay.
//
// Subscribes to the artifact runtime's `kb:toc` + `kb:section`
// postMessages (P3-side counterpart to the runtime's scroll capture).
// Renders a compact right-edge strip listing each heading; the active
// section gets an accent border-left. Clicking a row posts
// `kb:scroll-to-id` back to the iframe.
//
// Reader control: a binary toggle (expanded ↔ shrunk) persisted
// globally via `useTocSpyState`. Header click in expanded; rail
// click in shrunk — and the `g t` chord from HotkeyRoot does the
// same. A document with fewer than two headings has nothing to list, so
// it shows no rail regardless of stored state.
//
// The index never lies over the page by itself. With room beside the page
// it stands in its own gutter; without (a narrow window, a wide dock, two
// panes) it is the thin rail, and opening it is one look: a jump, Escape or
// a press outside closes it again.

/** The page's box must be this wide for the index to stand beside the page (its gutter takes 194 px of it). */
export const TOC_ROOM_PX = 860;

/** The whole heading, and in words what the row's shade and mark say. */
function rowTitle(text: string, state: string | undefined, stopped: boolean): string {
  const said = [
    ...(state ? [STATE_WORD[state] ?? state] : []),
    ...(stopped ? ["you stopped here"] : []),
  ];
  return said.length > 0 ? `${text} (${said.join(", ")})` : text;
}

/** Is there room beside the page? The box is the frame's parent; unmeasured (0) counts as room. */
function useRoom(iframeRef: RefObject<HTMLIFrameElement | null>): boolean {
  const [room, setRoom] = useState(true);
  useLayoutEffect(() => {
    const box = iframeRef.current?.parentElement;
    if (!box) return;
    const measure = () =>
      setRoom(box.offsetWidth === 0 || box.offsetWidth >= TOC_ROOM_PX);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(box);
    return () => ro.disconnect();
  }, [iframeRef]);
  return room;
}

const STATE_WORD: Record<string, string> = {
  read: "read",
  skim: "skimmed",
  unseen: "not read yet",
};

export default function TocSpy({
  iframeRef,
  hostSuffix,
  summary,
  kb,
  relPath,
  artifactId,
}: {
  iframeRef: RefObject<HTMLIFrameElement | null>;
  hostSuffix: string;
  // RP-track — when present, each TOC row is shaded by its reading state
  // (read / skim / unseen) with intensity scaled by dwell, and the
  // stop-point gets a marker. Joined on the heading id.
  summary?: ReadingSummary | null;
  // RLs1 — the artifact's address, for the per-row copy-section-link
  // (`?sec=<heading-id>` permalink). The heading ids the runtime emits
  // are the same id space `?sec=` (and list Section anchors) target.
  kb: string;
  relPath: string;
  // RLs4 — for the per-row add-section-to-reading-list picker.
  artifactId: string;
}) {
  const [toc, setToc] = useState<TocHeading[]>([]);
  const [active, setActive] = useState<string | null>(null);
  const room = useRoom(iframeRef);
  const { state, advance, setState } = useTocSpyState(!room);
  const over = !room && state === "expanded";

  useEffect(() => {
    function onMessage(e: MessageEvent) {
      // W3.P-a — EXACT origin, not the suffix-only trust boundary: with two
      // artifact panes on screen every artifact iframe passes the suffix
      // check, so a suffix-only guard would let the other pane's TOC /
      // active-section overwrite this spy's.
      if (!isOriginOfArtifact(e.origin, artifactId, kb, hostSuffix)) return;
      const data = e.data as { kind?: string; toc?: unknown; id?: unknown } | null;
      if (!data || typeof data !== "object" || !data.kind) return;
      if (data.kind === "kb:toc" && isTocHeadings(data.toc)) {
        setToc(data.toc);
      } else if (data.kind === "kb:section" && typeof data.id === "string") {
        setActive(data.id);
      }
    }
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [hostSuffix, artifactId, kb]);

  // Another artifact: never show the previous one's headings.
  useEffect(() => {
    setToc([]);
    setActive(null);
  }, [artifactId]);

  // Every heading: the list scrolls by itself and follows the page.
  const items = toc;
  const ids = useMemo(() => items.map((h) => h.id), [items]);

  // RP-track — join the reading summary onto the TOC by heading id (the
  // runtime's live DOM id, shared on both sides). Unknown ids render unshaded
  // (degrade). `--kb-dwell` (0..1) scales the heat by dwell vs the most-dwelt
  // section. These hooks run before the empty-TOC early return so hook order
  // stays stable.
  const secById = useMemo(() => {
    const m = new Map<string, { state: string; dwell: number }>();
    for (const s of summary?.sections ?? []) {
      m.set(s.section_id, { state: s.state, dwell: s.dwell_ms });
    }
    return m;
  }, [summary]);
  const maxDwell = useMemo(() => {
    let mx = 1;
    for (const s of summary?.sections ?? []) mx = Math.max(mx, s.dwell_ms);
    return mx;
  }, [summary]);
  const stopId = summary?.stopped_at?.section_id ?? null;

  // One Tab stop for the whole list: the row with focus, else the section on
  // screen. Only the row in use (focus or pointer) carries its two verbs.
  const [focusId, setFocusId] = useState<string | null>(null);
  const [hoverId, setHoverId] = useState<string | null>(null);
  const stop = rovingStop(ids, focusId, active);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const toggleRef = useRef<HTMLButtonElement | null>(null);
  const refocus = useRef(false);
  // The toggle is another element in each state, so focus is carried over.
  const flip = useCallback(() => {
    refocus.current = true;
    advance();
  }, [advance]);
  useEffect(() => {
    if (over) {
      refocus.current = false;
      rootRef.current
        ?.querySelector<HTMLElement>('.kb-toc-spy__item[tabindex="0"]')
        ?.focus();
      return;
    }
    if (!refocus.current) return;
    refocus.current = false;
    toggleRef.current?.focus();
  }, [state, over]);

  // Open over the page: a press outside closes it, and so does one inside the
  // frame, which this document only sees as losing the focus.
  useEffect(() => {
    if (!over) return;
    const close = () => setState("shrunk");
    const away = (e: PointerEvent) => {
      if (e.target instanceof Node && !rootRef.current?.contains(e.target)) close();
    };
    document.addEventListener("pointerdown", away, true);
    window.addEventListener("blur", close);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      window.removeEventListener("blur", close);
    };
  }, [over, setState]);

  // Keep the section on screen in view in a list longer than its box, unless
  // the reader is looking through the list.
  useEffect(() => {
    const box = rootRef.current;
    const row = box?.querySelector('.kb-toc-spy__item[aria-current="location"]');
    if (!box || !row || box.matches(":hover")) return;
    const b = box.getBoundingClientRect();
    const r = row.getBoundingClientRect();
    if (r.top < b.top) box.scrollTop -= b.top - r.top;
    else if (r.bottom > b.bottom) box.scrollTop += r.bottom - b.bottom;
  }, [active, items, state]);

  if (items.length < 2) return null;

  if (state === "shrunk") {
    return (
      <button
        ref={toggleRef}
        type="button"
        className="kb-toc-spy kb-toc-spy--shrunk"
        onClick={flip}
        aria-label="expand topics"
        title="expand Topics (g t)"
      >
        <span className="kb-toc-spy__rune">Topics</span>
      </button>
    );
  }

  const jumpTo = (id: string) => {
    const frame = iframeRef.current?.contentWindow;
    if (!frame) return;
    try {
      // Target the artifact's own origin (not "*") — invariant #7.
      frame.postMessage(
        { kind: "kb:scroll-to-id", id },
        artifactOrigin(artifactId, kb, hostSuffix),
      );
    } catch (e) {
      console.warn("[toc] postMessage failed", e);
    }
    if (over) flip();
  };

  // RLs1 — copy a `?sec=` section permalink (the clipboard may be denied in
  // non-https, so the outcome is said).
  const copySectionLink = async (id: string) => {
    try {
      await navigator.clipboard.writeText(
        window.location.origin + artifactHref(kb, relPath, { sec: id }),
      );
      toast.ok("link copied");
    } catch {
      toast.err("copy failed");
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (over && e.key === "Escape") {
      // This layer only: the reader's own Escape handlers listen further up.
      e.preventDefault();
      e.stopPropagation();
      flip();
      return;
    }
    if (!(e.target instanceof HTMLElement) || !e.target.matches(".kb-toc-spy__item")) return;
    const next = rovingIndex(e.key, stop === null ? -1 : ids.indexOf(stop), ids.length);
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.querySelectorAll<HTMLElement>(".kb-toc-spy__item")[next]?.focus();
  };

  return (
    <div
      ref={rootRef}
      className={`kb-toc-spy${over ? " kb-toc-spy--over" : ""}`}
      role="navigation"
      aria-label="table of contents"
      onKeyDown={onKeyDown}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setFocusId(null);
      }}
    >
      <button
        ref={toggleRef}
        type="button"
        className="kb-toc-spy__head"
        onClick={flip}
        title="shrink Topics (g t)"
        aria-label="shrink topics"
      >
        Topics
      </button>
      {items.map((h) => {
        const sec = secById.get(h.id);
        const heat = sec ? sec.dwell / maxDwell : 0;
        const cls = [
          "kb-toc-spy__item",
          `kb-toc-spy__item--l${h.level}`,
          h.id === active ? "is-on" : "",
          sec ? `kb-toc-spy__item--${sec.state}` : "",
          h.id === stopId ? "is-stop" : "",
        ]
          .filter(Boolean)
          .join(" ");
        return (
          // A row wraps the jump button + the hover-revealed copy button
          // (buttons can't nest, so the row is a div).
          <div
            key={h.id}
            className="kb-toc-spy__row"
            onMouseEnter={() => setHoverId(h.id)}
            onMouseLeave={() => setHoverId(null)}
            onFocus={() => setFocusId(h.id)}
          >
            <button
              type="button"
              className={cls}
              tabIndex={h.id === stop ? 0 : -1}
              aria-current={h.id === active ? "location" : undefined}
              style={
                sec ? ({ "--kb-dwell": heat } as CSSProperties) : undefined
              }
              onClick={() => jumpTo(h.id)}
              title={rowTitle(h.text, sec?.state, h.id === stopId)}
            >
              <span className="kb-toc-spy__txt">{h.text}</span>
            </button>
            {(h.id === focusId || h.id === hoverId) && (
              <span className="kb-toc-spy__acts">
                <button
                  type="button"
                  className="kb-toc-spy__copy"
                  onClick={() => void copySectionLink(h.id)}
                  title="copy link to this section"
                  aria-label={`copy link to section ${h.text}`}
                >
                  <Icon.Copy />
                </button>
                <AddToListButton
                  kb={kb}
                  artifactId={artifactId}
                  anchor={{ kind: "section", id: h.id, tag: null, snippet: null }}
                  variant="icon"
                />
              </span>
            )}
          </div>
        );
      })}
    </div>
  );
}
