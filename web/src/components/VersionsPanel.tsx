// Track V — the artifact Versions/Diff right-rail panel. Lists the version
// timeline (working tree + git commits and/or index snapshots, per the kb's
// mode) and diffs the selected older version against the working tree.
// Text (rendered prose, markup-agnostic) by default, with a raw-bytes toggle.

import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useVersions } from "../hooks/useVersions";
import { fetchDiff, type DiffHunk, type Version } from "../api/versions";
import { fetchArtifactHtml, isAbortError } from "../api/client";
import { bucketHunksBySection, extractHeadings, type HeadingEntry } from "../lib/galley";
import { resolveMemento } from "../lib/memento";
import { atFromLocalInput, localInputFromAt } from "../lib/asOf";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { StateCard } from "@kb/ui/StateCard";
import { useIsMobile } from "../hooks/useIsMobile";

const WORKING = "WORKING";

function fmtTs(ts: number): string {
  if (!ts) return "";
  const d = new Date(ts * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function sourceGlyph(s: Version["source"]): string {
  return s === "working" ? "✎" : s === "git" ? "●" : "○";
}

/// DK-COMMENTS - the desktop timeline draws the source as a CSS dot (filled = working tree, solid = git,
/// hollow = index snapshot), never as a text glyph. The phone keeps `sourceGlyph`.
function SourceDot({ source }: { source: Version["source"] }) {
  return <span className={`vp__dot vp__dot--${source}`} aria-hidden="true" />;
}

/// The file on disk is "now"; every other version has its own short id.
function versionName(v: Version): string {
  return v.source === "working" ? "now" : v.short;
}

function versionDesc(v: Version): string {
  if (v.source === "working") return "the file as it is";
  if (v.source === "index") return "indexed snapshot";
  const label = v.label || "(no message)";
  return v.author ? `${label} — ${v.author}` : label;
}

export default function VersionsPanel({
  kb,
  id,
  at = null,
  onOpenAsOf,
  initialFrom = null,
}: {
  kb: string;
  id: string;
  // CT-F6 — an optional Memento coordinate (`?at=<unix>`): read this
  // artifact as it stood at that instant. Resolved LOCALLY over the
  // timeline already in the query cache (lib/memento.ts, lock-step with
  // `kb_core::versions::resolve_memento`) — no extra fetch. Per-artifact
  // only: it selects a version, it does not filter or rank anything.
  at?: number | null;
  // OL TIME2 — "Open as of…": hand the picked instant (unix seconds, already
  // clamped to now) to the route, which writes `?at=` so the reader serves the
  // body as it stood. Omitted ⇒ the control is not rendered (a pane that has no
  // `?at=` coordinate of its own, e.g. the second pane).
  onOpenAsOf?: (at: number) => void;
  // OL IDEA2 — "View changes" from the since-visit banner: preselect this
  // version ref as the diff's `from`. Beats the `?at=` memento and the
  // default; an unknown ref falls back to today's default. `nonce` makes a
  // repeat click on the same ref re-apply the selection (and reset one the
  // user changed since).
  initialFrom?: { ref: string; nonce: number } | null;
}) {
  const { versions, mode, loading, error, refetch } = useVersions(kb, id, true);
  // PH2-TOOLS-B - phone only: no in-panel title, the diff mode is a 3-way icon segment, and
  // "Open as of" hides behind a clock button. Desktop renders the markup it always did.
  const isMobile = useIsMobile();
  const [openAsOfShown, setOpenAsOfShown] = useState(false);
  // DK-COMMENTS - desktop: the "Open as of" picker is a popover under the head's clock button.
  const headRef = useRef<HTMLElement | null>(null);
  const clockRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    if (isMobile || !openAsOfShown) return;
    const away = (ev: Event) => {
      if (headRef.current && ev.target instanceof Node && !headRef.current.contains(ev.target)) setOpenAsOfShown(false);
    };
    const esc = (ev: KeyboardEvent) => {
      if (ev.key !== "Escape") return;
      ev.stopPropagation();
      setOpenAsOfShown(false);
      clockRef.current?.focus();
    };
    const head = headRef.current;
    document.addEventListener("pointerdown", away, true);
    head?.addEventListener("keydown", esc);
    return () => {
      document.removeEventListener("pointerdown", away, true);
      head?.removeEventListener("keydown", esc);
    };
  }, [isMobile, openAsOfShown]);
  const [pick, setPick] = useState(() => (at === null ? "" : localInputFromAt(at)));
  useEffect(() => {
    setPick(at === null ? "" : localInputFromAt(at));
  }, [at, kb, id]);
  const pickedAt = atFromLocalInput(pick, Math.floor(Date.now() / 1000));
  const [from, setFrom] = useState<string | null>(null);
  // W2.14 — `viewMode` is the UI-level toggle (three positions); `galley` is
  // a display SKIN over text-mode data, never its own wire mode (the recon's
  // honest-join finding: raw mode's line numbers are exact only for `.html`
  // artifacts fetched over loopback, so galley stays text-mode-only
  // regardless of which of `text`/`raw` was last selected).
  const [viewMode, setViewMode] = useState<"text" | "raw" | "galley">("text");
  const wireMode: "text" | "raw" = viewMode === "raw" ? "raw" : "text";
  const [hunks, setHunks] = useState<DiffHunk[]>([]);
  const [diffLoading, setDiffLoading] = useState(false);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [diffTry, setDiffTry] = useState(0);
  // Galley's section headings — the served artifact HTML's ordered
  // `h1..h6[id]` list (lib/galley.ts). Independent fetch from the diff
  // itself; only kicked off while `viewMode === "galley"`.
  const [headings, setHeadings] = useState<HeadingEntry[]>([]);
  const [headingsLoading, setHeadingsLoading] = useState(false);
  const [headingsError, setHeadingsError] = useState<string | null>(null);

  // CT-F6 — the Memento resolution for `?at=`, or null when the reader
  // wasn't opened at an instant. `versions` is the façade's own
  // newest-first list, which is exactly `resolveMemento`'s precondition.
  const memento = useMemo(
    () => (at === null ? null : resolveMemento(versions, at)),
    [versions, at],
  );

  // Reset selection whenever the artifact — or the `?at=` coordinate —
  // changes. `at` is in the deps because a new instant is a new question:
  // the default selection below must re-derive rather than keep pointing at
  // the version the previous coordinate picked.
  useEffect(() => {
    setFrom(null);
    setHunks([]);
    setDiffError(null);
  }, [kb, id, at, initialFrom?.nonce]);

  // Default `from` = the most recent version older than the working tree, so
  // opening the panel shows "what changed last". CT-F6: with a resolved
  // `?at=`, that instant's version is the selection instead — the panel then
  // reads "everything that changed SINCE the artifact stood that way".
  // A memento that resolved to the WORKING tree (an instant at or after the
  // file's mtime) falls through to the default: the working tree is the
  // diff's `to` side and can never also be its `from`.
  useEffect(() => {
    if (from !== null) return;
    const requested = initialFrom
      ? versions.find((v) => v.ref === initialFrom.ref && v.source !== "working")
      : undefined;
    const resolved = memento?.version ?? null;
    const target =
      requested ??
      (resolved && resolved.source !== "working"
        ? resolved
        : versions.find((v) => v.source !== "working"));
    if (target) setFrom(target.ref);
  }, [versions, from, memento, initialFrom]);

  // (Re)fetch the diff whenever the selected version or wire mode changes.
  useEffect(() => {
    if (!from) {
      setHunks([]);
      return;
    }
    const ctl = new AbortController();
    setDiffLoading(true);
    setDiffError(null);
    fetchDiff(kb, id, from, WORKING, wireMode, ctl.signal)
      .then((r) => {
        if (ctl.signal.aborted) return;
        setHunks(r.hunks);
        setDiffLoading(false);
      })
      .catch((e) => {
        if (isAbortError(e) || ctl.signal.aborted) return;
        setDiffError(e instanceof Error ? e.message : String(e));
        setDiffLoading(false);
      });
    return () => ctl.abort();
  }, [kb, id, from, wireMode, diffTry]);

  // Galley's heading list — fetched only while the skin is active. No
  // AbortController here: `fetchArtifactHtml` doesn't take a signal (the
  // wider client doesn't support aborting this route today), so a stale
  // response is dropped via the `cancelled` flag instead.
  useEffect(() => {
    if (viewMode !== "galley") return;
    let cancelled = false;
    setHeadingsLoading(true);
    setHeadingsError(null);
    fetchArtifactHtml(kb, id)
      .then((html) => {
        if (cancelled) return;
        setHeadings(extractHeadings(html));
        setHeadingsLoading(false);
      })
      .catch((e) => {
        if (cancelled) return;
        setHeadingsError(e instanceof Error ? e.message : String(e));
        setHeadingsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [viewMode, kb, id]);

  const gallerySections = useMemo(
    () => (viewMode === "galley" ? bucketHunksBySection(hunks, headings) : []),
    [viewMode, hunks, headings],
  );

  const fromShort = versions.find((v) => v.ref === from)?.short ?? from;

  const noChanges = `No ${viewMode === "raw" ? "" : "text "}changes since ${fromShort}.`;

  // The timeline is one Tab stop (the row with focus, else the one compared),
  // the arrows move inside it. "now" is what they are compared with, not a choice.
  const [focusRef, setFocusRef] = useState<string | null>(null);
  const refs = useMemo(
    () => versions.filter((v) => v.source !== "working").map((v) => v.ref),
    [versions],
  );
  const stopRef = rovingStop(refs, focusRef, from);
  const onTimelineKey = (e: ReactKeyboardEvent<HTMLOListElement>) => {
    const rows = [...e.currentTarget.querySelectorAll<HTMLElement>(".vp__verbtn:not(:disabled)")];
    const next = rovingIndex(e.key, rows.findIndex((el) => el === document.activeElement), rows.length);
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    rows[next]?.focus();
  };

  const openAsOfForm = onOpenAsOf ? (
      <form
        className="vp__openas"
        data-testid="versions-open-as-of"
        onSubmit={(e) => {
          e.preventDefault();
          if (pickedAt !== null) {
            onOpenAsOf(pickedAt);
            if (!isMobile) setOpenAsOfShown(false);
          }
        }}
      >
        <label htmlFor="vp-openas-in">Open as of…</label>
        <input
          id="vp-openas-in"
          className="vp__openas-in"
          type="datetime-local"
          value={pick}
          max={localInputFromAt(Math.floor(Date.now() / 1000))}
          onChange={(e) => setPick(e.target.value)}
          data-testid="versions-open-as-of-input"
        />
        <button
          type="submit"
          className="vp__openas-btn"
          disabled={pickedAt === null}
          data-testid="versions-open-as-of-go"
        >
          open
        </button>
      </form>
  ) : null;

  return (
    <aside className="versions-panel" aria-label="versions">
      {isMobile ? (
        <header className="vp__head vp__head--phone">
          {mode && <span className="vp__mode" title={`versions come from: ${mode}`}>{mode}</span>}
          <div className="vp__toggle" role="group" aria-label="diff mode">
            <IconBtn
              className={viewMode === "text" ? "is-on" : ""}
              label="text"
              titleText="text diff"
              icon={<Icon.Doc aria-hidden="true" />}
              attrs={{ "data-cp-act": "text" }}
              aria-pressed={viewMode === "text"}
              onClick={() => setViewMode("text")}
            />
            <IconBtn
              className={viewMode === "raw" ? "is-on" : ""}
              label="raw"
              titleText="raw diff"
              icon={<Icon.Code aria-hidden="true" />}
              attrs={{ "data-cp-act": "raw" }}
              aria-pressed={viewMode === "raw"}
              onClick={() => setViewMode("raw")}
            />
            <IconBtn
              className={viewMode === "galley" ? "is-on" : ""}
              label="galley"
              titleText="galley proof: the same text diff, grouped by section"
              icon={<Icon.Press aria-hidden="true" />}
              attrs={{ "data-kb-act": "galley-toggle", "data-cp-act": "galley" }}
              aria-pressed={viewMode === "galley"}
              onClick={() => setViewMode("galley")}
            />
          </div>
          {onOpenAsOf && (
            <IconBtn
              className={`vp__openas-toggle${openAsOfShown ? " is-on" : ""}`}
              label="open as of"
              titleText="open as of a date"
              icon={<Icon.Clock aria-hidden="true" />}
              attrs={{ "data-cp-act": "open-as-of" }}
              aria-expanded={openAsOfShown}
              onClick={() => setOpenAsOfShown((o) => !o)}
            />
          )}
        </header>
      ) : (
      <header className="vp__head" ref={headRef}>
        <span className="vp__title">Versions</span>
        {mode && <span className="vp__mode" title={`versions come from: ${mode}`}>{mode}</span>}
        <div className="vp__toggle" role="group" aria-label="diff mode">
          <button
            type="button"
            className={viewMode === "text" ? "is-on" : ""}
            onClick={() => setViewMode("text")}
            aria-pressed={viewMode === "text"}
          >
            text
          </button>
          <button
            type="button"
            className={viewMode === "raw" ? "is-on" : ""}
            onClick={() => setViewMode("raw")}
            aria-pressed={viewMode === "raw"}
          >
            raw
          </button>
          <button
            type="button"
            data-kb-act="galley-toggle"
            className={viewMode === "galley" ? "is-on" : ""}
            onClick={() => setViewMode("galley")}
            aria-pressed={viewMode === "galley"}
            title="galley proof — the same text diff, grouped by section"
          >
            galley
          </button>
        </div>
        {onOpenAsOf && (
          <IconBtn
            ref={clockRef}
            className={`vp__openas-toggle${openAsOfShown ? " is-on" : ""}`}
            label="open as of"
            titleText="open as of a date"
            icon={<Icon.Clock aria-hidden="true" />}
            attrs={{ "data-kb-act": "open-as-of" }}
            aria-haspopup="dialog"
            aria-expanded={openAsOfShown}
            onClick={() => setOpenAsOfShown((o) => !o)}
          />
        )}
        {onOpenAsOf && openAsOfShown && <div className="vp__openas-pop" role="dialog" aria-label="open as of">{openAsOfForm}</div>}
        {/* v0.22 — the redundant ✕ is gone: the rail's versions icon toggles
            the panel (click again to close). */}
      </header>
      )}

      {onOpenAsOf && isMobile && openAsOfShown && openAsOfForm}

      {/* CT-F6 — the Memento banner. Renders only for a `?at=` reader and
          only once the timeline has loaded (resolving against an empty list
          would read as "nothing is that old" while it's merely pending).
          It states the relation explicitly — "nearest prior", never a bare
          version name — so an approximate answer can't be read as exact. */}
      {memento && !loading && !error && (
        <p
          className={`vp__memento${memento.version ? "" : " vp__memento--miss"}`}
          data-testid="versions-memento"
          title={
            isMobile
              ? `as it stood ${fmtTs(memento.atUnix)}${
                  memento.version
                    ? ` -> ${versionName(memento.version)} (${memento.exact ? "exact match" : "nearest prior version"}, ${fmtTs(memento.version.ts_unix)})`
                    : memento.oldestTsUnix === null
                      ? " - no recorded versions to resolve against"
                      : ` - no version is that old; the oldest is ${fmtTs(memento.oldestTsUnix)}`
                }`
              : undefined
          }
        >
          <span className="vp__memento-lab">as it stood</span>{" "}
          <time dateTime={new Date(memento.atUnix * 1000).toISOString()}>
            {fmtTs(memento.atUnix)}
          </time>
          {memento.version ? (
            <>
              {" → "}
              <span className="vp__memento-hit">
                {isMobile ? sourceGlyph(memento.version.source) : <SourceDot source={memento.version.source} />}{" "}
                {versionName(memento.version)}
              </span>{" "}
              <span className="vp__memento-rel">
                ({memento.exact ? "exact match" : "nearest prior version"},{" "}
                {fmtTs(memento.version.ts_unix)})
              </span>
            </>
          ) : (
            <>
              {" — "}
              <span className="vp__memento-rel">
                {memento.oldestTsUnix === null
                  ? "no recorded versions to resolve against"
                  : `no version is that old; the oldest is ${fmtTs(memento.oldestTsUnix)}`}
              </span>
            </>
          )}
        </p>
      )}

      <ol
        className="vp__timeline"
        onKeyDown={onTimelineKey}
        onBlur={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget)) setFocusRef(null);
        }}
      >
        {loading &&
          (isMobile ? (
            <li className="vp__hint">
              <StateCard kind="loading" title="loading…" size="inline" />
            </li>
          ) : (
            <li className="vp__hint">loading…</li>
          ))}
        {error && (
          <li className="vp__err" role="alert">
            Couldn't load the versions: {error}
            <button type="button" className="vp__retry" onClick={refetch}>
              Try again
            </button>
          </li>
        )}
        {!loading && !error && versions.length === 0 &&
          (isMobile ? (
            <li className="vp__hint">
              <StateCard kind="empty" title="no version history" size="inline" />
            </li>
          ) : (
            <li className="vp__hint">no version history</li>
          ))}
        {versions.map((v) => {
          const working = v.source === "working";
          const selected = v.ref === from;
          // CT-F6 — mark the row the `?at=` coordinate landed on, so the
          // answer is visible in the timeline rather than only asserted in
          // the banner above it. Narrowed to a local (rather than a `!`
          // re-assertion below) so the title text can't outlive the match.
          const mementoHit = memento?.version?.ref === v.ref ? memento : null;
          const isMemento = mementoHit !== null;
          return (
            <li
              key={v.ref}
              className={`vp__ver vp__ver--${v.source} ${selected ? "is-sel" : ""}${isMemento ? " is-memento" : ""}`}
            >
              <button
                type="button"
                className="vp__verbtn"
                disabled={working}
                aria-pressed={working ? undefined : selected}
                tabIndex={v.ref === stopRef ? 0 : -1}
                onFocus={() => setFocusRef(v.ref)}
                onClick={() => setFrom(v.ref)}
                title={
                  mementoHit
                    ? `the version that stood at ${fmtTs(mementoHit.atUnix)}${mementoHit.exact ? "" : " (nearest prior)"}`
                    : working
                      ? "the file as it is now"
                      : `compare ${v.short} with now`
                }
              >
                <span className="vp__glyph">
                  {isMobile ? sourceGlyph(v.source) : <SourceDot source={v.source} />}
                </span>
                <span className="vp__short">{versionName(v)}</span>
                <span className="vp__when">{fmtTs(v.ts_unix)}</span>
                <span className="vp__lbl">{versionDesc(v)}</span>
              </button>
            </li>
          );
        })}
      </ol>

      <div className="vp__diff">
        {from && (
          <div className="vp__diffhead">
            {fromShort} → now
          </div>
        )}
        {diffLoading &&
          (isMobile ? (
            <StateCard kind="loading" title="diffing…" size="inline" />
          ) : (
            <div className="vp__hint">diffing…</div>
          ))}
        {diffError && (
          <div className="vp__err" role="alert">
            Couldn't compare: {diffError}
            <button type="button" className="vp__retry" onClick={() => setDiffTry((n) => n + 1)}>
              Try again
            </button>
          </div>
        )}
        {!loading && !error && versions.length > 0 && refs.length === 0 && (
          <div className="vp__hint">No earlier version yet. The next change to the file makes one.</div>
        )}
        {viewMode === "galley" ? (
          <>
            {headingsLoading && (
              <div className="vp__hint">loading section headings…</div>
            )}
            {headingsError && <div className="vp__err">{headingsError}</div>}
            {!diffLoading &&
              !diffError &&
              !headingsLoading &&
              from &&
              gallerySections.length === 0 && (
                <div className="vp__hint">{noChanges}</div>
              )}
            {!headingsLoading &&
              gallerySections.map((sec, si) => (
                <section
                  className="vp__galley-sec"
                  key={sec.id ?? `unplaced-${si}`}
                >
                  <header className="vp__galley-head">
                    <span className="vp__galley-rule" aria-hidden="true" />
                    <h4 className="vp__galley-title">
                      {sec.title ?? "Unplaced changes"}
                    </h4>
                    <span className="vp__galley-rule" aria-hidden="true" />
                  </header>
                  {sec.hunks.map((h, hi) => (
                    <div
                      className="vp__galley-hunk"
                      key={`${h.old_start}-${h.new_start}-${hi}`}
                    >
                      {h.lines
                        .filter((ln) => ln.tag !== "equal")
                        .map((ln, li) => (
                          <div
                            className={`vp__proof vp__proof--${ln.tag}`}
                            key={li}
                          >
                            <span className="vp__proof-mark" aria-hidden="true">
                              {ln.tag === "insert" ? "‸" : "—"}
                            </span>
                            <span className="vp__proof-text">{ln.text}</span>
                          </div>
                        ))}
                    </div>
                  ))}
                </section>
              ))}
          </>
        ) : (
          <>
        {!diffLoading && !diffError && from && hunks.length === 0 && (
          <div className="vp__hint">{noChanges}</div>
        )}
        {hunks.map((h, hi) => (
          <div className="vp__hunk" key={`${h.old_start}-${h.new_start}-${hi}`}>
            <div className="vp__hunkhead">
              @@ -{h.old_start} +{h.new_start} @@
            </div>
            {h.lines.map((ln, li) => (
              <div className={`vp__line vp__line--${ln.tag}`} key={li}>
                <span className="vp__ln">{ln.old_lineno ?? ""}</span>
                <span className="vp__ln">{ln.new_lineno ?? ""}</span>
                <span className="vp__sign">
                  {ln.tag === "insert" ? "+" : ln.tag === "delete" ? "-" : " "}
                </span>
                <span className="vp__text">{ln.text}</span>
              </div>
            ))}
          </div>
        ))}
          </>
        )}
      </div>
    </aside>
  );
}
