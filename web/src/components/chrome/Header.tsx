import { useEffect, useMemo, useRef, useState } from "react";
import { Link, matchPath, useLocation, useNavigate } from "react-router-dom";
import { type KbSummary } from "../../api/client";
import { useAnchors } from "../../hooks/useAnchors";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useInbox } from "../../hooks/useInbox";
import { useKbs } from "../../hooks/useKbs";
import { useActiveKb, useExplicitKb } from "../../hooks/useActiveKb";
import { useNavKb } from "../../hooks/useDocumentKb";
import { useSavedQueries } from "../../hooks/useSavedQueries";
import { useUrl } from "../../hooks/useUrl";
import { cycleTheme, loadPrefs, PREFS_CHANGED_EVENT } from "../../api/prefs";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { SearchLauncher } from "@kb/ui/SearchLauncher";
import { InlineNameField } from "@kb/ui/InlineNameField";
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
  // Resolved kb drives the workspace pill (never blank once kbs load) and the
  // explicit kb says whether it is in force. The doors carry `navKb`: a corpus
  // of documents only, null on an unscoped view.
  const activeKb = useActiveKb() || "";
  const explicitKb = useExplicitKb();
  const navKb = useNavKb();
  const navItems = useNavItems();
  // The reader (/a/:kb/*) and list detail (/lists/:kb/:id) own their kb in
  // the path, so switching the workspace there must LEAVE to the gallery —
  // the open item belongs to the old kb. Everywhere else we re-scope the
  // current section in place.
  const onPathKbRoute =
    !!matchPath({ path: "/a/:kb/*" }, loc.pathname) ||
    !!matchPath({ path: "/lists/:kb/:id" }, loc.pathname);

  // The phone's Capture node is frozen markup (`Header.phone.dom.test`): a plain `.kb-iconbtn`. The desktop
  // one is an `IconBtn` in the right cluster (DKSHELLA).
  const phoneCaptureButton = (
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
  const deskCaptureButton = (
    <IconBtn
      className={iconBtnClass({ look: true })}
      label="capture"
      titleText="Capture files or text"
      attrs={{ "data-kb-act": "capture" }}
      icon={<Icon.Plus aria-hidden />}
      onClick={() => window.dispatchEvent(new CustomEvent("kb:capture.open"))}
    />
  );
  const keyhelpButton = (
    <IconBtn
      className={iconBtnClass({ look: true })}
      label="keyboard shortcuts"
      titleText="keyboard shortcuts (?)"
      attrs={{ "data-kb-act": "keyhelp" }}
      icon={<Icon.Keyboard aria-hidden />}
      onClick={() => window.dispatchEvent(new CustomEvent("kb:keyhelp.toggle"))}
    />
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
              kb={navKb}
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
              <SearchLauncher
                className="kb-search-mini"
                label={<span className="kb-search-mini__placeholder">Search artifacts…</span>}
                ariaLabel="open search (cmd-k)"
                title="search (Ctrl K)"
                keys="Ctrl K"
                onClick={onOpenCmdk}
              />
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
            {!isMobile && deskCaptureButton}
            <SavedQueriesButton />
            {/* SH.D.4 — the keyboard system's UI entry point; not rendered on a phone. */}
            {!isMobile && keyhelpButton}
            <ThemeToggle />
            <Link
              to="/settings"
              className={iconBtnClass({ look: true, className: loc.pathname === "/settings" ? "on" : "" })}
              aria-current={loc.pathname === "/settings" ? "page" : undefined}
              title="Settings"
              aria-label="Settings"
            >
              <Icon.Settings aria-hidden />
            </Link>
            <DaemonStatus warnings={warnings} />
          </>
        }
        crossing={
          isMobile ? (
            <>
              {siblingChip ? <SiblingChip model={siblingChip} /> : null}
              {phoneCaptureButton}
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

// Anchor pill — a ghost chip with ⚓ + count (ink-mute). Wired to the
// corkboard count via useAnchors (live-synced through anchor.added /
// anchor.removed SSE). The /anchors view's "Stale" tab handles stale
// comment anchors as a secondary concern; we no longer surface them
// in the Header to avoid the pill flickering on indexer activity that the
// user doesn't need to react to right now. Hidden at zero (no node).
function AnchorPill() {
  const { count } = useAnchors();
  // Carry the active space so the corkboard keeps the workspace pill put,
  // even though /anchors itself renders the cross-kb count.
  const kb = useNavKb();
  if (count === 0) return null;
  const text = `${count} anchored artifact${count === 1 ? "" : "s"}`;
  return (
    <Link
      to={withKb("/anchors", kb)}
      className={iconBtnClass({ badge: count, className: "kb-anchor" })}
      title={text}
      aria-label={text}
    >
      <Icon.Anchor aria-hidden />
      <span className="kb-ibtn__badge" aria-hidden="true">
        {count}
      </span>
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
      className={iconBtnClass({ tone: "accent", badge: totalOpen, className: "kb-inbox" })}
      data-testid="header-inbox"
      title={`${totalOpen} open comment${totalOpen === 1 ? "" : "s"} across the fleet`}
      aria-label={`comments inbox: ${totalOpen} open`}
    >
      <Icon.Comment aria-hidden />
      <span className="kb-ibtn__badge" aria-hidden="true">
        {totalOpen}
      </span>
    </Link>
  );
}

// v0.12 Q4 — saved-queries bookmark button + menu. Each saved query is a menu
// row that restores it; each has a remove row; "Save current query" opens an
// inline name field (DKSHELLA: it replaces the browser's name dialog). Menu holds only
// items, so the name field is its own small surface beside the menu.
function SavedQueriesButton() {
  const { queries, save, remove, matchesCurrent } = useSavedQueries();
  const [naming, setNaming] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  const navigate = useNavigate();
  const here = matchesCurrent();

  useEffect(() => {
    if (!naming) return;
    function onDown(e: PointerEvent) {
      if (!wrapRef.current?.contains(e.target as Node)) setNaming(false);
    }
    document.addEventListener("pointerdown", onDown, true);
    return () => document.removeEventListener("pointerdown", onDown, true);
  }, [naming]);

  const items: MenuItem[] = [{ heading: "Saved queries" }];
  if (queries.length === 0) {
    items.push({ id: "none", label: "none yet", disabled: true, onSelect: () => {} });
  }
  for (const q of queries) {
    items.push({
      id: `open:${q.name}`,
      label: q.name,
      attrs: { title: `${q.path}${q.search}` },
      onSelect: () => navigate(q.path + q.search),
    });
  }
  if (queries.length > 0) {
    items.push({ rule: true }, { heading: "Remove" });
    for (const q of queries) {
      items.push({
        id: `rm:${q.name}`,
        label: `Remove ${q.name}`,
        icon: <Icon.X aria-hidden />,
        tone: "danger",
        onSelect: () => remove(q.name),
      });
    }
  }
  items.push({ rule: true });
  items.push({
    id: "save",
    label: "Save current query…",
    icon: <Icon.Plus aria-hidden />,
    attrs: { "data-testid": "saved-save-current-desk" },
    onSelect: () => setNaming(true),
  });

  return (
    <div
      className="kb-saved-wrap"
      ref={wrapRef}
      onBlur={(e) => {
        // Tab out of the wrapper closes the name field (the Menu handles its own focus-out). A null
        // relatedTarget (the menu item unmounting as the field opens) is not a departure.
        const to = e.relatedTarget as Node | null;
        if (naming && to && !e.currentTarget.contains(to)) setNaming(false);
      }}
    >
      <Menu
        align="end"
        items={items}
        trigger={{
          label: "saved queries",
          titleText: here
            ? `saved query: ${here.name}`
            : queries.length
              ? `${queries.length} saved query${queries.length === 1 ? "" : "ies"}`
              : "saved queries",
          icon: <Icon.Bookmark aria-hidden />,
          className: iconBtnClass({ look: true, className: here ? "on" : "" }),
        }}
      />
      {naming && (
        <div className="kb-menu__surface kb-menu__surface--end kb-saved-name" role="dialog" aria-label="save query">
          <InlineNameField
            label="Name this query"
            placeholder="Name this query"
            onConfirm={(name) => {
              if (save(name)) setNaming(false);
            }}
            onCancel={() => {
              setNaming(false);
              wrapRef.current?.querySelector<HTMLElement>(".kb-menu > button")?.focus();
            }}
          />
        </div>
      )}
    </div>
  );
}

// One click cycles dark -> light -> system. The icon follows the CURRENT
// appearance; the title names the NEXT one; the accessible name stays
// "cycle theme".
const NEXT_THEME: Record<string, string> = { dark: "light", light: "system", system: "dark" };

function ThemeToggle() {
  const [theme, setTheme] = useState<string>(() => loadPrefs().theme);
  // Cmdk and Settings change the theme through the same prefs store; re-read on its change signal (and on
  // `storage` for another tab) so the icon and title never go stale.
  useEffect(() => {
    const sync = () => setTheme(loadPrefs().theme);
    window.addEventListener(PREFS_CHANGED_EVENT, sync);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener(PREFS_CHANGED_EVENT, sync);
      window.removeEventListener("storage", sync);
    };
  }, []);
  const ThemeIcon = Icon[iconFor(theme === "light" ? "themeLight" : theme === "system" ? "themeAuto" : "themeDark")];
  return (
    <IconBtn
      className={iconBtnClass({ look: true })}
      label="cycle theme"
      titleText={`theme: ${theme} — click for ${NEXT_THEME[theme] ?? "dark"}`}
      icon={<ThemeIcon aria-hidden />}
      onClick={() => {
        const next = cycleTheme();
        setTheme(next);
      }}
    />
  );
}

function KbSelector(props: {
  kb: string;
  kbs: KbSummary[];
  // K1 — false on a section view with no explicit kb: the pill is showing the
  // DEFAULT corpus, not a hard selection. Render it dashed + "click to pin" so
  // the selector is honest about where you are, instead of silently implying
  // you picked the first kb. The displayed name stays the fallback (unchanged).
  scoped: boolean;
  onChange: (name: string) => void;
}) {
  // PH2SHELLA - on a phone the picker is a slim sheet, not an anchored popover.
  // The pick still goes through `onChange` (the URL stays the one source of
  // truth, #33); only the surface differs.
  const isMobile = useIsMobile();
  return isMobile ? <PhoneKbSelector {...props} /> : <DeskKbSelector {...props} />;
}

function useSortedKbs(kbs: KbSummary[]) {
  return useMemo(() => [...kbs].sort((a, b) => a.name.localeCompare(b.name)), [kbs]);
}

// Desktop: the shared Menu (listbox variant). Arrow keys move, Enter picks, Esc
// closes and returns focus to the pill. The `.kb-popover` class stays as a hook.
function DeskKbSelector({
  kb,
  kbs,
  scoped,
  onChange,
}: {
  kb: string;
  kbs: KbSummary[];
  scoped: boolean;
  onChange: (name: string) => void;
}) {
  const sorted = useSortedKbs(kbs);
  const Check = Icon[iconFor("resolve")];
  const items: MenuItem[] =
    sorted.length > 0
      ? sorted.map((k) => ({
          id: k.name,
          label: k.name,
          icon: k.name === kb ? <Check aria-hidden /> : <span className="kb-menu__nocheck" aria-hidden="true" />,
          ...(k.name === kb ? { className: "is-on" } : {}),
          attrs: { "aria-selected": String(k.name === kb), title: `${k.doc_count} artifacts` },
          onSelect: () => onChange(k.name),
        }))
      : [{ id: "none", label: "no knowledge bases", disabled: true, onSelect: () => {} }];
  return (
    <div className="kb-selector-wrap">
      <Menu
        variant="listbox"
        className="kb-popover"
        items={items}
        trigger={({ toggle, ref, aria, triggerId }) => (
          <button
            ref={ref}
            id={triggerId}
            type="button"
            className={`kb-ws${scoped ? "" : " kb-ws--unscoped"}`}
            data-scope={scoped ? "one" : "unscoped"}
            onClick={toggle}
            {...aria}
            title={scoped ? undefined : "default scope — click to pin a corpus"}
          >
            <span className="kb-ws-k" aria-hidden="true">
              K
            </span>
            <span className="kb-ws-name">{kb}</span>
            <Icon.ChevDown />
          </button>
        )}
      />
    </div>
  );
}

// Phone: the slim sheet. Frozen markup (`Header.phone.dom.test`).
function PhoneKbSelector({
  kb,
  kbs,
  scoped,
  onChange,
}: {
  kb: string;
  kbs: KbSummary[];
  scoped: boolean;
  onChange: (name: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const sorted = useSortedKbs(kbs);
  const Check = Icon[iconFor("resolve")];

  return (
    <div className="kb-selector-wrap">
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
      {open && (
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
    </div>
  );
}
