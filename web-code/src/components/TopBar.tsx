import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { Link, useLocation, useMatch, useSearchParams } from "react-router";
import RepoPill from "./RepoPill";
import CurrentReviewChip from "./CurrentReviewChip";
import { PresenceChip } from "./PresencePulse";
import NavSheet from "./NavSheet";
import { Icon } from "./iconSet";
import TrailIndicator from "./trail/TrailIndicator";
import { SpaceHint } from "../commands/learn";
import { useExplicitRepo } from "../hooks/useActiveRepo";
import { useRepos } from "../hooks/useRepos";
import { useIsMobile } from "../hooks/useIsMobile";
import { loadLastRepo, loadTheme, loadThemeFamily } from "../lib/prefs";
import { AttentionMark } from "@kb/ui/AttentionMark";
import { DoorStrip, type DoorItem } from "@kb/ui/DoorStrip";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { SearchLauncher } from "@kb/ui/SearchLauncher";
import { Spine } from "@kb/ui/Spine";
import { useInboxAttention } from "../hooks/useInboxAttention";
import { useCurrentReview } from "../lib/currentReview";
import {
  NAV_ITEMS,
  inboxUrl,
  matchActiveNavItem,
  menuNeedsAttention,
  navTestAttr,
  resolveDoorRepo,
} from "../lib/navItems";
import { isReaderFilePath, parseLineParam, settingsUrl } from "../lib/codeUrl";
import SiblingDocChip, { useSiblingDocChip } from "./lens/SiblingDocChip";
import RefChip from "./RefChip";
import { ScopeSlot } from "./ScopeSlot";

// F1 — the ONE chrome bar shared by every route, mounted once at the app
// root (app.tsx), mirroring kb's own `Header` (also mounted once above
// `<Routes>` in `web/src/app.tsx`). OL-C1: the bar is `@kb/ui/Spine` —
// RepoPill + RefChip + four labelled doors (Code · Search · Review ·
// Collections) on the left, the omnibox button in the middle, status on the
// right; mobile (≤860px) puts every destination in a `@kb/ui/Sheet`.
// V70-A7 — the theme control is no longer a three-way cycle. `data-kbc-theme
// -toggle` keeps its name (and its place in the bar) but now opens the
// ThemePicker popover: a family catalogue is not a cycle, and reaching
// `light` from `system` used to cost two blind clicks. Two recon defects are
// fixed on the way: the glyph is now STATE-BEARING (Sun/Moon/Contrast, R11)
// and the button carries `aria-pressed` + `aria-expanded` instead of
// advertising its state only through a `title` attribute.

export default function TopBar() {
  const explicitRepo = useExplicitRepo();
  const isMobile = useIsMobile();
  const { pathname } = useLocation();
  const [sheetOpen, setSheetOpen] = useState(false);
  // PH2-CSHELL — the phone menu carries an attention mark when the inbox cache
  // (never fetched from here) has items or a review is current.
  const inboxAttention = useInboxAttention();
  // DK-CODE-A — the desktop Inbox icon carries the same cached count as a badge
  // (never fetched from here; null = unknown draws nothing).
  const inboxCount = inboxAttention ?? 0;
  const currentReview = useCurrentReview(explicitRepo ?? "");
  const menuMark = isMobile && menuNeedsAttention(inboxAttention, currentReview !== null);

  // OL-SIBL1 - on a reader FILE route the open file's citing doc crosses to kb
  // from the Spine's `crossing` slot. `useDocRefs` is the query CitedBy uses
  // (same key), disabled until a repo + path exist.
  const readerMatch = useMatch("/r/:repo/*");
  const [searchParams] = useSearchParams();
  const onReaderFile = readerMatch !== null && isReaderFilePath(pathname);
  const crossingModel = useSiblingDocChip(
    onReaderFile ? readerMatch.params.repo : undefined,
    onReaderFile ? readerMatch.params["*"] : undefined,
    parseLineParam(searchParams.get("line"))?.start ?? null,
  );

  // OL-P5 — the doors exist on EVERY page: they link to the explicit repo,
  // else the last repo the user was in, else the first configured one. The
  // repo pill's own dimming on unscoped views is unchanged (it reads
  // `useExplicitRepo`, not this).
  const { data: reposData } = useRepos();
  const doorRepo = resolveDoorRepo({
    explicit: explicitRepo,
    last: loadLastRepo(),
    repos: (reposData?.repos ?? []).map((r) => r.name),
  });
  const active = doorRepo ? matchActiveNavItem(pathname, doorRepo) : null;
  const inboxOn = pathname === "/~inbox";
  const settingsOn = pathname === settingsUrl();

  useEffect(() => {
    setSheetOpen(false);
  }, [pathname]);

  // OL-P5 — the Search page owns its own query field, so the Spine carries no
  // second one there (⌘K still opens the omnibox).
  const openSearch = () => window.dispatchEvent(new CustomEvent("kbc:omnibox.open"));
  const searchButton =
    pathname === "/search" ? undefined : isMobile ? (
      <button
        type="button"
        className="kbc-search-mini kbc-topbar__search"
        onClick={openSearch}
        aria-label="open search (cmd-k)"
        title="search (⌘K)"
      >
        {/* F5 — mobile (≤860px) hides the label + `⌘K` hint (a shortcut that's
            meaningless without a physical keyboard) and keeps just this icon,
            so the button stays a recognizable, ≥40px tap target instead of
            collapsing to a bare, unlabeled kbd. */}
        <Icon.Search />
        <span className="kbc-search-mini__label">Search…</span>
        <kbd>⌘K</kbd>
      </button>
    ) : (
      // DK-CODE-A — desktop: the shared launcher (same name, same title; the
      // `.kbc-topbar__search` hook belongs to the Search DOOR, not to this).
      <SearchLauncher
        label="Search…"
        ariaLabel="open search (cmd-k)"
        title="search (⌘K)"
        keys="⌘K"
        className="kbc-topbar__launcher"
        onClick={openSearch}
      />
    );

  // DK-CODE-A — the four doors as the shared `DoorStrip` (desktop only; the
  // phone's doors live in the NavSheet).
  const doorItems: DoorItem[] = doorRepo
    ? NAV_ITEMS.map((item) => {
        const ItemIcon = item.icon;
        return {
          id: item.key,
          label: item.label,
          icon: <ItemIcon aria-hidden />,
          href: item.url(doorRepo),
          active: active?.key === item.key,
          attrs: { [navTestAttr(item.key)]: "true" },
        };
      })
    : [];

  // OL-C1 — `<Spine>` is the one 44px bar. The `data-region="topbar"` wrapper
  // is what regions.spec / visual.spec settle on; the sheet is mounted OUTSIDE
  // it so its fixed scrim is not trapped in the bar's stacking context.
  return (
    <>
      <div className="kbc-topbar" data-region="topbar">
        <Spine
          scope={<ScopeSlot />}
          switcher={
            <>
              <RepoPill />
              <RefChip />
              {doorRepo && !isMobile && (
                <DoorStrip
                  items={doorItems}
                  ariaLabel="Sections"
                  renderLink={(item, node, linkProps) => (
                    // The `kbc-topbar__<key>` class is the door's long-standing hook (the
                    // probes and the touch spec select on it); it rides beside `kb-door`.
                    <Link
                      to={item.href ?? "/"}
                      {...linkProps}
                      className={`${linkProps.className} kbc-topbar__${item.id}`}
                    >
                      {node}
                    </Link>
                  )}
                />
              )}
            </>
          }
          search={searchButton}
          crossing={crossingModel ? <SiblingDocChip model={crossingModel} /> : undefined}
          right={
            !isMobile && (
              <>
                {/* V80-M3 — "which review am I working," hidden entirely when
                    unset. ≤860px it moves into the NavSheet instead. */}
                {explicitRepo && <CurrentReviewChip />}
                {/* OL PRES3 - agent activity in this repo; nothing when quiet. */}
                <PresenceChip repo={explicitRepo ?? undefined} />
                {/* D24 — "the only teaching chrome above the fold is a Space
                    hint and `?`". Hidden on mobile, where there is no
                    keyboard to teach (recon R9). */}
                <SpaceHint />
                {/* V74-L3b — the kbc-trail/1 opt-in's visible indicator; it
                    renders NOTHING on a daemon where `[trails] enabled` is
                    false (see the component's own rule 1). */}
                <TrailIndicator />
                <Link
                  to={inboxUrl("")}
                  className={iconBtnClass({
                    look: true,
                    badge: inboxCount > 0 ? inboxCount : undefined,
                    className: "kbc-iconbtn kbc-topbar__inbox",
                  })}
                  aria-label="Inbox"
                  aria-describedby={inboxCount > 0 ? "kbc-topbar-inbox-desc" : undefined}
                  title="Inbox"
                  aria-current={inboxOn ? "page" : undefined}
                  {...{ [navTestAttr("inbox")]: true }}
                  data-kbc-topbar-inbox-count={inboxCount > 0 ? inboxCount : undefined}
                >
                  <Icon.Inbox />
                  {inboxCount > 0 && (
                    <>
                      <span className="kb-ibtn__badge" aria-hidden="true">
                        {inboxCount}
                      </span>
                      <span className="kbc-topbar__sr" id="kbc-topbar-inbox-desc">
                        {inboxCount === 1 ? "1 needs attention" : `${inboxCount} need attention`}
                      </span>
                    </>
                  )}
                </Link>
                <Link
                  to={settingsUrl()}
                  className={iconBtnClass({ look: true, className: "kbc-iconbtn kbc-topbar__settings" })}
                  aria-label="Settings"
                  title="Settings"
                  aria-current={settingsOn ? "page" : undefined}
                  data-kbc-topbar-settings
                >
                  <Icon.Settings />
                </Link>
                <ThemeControl />
              </>
            )
          }
          onMenu={isMobile ? () => setSheetOpen((o) => !o) : undefined}
          menuOpen={sheetOpen}
          menuLabel="Open navigation"
          menuControls="kbc-navsheet"
          menuIcon={
            <>
              <Icon.List aria-hidden />
              {menuMark && (
                <span className="kbc-topbar__menumark" data-kbc-menu-attention>
                  <AttentionMark kind="asks" />
                </span>
              )}
            </>
          }
        />
      </div>
      {isMobile && (
        <NavSheet repo={doorRepo} open={sheetOpen} onClose={() => setSheetOpen(false)} />
      )}
    </>
  );
}

// Code-split: the picker pulls in the whole registry's metadata plus its own
// stylesheet, and the overwhelming majority of sessions never open it.
const ThemePicker = lazy(() => import("./ThemePicker"));

function ThemeControl() {
  const [theme, setTheme] = useState(() => loadTheme());
  const [family, setFamily] = useState(() => loadThemeFamily());
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement | null>(null);

  // V4.U5 — the mobile NavSheet row cycles the same appearance axis, so a
  // change from there must refresh this button (each control holds local
  // state; `kbc:theme.changed` is the one notification channel).
  useEffect(() => {
    const on = () => {
      setTheme(loadTheme());
      setFamily(loadThemeFamily());
    };
    window.addEventListener("kbc:theme.changed", on);
    return () => window.removeEventListener("kbc:theme.changed", on);
  }, []);

  // An outside click dismisses AND reverts (ThemePicker's own unmount effect
  // puts the persisted theme back), so a staged preview can never leak.
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!wrapRef.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  // R11 — the glyph now carries the state instead of only the title string.
  const Glyph = theme === "light" ? Icon.Sun : theme === "dark" ? Icon.Moon : Icon.Contrast;

  return (
    <div className="kbc-topbar__theme" ref={wrapRef}>
      <IconBtn
        className={iconBtnClass({ look: true, className: "kbc-iconbtn" })}
        label="choose theme"
        titleText={`theme: ${family} · ${theme} — click to choose`}
        icon={<Glyph />}
        attrs={{ "data-kbc-theme-toggle": "" }}
        onClick={() => setOpen((v) => !v)}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-pressed={open}
      />
      {open && (
        <Suspense fallback={null}>
          <ThemePicker onClose={() => setOpen(false)} />
        </Suspense>
      )}
    </div>
  );
}
