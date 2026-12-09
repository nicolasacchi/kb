import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { Link, useLocation } from "react-router";
import { AttentionMark } from "@kb/ui/AttentionMark";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useInboxAttention } from "../hooks/useInboxAttention";
import { settingsUrl } from "../lib/codeUrl";
import CurrentReviewChip from "./CurrentReviewChip";
import { Icon } from "./iconSet";
import { loadTheme, loadThemeFamily } from "../lib/prefs";
import { NAV_ITEMS, inboxUrl, matchActiveNavItem, navTestAttr } from "../lib/navItems";

// OL-C1 / PH2-CSHELL — the mobile (≤860px) navigation, on the shared
// `@kb/ui/Sheet` (scrim, drag handle, Esc, focus trap and body-scroll lock all
// come from it). Mounted only when `useIsMobile` is true (TopBar's gate).
// Three rows: the four doors as a 4-up icon-over-label grid; the current-review
// chip (only while a review is current); and three 44 px icon cells (Inbox,
// Settings, Theme). The sheet is content-sized (`peek="fit"`) so the top of the
// page stays free for the scrim tap. Route change closes it (parent + local).

// V70-A7 — the same picker the TopBar opens, rendered as a bottom sheet.
const ThemePicker = lazy(() => import("./ThemePicker"));

export default function NavSheet({
  repo,
  open,
  onClose,
}: {
  /// The explicit repo, or `null` on a repo-less route (Home, Inbox): the
  /// doors need a repo, Inbox and the theme cell do not.
  repo: string | null;
  open: boolean;
  onClose: () => void;
}) {
  const { pathname } = useLocation();
  const attention = useInboxAttention();
  const [detent, setDetent] = useState<Detent>("peek");
  const [theme, setTheme] = useState(() => loadTheme());
  const [family, setFamily] = useState(() => loadThemeFamily());
  const [pickerOpen, setPickerOpen] = useState(false);

  // V4.U5 — mirror changes made elsewhere while the sheet is open
  // (`kbc:theme.changed` is the one channel).
  useEffect(() => {
    const on = () => {
      setTheme(loadTheme());
      setFamily(loadThemeFamily());
    };
    window.addEventListener("kbc:theme.changed", on);
    return () => window.removeEventListener("kbc:theme.changed", on);
  }, []);

  // Every open starts at the peek detent, not wherever the last one ended.
  useEffect(() => {
    if (open) setDetent("peek");
    else setPickerOpen(false);
  }, [open]);

  const prevPath = useRef(pathname);
  useEffect(() => {
    if (prevPath.current === pathname) return;
    prevPath.current = pathname;
    onClose();
  }, [pathname, onClose]);

  const active = repo ? matchActiveNavItem(pathname, repo) : null;
  const inboxOn = pathname === "/~inbox";
  const settingsOn = pathname === settingsUrl();
  const ThemeGlyph = theme === "light" ? Icon.Sun : theme === "dark" ? Icon.Moon : Icon.Contrast;

  return (
    <Sheet
      open={open}
      detent={detent}
      onDetentChange={setDetent}
      onClose={onClose}
      title="Navigate"
      titleHidden
      slim
      id="kbc-navsheet"
      peek="fit"
      full="92vh"
    >
      <div data-kbc-navsheet>
        {repo && (
          <div className="kbc-navsheet__doors" data-kbc-nav-doors>
            {NAV_ITEMS.map((item) => {
              const on = active?.key === item.key;
              const ItemIcon = item.icon;
              return (
                <Link
                  key={item.key}
                  to={item.url(repo)}
                  className={"kbc-navsheet__row kbc-navsheet__door" + (on ? " is-active" : "")}
                  aria-current={on ? "page" : undefined}
                  {...{ [navTestAttr(item.key)]: true }}
                  data-kbc-nav-row={item.key}
                  onClick={onClose}
                >
                  <ItemIcon aria-hidden />
                  <span className="kbc-navsheet__door-label">{item.label}</span>
                </Link>
              );
            })}
          </div>
        )}
        {/* V80-M3 — the current-review chip's mobile home (≤860px moves it
            out of the TopBar into this sheet). Renders nothing when no
            review is current for the explicit repo. */}
        <CurrentReviewChip variant="sheet" onNavigate={onClose} />
        <div className="kbc-navsheet__cells" data-kbc-nav-cells>
          <Link
            to={inboxUrl("")}
            className={"kbc-navsheet__cell" + (inboxOn ? " is-active" : "")}
            aria-current={inboxOn ? "page" : undefined}
            aria-label={attention !== null && attention > 0 ? "Inbox, needs you" : "Inbox"}
            title="Inbox"
            {...{ [navTestAttr("inbox")]: true }}
            data-kbc-nav-row="inbox"
            onClick={onClose}
          >
            <Icon.Inbox aria-hidden />
            {attention !== null && attention > 0 && (
              <span className="kbc-navsheet__cell-mark">
                <AttentionMark kind="asks" />
              </span>
            )}
          </Link>
          <Link
            to={settingsUrl()}
            className={"kbc-navsheet__cell" + (settingsOn ? " is-active" : "")}
            aria-current={settingsOn ? "page" : undefined}
            aria-label="Settings"
            title="Settings"
            data-kbc-nav-row="settings"
            onClick={onClose}
          >
            <Icon.Settings aria-hidden />
          </Link>
          {/* V70-A7 — Theme opens the same ThemePicker the TopBar uses,
              rendered as a bottom sheet; light/dark/system live inside it
              (the old "tap to cycle" row is gone). */}
          <button
            type="button"
            className="kbc-navsheet__cell"
            data-kbc-nav-theme-picker
            aria-label="Theme"
            title={`Theme: ${family} · ${theme}`}
            aria-haspopup="dialog"
            aria-expanded={pickerOpen}
            onClick={() => setPickerOpen(true)}
          >
            <ThemeGlyph aria-hidden />
          </button>
        </div>
        {pickerOpen && (
          <Suspense fallback={null}>
            <ThemePicker asSheet onClose={() => setPickerOpen(false)} />
          </Suspense>
        )}
      </div>
    </Sheet>
  );
}
