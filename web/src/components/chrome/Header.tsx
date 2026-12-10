import { useEffect, useMemo, useRef, useState } from "react";
import { Link, matchPath, useLocation, useNavigate } from "react-router-dom";
import { type KbSummary } from "../../api/client";
import { useAnchors } from "../../hooks/useAnchors";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useInbox } from "../../hooks/useInbox";
import { useKbs } from "../../hooks/useKbs";
import { useActiveKb, useExplicitKb } from "../../hooks/useActiveKb";
import { useSavedQueries } from "../../hooks/useSavedQueries";
import { useUrl } from "../../hooks/useUrl";
import { cycleTheme, loadPrefs } from "../../api/prefs";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { IconBtn } from "@kb/ui/IconBtn";
import { useIsMobile } from "../../hooks/useIsMobile";
import { SlimSheet } from "./NavPanels";
import { withKb } from "../../lib/navItems";
import { useNavItems } from "../../hooks/useNavState";
import DoorStrip from "./DoorStrip";
import WaitingChip from "./WaitingChip";
import DeskPill from "./DeskPill";
import DaemonStatus from "./DaemonStatus";
import { Spine } from "@kb/ui/Spine";
import SiblingChip from "./SiblingChip";
import { useSiblingChip } from "../../hooks/useSiblingChip";

/// The Spine's "Search artifacts…" launcher is absent on /search, which has its
/// own big field (⌘K still opens the palette).
export function spineHasSearch(pathname: string): boolean {
  return !matchPath({ path: "/search", end: true }, pathname);
}

// kb2 redesign — Band-1 command bar, recomposed on the shared Spine (OL-L1).
//
// switcher = workspace pill + the doors (OL-L2, six since HUBDOOR) · scope = empty (L7) ·
// search = the launcher · right = identity/pills/capture/saved/keys/theme/
// settings/daemon status. The old footer StatusBar lives in `DaemonStatus`.
//
// Replaces the v0.6 TopBar. K3 will:
//   - light up the anchor pill from /api/anchors (cross-kb count)
//   - retire the standalone StaleAnchorsBadge once stale anchors
//     fold into the /anchors view's "stale" filter tab.
// Until then the pill mirrors the stale-anchors count (visible only
// when > 0) so the warm-amber affordance reads in the static screenshot
// without inventing a feature.
export default function Header({
  onOpenCmdk,
  onToggleDrawer,
  menuOpen = false,
  warnings = [],
}: {
  onOpenCmdk: () => void;
  onToggleDrawer: () => void;
  menuOpen?: boolean;
  /// Identity/environment-drift warnings for the daemon-status popover.
  warnings?: string[];
}) {
  const loc = useLocation();
  const showSpineSearch = spineHasSearch(loc.pathname);
  // PH2SHELLA - the phone Spine (<=860px). The Spine hides its whole `right`
  // slot there, so the one Capture node is rendered into the `crossing` slot
  // instead (never both: one DOM node, `capture.spec` locators stay unique), the
  // fake search input becomes an icon button, and the `?` key-help button (it
  // names key chords) is not rendered. Desktop renders today's tree exactly.
  const isMobile = useIsMobile();
  const { set, navigate } = useUrl();
  // OL-SIBL2 - the reader's Code chip; null everywhere else (and on mobile).
  const siblingChip = useSiblingChip();

  const { data: kbs = [] } = useKbs();
  // Resolved kb drives the workspace pill (never blank once kbs load); the
  // explicit kb (no first-kb fallback) is what the nav links carry, so an
  // unscoped view stays kb-less.
  const activeKb = useActiveKb() || "";
  const explicitKb = useExplicitKb();
  const navItems = useNavItems();
  // The reader (/a/:kb/*) and list detail (/lists/:kb/:id) own their kb in
  // the path, so switching the workspace there must LEAVE to the gallery —
  // the open item belongs to the old kb. Everywhere else we re-scope the
  // current section in place.
  const onPathKbRoute =
    !!matchPath({ path: "/a/:kb/*" }, loc.pathname) ||
    !!matchPath({ path: "/lists/:kb/:id" }, loc.pathname);

  const captureButton = (
    <button
      type="button"
      className="kb-iconbtn"
      data-kb-act="capture"
      title="Capture files or text"
      aria-label="capture"
      onClick={() => window.dispatchEvent(new CustomEvent("kb:capture.open"))}
    >
      <Icon.Plus />
    </button>
  );
  const keyhelpButton = (
    <button
      type="button"
      className="kb-iconbtn"
      data-kb-act="keyhelp"
      title="keyboard shortcuts (?)"
      aria-label="keyboard shortcuts"
      onClick={() => window.dispatchEvent(new CustomEvent("kb:keyhelp.toggle"))}
    >
      ?
    </button>
  );

  // OL-L1 — the bar is `@kb/ui/Spine` (44px). `div.kb-head` is a wrapper, not a
  // Spine prop: every pre-existing `.kb-head` selector (immersive hide, the
  // e2e specs) keeps resolving, and the Spine itself stays app-agnostic. The
  // Spine root already carries `role="banner"`. The mobile nav Sheet is
  // mounted by app.tsx, outside this wrapper, so its fixed scrim is not
  // trapped in the bar's stacking context.
  return (
    <div className="kb-head">
      <Spine
        switcher={
          <>
            <KbSelector
              kb={activeKb || "—"}
              kbs={kbs}
              scoped={explicitKb !== null}
              onChange={(name) => {
                if (onPathKbRoute) navigate(`/?kb=${encodeURIComponent(name)}`);
                else set("kb", name);
              }}
            />
            <DoorStrip
              items={navItems}
              pathname={loc.pathname}
              kb={explicitKb}
            />
          </>
        }
        search={
          // The Search page carries its own big field; ⌘K still opens the palette.
          showSpineSearch ? (
            isMobile ? (
              <IconBtn
                className="kb-iconbtn kb-spine-iconbtn"
                label="open search (cmd-k)"
                titleText="search"
                testId="spine-search"
                icon={<Icon.Search aria-hidden />}
                onClick={onOpenCmdk}
              />
            ) : (
              <button
                className="kb-search-mini"
                onClick={onOpenCmdk}
                aria-label="open search (cmd-k)"
                title="search (⌘K)"
              >
                <Icon.Search />
                <span className="kb-search-mini__placeholder">Search artifacts…</span>
                <kbd className="kbd">⌘K</kbd>
              </button>
            )
          ) : undefined
        }
        right={
          <>
            {/* v0.34 W — current attribution identity (edge/token/loopback).
                No login/logout affordance — the reverse proxy owns auth. */}
            <IdentityChip />
            <AnchorPill />
            <InboxPill />
            {/* LSC-4 — "N waiting": the operator shouldn't have to go look. */}
            <WaitingChip />
            <DeskPill />
            {/* C2 — first-class capture entry point (event `kb:capture.open`;
                App.tsx owns the CaptureSheet). The right slot is hidden
                <=860px, so on a phone this same node renders in `crossing`. */}
            {!isMobile && captureButton}
            <SavedQueriesButton />
            {/* SH.D.4 — the keyboard system's UI entry point; not rendered on a phone. */}
            {!isMobile && keyhelpButton}
            <ThemeToggle />
            <Link
              to="/settings"
              className={`kb-iconbtn ${loc.pathname === "/settings" ? "on" : ""}`}
              title="Settings"
              aria-label="Settings"
            >
              <Icon.Settings />
            </Link>
            <DaemonStatus warnings={warnings} />
          </>
        }
        crossing={
          isMobile ? (
            <>
              {siblingChip ? <SiblingChip model={siblingChip} /> : null}
              {captureButton}
            </>
          ) : siblingChip ? (
            <SiblingChip model={siblingChip} />
          ) : undefined
        }
        onMenu={onToggleDrawer}
        menuOpen={menuOpen}
        menuLabel="open menu"
        menuControls="kb-navsheet"
        menuIcon={<Icon.List aria-hidden="true" />}
      />
    </div>
  );
}

// v0.34 W — subtle current-user chip next to the workspace pill.
// `data-kb-identity` is the e2e lock-step selector (spa-multiuser.spec).
function IdentityChip() {
  const identity = useIdentity();
  if (!identity?.user) return null;
  const source = identity.identity_source || "unknown";
  return (
    <span
      className="kb-identity"
      data-kb-identity
      title={`identity source: ${source}`}
      aria-label={`signed in as ${identity.user}, identity source: ${source}`}
    >
      {identity.user}
    </span>
  );
}

// Anchor pill — warm-amber chip with ⚓ + count. Wired to the
// corkboard count via useAnchors (live-synced through anchor.added /
// anchor.removed SSE). The /anchors view's "Stale" tab handles stale
// comment anchors as a secondary concern; we no longer surface them
// in the Header to avoid the warm-amber pill flickering on indexer
// activity that the user doesn't need to react to right now.
function AnchorPill() {
  const { count } = useAnchors();
  // Carry the active space so the corkboard keeps the workspace pill put,
  // even though /anchors itself renders the cross-kb count.
  const kb = useExplicitKb();
  if (count === 0) return null;
  return (
    <Link
      to={withKb("/anchors", kb)}
      className="kb-anchor"
      title={`${count} anchored artifact${count === 1 ? "" : "s"}`}
    >
      <Icon.Anchor />
      <span>{count}</span>
    </Link>
  );
}

// Z4 — fleet-wide open-comments inbox pill. Speech-bubble glyph + the
// total open-comment count across every corpus, live-synced through the
// same ["inbox"] query the /inbox route reads (the SSE bridge invalidates
// it on comments.updated). Hidden at 0 (mirrors AnchorPill) so it only
// draws attention when there's something to triage.
function InboxPill() {
  const { totalOpen } = useInbox();
  if (totalOpen === 0) return null;
  return (
    <Link
      to="/inbox"
      className="kb-inbox"
      data-testid="header-inbox"
      title={`${totalOpen} open comment${totalOpen === 1 ? "" : "s"} across the fleet`}
      aria-label={`comments inbox: ${totalOpen} open`}
    >
      <Icon.Comment />
      <span>{totalOpen}</span>
    </Link>
  );
}

// v0.12 Q4 — saved-queries bookmark button + drop-down. Click the
// icon to open a popover: lists every saved query with a click-to-
// restore link + remove ✕; bottom row "+ save current" prompts for
// a name and stores the active URL.
function SavedQueriesButton() {
  const { queries, save, remove, matchesCurrent } = useSavedQueries();
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  const navigate = useNavigate();
  const here = matchesCurrent();

  useEffect(() => {
    if (!open) return;
    function onDocClick(e: MouseEvent) {
      if (!wrapRef.current?.contains(e.target as Node)) setOpen(false);
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") setOpen(false);
    }
    document.addEventListener("mousedown", onDocClick);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocClick);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const promptSave = () => {
    const name = window.prompt("Name this query:");
    if (name && save(name)) setOpen(false);
  };

  return (
    <div className="kb-saved-wrap" ref={wrapRef}>
      <button
        className={`kb-iconbtn ${here ? "on" : ""}`}
        title={
          here
            ? `saved query: ${here.name}`
            : queries.length
              ? `${queries.length} saved query${queries.length === 1 ? "" : "ies"}`
              : "saved queries"
        }
        aria-label="saved queries"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
      >
        <Icon.Bookmark />
      </button>
      {open && (
        <div className="kb-saved-pop" role="dialog" aria-label="saved queries">
          <div className="kb-saved-pop__head">Saved queries</div>
          {queries.length === 0 ? (
            <div className="kb-saved-pop__empty">none yet</div>
          ) : (
            <ul className="kb-saved-pop__list">
              {queries.map((q) => (
                <li key={q.name} className="kb-saved-pop__row">
                  <button
                    type="button"
                    className="kb-saved-pop__open"
                    onClick={() => {
                      navigate(q.path + q.search);
                      setOpen(false);
                    }}
                    title={`${q.path}${q.search}`}
                  >
                    {q.name}
                  </button>
                  <button
                    type="button"
                    className="kb-saved-pop__x"
                    onClick={(e) => {
                      e.stopPropagation();
                      remove(q.name);
                    }}
                    title="remove"
                    aria-label={`remove ${q.name}`}
                  >
                    <Icon.X />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <button
            type="button"
            className="kb-saved-pop__add"
            onClick={promptSave}
          >
            + save current query
          </button>
          <div className="kb-saved-pop__hint">
            Browser-local (localStorage). Daemon-side sync is v0.13.
          </div>
        </div>
      )}
    </div>
  );
}

function ThemeToggle() {
  const [theme, setTheme] = useState<string>(() => loadPrefs().theme);
  return (
    <button
      className="kb-iconbtn"
      onClick={() => {
        const next = cycleTheme();
        setTheme(next);
      }}
      title={`theme: ${theme} — click to cycle`}
      aria-label="cycle theme"
    >
      <Icon.Sun />
    </button>
  );
}

function KbSelector({
  kb,
  kbs,
  scoped,
  onChange,
}: {
  kb: string;
  kbs: KbSummary[];
  // K1 — false on a section view with no explicit kb: the pill is showing the
  // DEFAULT corpus, not a hard selection. Render it dimmed + "click to pin" so
  // the selector is honest about where you are, instead of silently implying
  // you picked the first kb. The displayed name stays the fallback (unchanged).
  scoped: boolean;
  onChange: (name: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  // PH2SHELLA - on a phone the picker is a slim sheet, not an anchored popover.
  // The pick still goes through `onChange` (the URL stays the one source of
  // truth, #33); only the surface differs.
  const isMobile = useIsMobile();
  const sorted = useMemo(
    () => [...kbs].sort((a, b) => a.name.localeCompare(b.name)),
    [kbs],
  );

  useEffect(() => {
    if (!open || isMobile) return;
    function onDocClick(e: MouseEvent) {
      if (!wrapRef.current?.contains(e.target as Node)) setOpen(false);
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") setOpen(false);
    }
    document.addEventListener("mousedown", onDocClick);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDocClick);
      document.removeEventListener("keydown", onKey);
    };
  }, [open, isMobile]);

  const Check = Icon[iconFor("resolve")];

  return (
    <div className="kb-selector-wrap" ref={wrapRef}>
      <button
        className={`kb-ws${scoped ? "" : " kb-ws--unscoped"}`}
        data-scope={scoped ? "one" : "unscoped"}
        onClick={() => setOpen((o) => !o)}
        aria-haspopup="listbox"
        aria-expanded={open}
        title={scoped ? undefined : "default scope — click to pin a corpus"}
      >
        <span className="kb-ws-k" aria-hidden="true">
          K
        </span>
        <span className="kb-ws-name">{kb}</span>
        <Icon.ChevDown />
      </button>
      {open && isMobile && (
        <SlimSheet title="Knowledge base" id="kb-picker" onClose={() => setOpen(false)}>
          {!scoped && (
            <p className="kb-picker__caption" data-testid="kb-picker-caption">
              Default corpus. Pick one to pin it.
            </p>
          )}
          <ul className="kb-picker" role="listbox" aria-label="knowledge base">
            {sorted.map((k) => (
              <li key={k.name}>
                <button
                  type="button"
                  role="option"
                  aria-selected={k.name === kb}
                  className={`kb-picker__row ${k.name === kb ? "is-on" : ""}`}
                  onClick={() => {
                    onChange(k.name);
                    setOpen(false);
                  }}
                >
                  <span className="kb-picker__check" aria-hidden="true">
                    {k.name === kb && <Check />}
                  </span>
                  <span className="kb-picker__name">{k.name}</span>
                  <span className="kb-picker__count">{k.doc_count}</span>
                </button>
              </li>
            ))}
          </ul>
        </SlimSheet>
      )}
      {open && !isMobile && sorted.length > 0 && (
        <ul className="kb-popover" role="listbox">
          {sorted.map((k) => (
            <li key={k.name}>
              <button
                role="option"
                aria-selected={k.name === kb}
                className={`kb-popover__item ${k.name === kb ? "is-on" : ""}`}
                onClick={() => {
                  onChange(k.name);
                  setOpen(false);
                }}
              >
                <span className="kb-popover__name">{k.name}</span>
                <span className="kb-popover__count">{k.doc_count}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
