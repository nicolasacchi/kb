import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { excludeArtifact } from "../../api/client";
import { galleryUrl } from "../../lib/galleryUrl";
import { toast } from "../../lib/toast";
import { artifactDownloadUrl, triggerDownload } from "../../lib/download";
import { useConfirm } from "../ConfirmProvider";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { showIconHint } from "../../lib/iconHint";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useAnchors } from "../../hooks/useAnchors";
import { artifactHref } from "../../lib/artifactHref";
import { withKb } from "../../lib/navItems";
import { getLastGalleryUrl } from "../../lib/lastGalleryUrl";
import { flowLabel, truncateLabel, type FlowEntry } from "../../lib/flowStack";
import AddToListButton from "../lists/AddToListButton";
import EbookModal from "../EbookModal";
import ShareModal from "../ShareModal";
import FolderCrumbLinks from "../FolderCrumbLinks";

// v0.10 P1 — Detail-route ContextBar.
//
// Replaces the QueryRibbon row on /a/:kb/* with a per-artifact chrome
// strip: back-to-gallery chip → folder/file breadcrumb (+ optional ⌂
// index badge) → optional #N of total counter → prev/next buttons →
// action cluster (anchor / copy link / ↗ open in tab).
//
// Lives inside Detail's own DOM (Detail mounts it above the iframe);
// QueryRibbon stays null on this route so the chrome shell's auto
// grid row collapses.
//
// Prev/next + #N counter are hooks the caller provides — Detail wires
// them to the current `?q=` selection in P3 / S2; until then the
// counter is hidden and the nav buttons fall through to anchor-driven
// j/k handlers (no-op until rebound).
export default function ContextBar({
  kb,
  id,
  title,
  folder,
  filename,
  isIndex,
  sourceRelative,
  position,
  total,
  onPrev,
  onNext,
  reviewActive = false,
  annotateMode = false,
  onToggleAnnotate,
  commentCount = 0,
  inspectorOpen = false,
  onToggleInspector,
  onFullscreen,
  onOpenComments,
  bareUrl,
  folio = false,
  onToggleFolio,
  reading,
  splitMode,
  onSplit,
  flow,
}: {
  kb: string;
  id: string;
  title: string;
  folder?: string | null;
  filename: string;
  isIndex: boolean;
  sourceRelative: string;
  /// 1-based position in the current selection. Undefined = no
  /// selection context (P3 ships the wiring).
  position?: number;
  total?: number;
  onPrev?: () => void;
  onNext?: () => void;
  /// v0.12 X1 finish — comments-aware actions folded in from the
  /// retired FloatingPill. When `reviewActive` is true the chrome
  /// renders pencil (annotate) + panel toggles; commentCount drives
  /// the badge.
  reviewActive?: boolean;
  annotateMode?: boolean;
  onToggleAnnotate?: () => void;
  commentCount?: number;
  /// Mobile-only (v0.23) — the SINGLE reader-tools entry on a phone. The
  /// inspector rail is the desktop default right column but CSS-collapsed on a
  /// phone; this toggle raises the SAME rail (inspector sub-tabs + comments +
  /// versions) as one bottom sheet, so every panel switches from within it —
  /// there is no longer a separate comments/versions button in the header.
  /// commentCount badges it so the reader sees pending review at a glance.
  inspectorOpen?: boolean;
  onToggleInspector?: () => void;
  /// U1 — icon-only fullscreen (immersive read) trigger. Detail owns the
  /// `immersive` state; this is the canonical desktop control (replaces the
  /// old ↗ open-in-tab primary slot). The raw cross-origin tab returns as a
  /// demoted link in the inspector "About" sub-panel (I1).
  onFullscreen?: () => void;
  /// PH2-BAR (phone only) - the Comment icon of the one-row phone bar: raises
  /// the reader-tools sheet on its comments tab. Absent => no icon (no active
  /// review means no comments panel to open). Desktop ignores it.
  onOpenComments?: () => void;
  /// v0.22 — the BARE artifact origin (`<id>.artifacts.<suffix>/…`), opened in
  /// a new tab next to fullscreen: no SPA chrome, just the scrubbed artifact.
  /// `rel=noreferrer` makes the daemon's referrer-gated bounce skip so it
  /// renders bare. Absent ⇒ the button is hidden.
  bareUrl?: string;
  /// W2.7 — folio reading density (`?view=folio`): centered measure + a
  /// running header/colophon around the canvas (see FolioChrome.tsx). Same
  /// "one home per action" slot as fullscreen (invariant #30); no keybind —
  /// `f` is reserved for the Wave-2 hint-mode toggle elsewhere.
  folio?: boolean;
  onToggleFolio?: () => void;
  /// OL READ2 - reading mode (kb's house voice on the artifact, live, via the
  /// iframe runtime). Absent => no row (native notes, panes with no iframe).
  /// `pressed` is the runtime's last ACK, not the click; `unsuitable` is the
  /// caption of a page the runtime declined (row disabled, caption shown).
  /// First in the menu: on a phone this is the strongest daily action.
  reading?: {
    pressed: boolean;
    unsuitable?: string | null;
    onToggle: () => void;
  };
  /// W3.P-b — the two-pane compare split (`?pane2=`, see lib/paneUrl.ts).
  /// ContextBar IS per-pane chrome (unlike the inspector rail, which stays a
  /// route-level singleton — invariant #30), so each pane renders its own
  /// verb: `"open"` on the primary ("open beside"), `"close"` on the second
  /// pane ("close this pane"). Absent (`onSplit` undefined) ⇒ no button —
  /// which is how mobile and a no-sibling artifact opt out.
  splitMode?: "open" | "close";
  onSplit?: () => void;
  /// link-flow — the READING FLOW return chip (`lib/flowStack.ts`). Rendered
  /// only for the PRIMARY pane and only while the stack is non-empty: "↩
  /// <title you came from>", plus a depth badge and (desktop) a hover
  /// popover listing the whole descent. It lives HERE, beside the other
  /// per-artifact verbs, rather than as a 7th inspector sub-tab (#30 — the
  /// rail is a route-level singleton and its count stays 6).
  /// `entries` is oldest-first; the TOP (where a plain back goes) is last.
  flow?: {
    entries: readonly FlowEntry[];
    onBack: () => void;
    /// Jump `depth` rows down the stack (0 = the top — same as `onBack`).
    onJump: (depth: number) => void;
  };
}) {
  const navigate = useNavigate();
  // OL R2 — "Exclude from index" moved here from the inspector rail. The
  // confirm modal is the one destructive-prompt host (invariant #32); on
  // success we leave the reader for the kb gallery, since the KeepUserData
  // cascade is about to pull this doc from the index (the detail queries
  // would 404 on the SSE invalidation).
  const confirm = useConfirm();
  const [excluding, setExcluding] = useState(false);
  const onExclude = async () => {
    const ok = await confirm({
      title: "Exclude from index?",
      body: `Exclude “${title || sourceRelative}” from search and the gallery? The file stays on disk and its comments + reading history survive — re-include it any time from Settings → Excluded.`,
      confirmLabel: "Exclude",
    });
    if (!ok) return;
    setExcluding(true);
    excludeArtifact(kb, sourceRelative)
      .then(() => {
        toast.ok("excluded from index");
        navigate(galleryUrl(kb));
      })
      .catch((err) =>
        toast.err(
          `exclude failed: ${err instanceof Error ? err.message : String(err)}`,
        ),
      )
      .finally(() => setExcluding(false));
  };
  const { isAnchored, toggle } = useAnchors();
  const anchored = isAnchored(kb, id);
  const [shareOpen, setShareOpen] = useState(false);
  const [ebookOpen, setEbookOpen] = useState(false);
  // Desktop hover popover over the flow chip. Plain component state — an
  // ephemeral hover surface is not a place (#23/#35: no URL param), and the
  // popover is CSS-hidden on a phone, where the chip is tap-to-go-back.
  const [flowOpen, setFlowOpen] = useState(false);
  // U1 — transient copy-link feedback: the clipboard write used to succeed
  // (or fail) silently. "ok" swaps the icon to a check + label to "copied";
  // "fail" surfaces the denied-clipboard case instead of mystifying the user.
  const [copyState, setCopyState] = useState<"idle" | "ok" | "fail">("idle");
  // PH2-BAR - phone: the More sheet's own open state, and the branch switch.
  // The desktop tree below is untouched; only `isMobile` picks the phone bar.
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);

  const copyLink = async (): Promise<boolean> => {
    try {
      const here = window.location.origin + artifactHref(kb, sourceRelative);
      await navigator.clipboard.writeText(here);
      setCopyState("ok");
      return true;
    } catch {
      // Clipboard API may be denied in iframes / non-https — surface it.
      setCopyState("fail");
      return false;
    }
  };

  useEffect(() => {
    if (copyState === "idle") return;
    const t = setTimeout(() => setCopyState("idle"), 1500);
    return () => clearTimeout(t);
  }, [copyState]);

  if (isMobile) {
    const unsuitable = reading?.unsuitable ?? undefined;
    // A phone has no keys to name, so a row's second line is only ever a fact.
    const navCaption =
      position !== undefined && total !== undefined
        ? `${position} of ${total.toLocaleString()}`
        : undefined;
    const act = (a: string) => ({ "data-kb-act": a });
    // The bar cuts a long title; here it can be read whole.
    const rows: MoreRow[] = [{ kind: "heading", label: title || filename }];
    if (onPrev)
      rows.push({
        label: "Previous artifact",
        icon: <Icon.ArrowUp aria-hidden="true" />,
        caption: navCaption,
        attrs: act("prev"),
        onSelect: onPrev,
      });
    if (onNext)
      rows.push({
        label: "Next artifact",
        icon: <Icon.ArrowDown aria-hidden="true" />,
        caption: navCaption,
        attrs: act("next"),
        onSelect: onNext,
      });
    if (reviewActive && onToggleAnnotate)
      rows.push({
        label: annotateMode ? "Stop annotating" : "Annotate",
        icon: <Icon.Pen aria-hidden="true" />,
        pressed: annotateMode,
        attrs: act("annotate"),
        onSelect: onToggleAnnotate,
      });
    if (reading)
      rows.push({
        label: "Reading mode",
        icon: <Icon.Type aria-hidden="true" />,
        caption: unsuitable,
        pressed: reading.pressed,
        disabled: !!unsuitable,
        attrs: act("reading"),
        onSelect: reading.onToggle,
      });
    rows.push(
      {
        label: "Add to list",
        icon: <Icon.Tasks aria-hidden="true" />,
        attrs: act("add-to-list"),
        // The list sheet is AddToListButton's own (headless on a phone); the
        // More sheet closes in the same tick, so the two never stack.
        onSelect: () => window.dispatchEvent(new Event("kb:add-to-list.open")),
      },
      {
        label: "Share",
        icon: <Icon.Share aria-hidden="true" />,
        attrs: act("share"),
        onSelect: () => setShareOpen(true),
      },
      {
        label: anchored ? "Anchored" : "Anchor",
        icon: <Icon.Anchor aria-hidden="true" />,
        pressed: anchored,
        attrs: act("anchor"),
        onSelect: () => toggle(kb, id),
      },
      {
        label:
          copyState === "ok"
            ? "Copied"
            : copyState === "fail"
              ? "Copy failed"
              : "Copy link",
        icon:
          copyState === "ok" ? (
            <Icon.Check aria-hidden="true" />
          ) : (
            <Icon.Copy aria-hidden="true" />
          ),
        attrs: act("copy-link"),
        // Stays open so the "Copied" / "Copy failed" feedback is readable.
        keepOpen: true,
        onSelect: () => void copyLink(),
      },
    );
    if (onToggleFolio)
      rows.push({
        label: "Folio reading",
        icon: <Icon.BookOpen aria-hidden="true" />,
        pressed: folio,
        attrs: act("folio"),
        onSelect: onToggleFolio,
      });
    rows.push({
      label: "Full screen",
      icon: <Icon.Expand aria-hidden="true" />,
      attrs: act("fullscreen"),
      onSelect: () => onFullscreen?.(),
    });
    if (bareUrl)
      rows.push({
        label: "Open bare",
        icon: <Icon.External aria-hidden="true" />,
        href: bareUrl,
        attrs: act("bare"),
      });
    rows.push(
      {
        label: "Download",
        icon: <Icon.Download aria-hidden="true" />,
        attrs: act("download"),
        onSelect: () => triggerDownload(artifactDownloadUrl(kb, id)),
      },
      {
        label: "Make an ebook",
        icon: <Icon.OpenInReader aria-hidden="true" />,
        attrs: act("ebook"),
        onSelect: () => setEbookOpen(true),
      },
      {
        label: excluding ? "Excluding\u2026" : "Exclude from index",
        icon: <Icon.EyeOff aria-hidden="true" />,
        danger: true,
        attrs: act("exclude"),
        onSelect: () => void onExclude(),
      },
    );
    if (flow && flow.entries.length > 0) {
      const newestFirst = [...flow.entries].reverse();
      rows.push({
        label: `Return to ${truncateLabel(flowLabel(newestFirst[0]))}`,
        icon: <Icon.Undo aria-hidden="true" />,
        attrs: act("flow-back"),
        onSelect: flow.onBack,
      });
      newestFirst.forEach((e, i) =>
        rows.push({
          label: flowLabel(e),
          icon: <Icon.ArrowLeft aria-hidden="true" />,
          caption: e.sec ? `\u00a7 ${e.sec}` : undefined,
          attrs: act(`flow-jump-${i}`),
          onSelect: () => flow.onJump(i),
        }),
      );
    }
    const toolsLabel = `reader tools${
      commentCount > 0
        ? `, ${commentCount} open comment${commentCount === 1 ? "" : "s"}`
        : ""
    }`;
    return (
      <div
        className="kb-ctxbar kb-ctxbar--phone"
        role="navigation"
        aria-label="artifact context"
      >
        <IconBtn
          className="kb-ctxbar__back"
          label="back to recent"
          titleText="back to recent (Esc)"
          onHint={showIconHint}
          icon={<Icon.ArrowLeft aria-hidden="true" />}
          onClick={() => {
            const last = getLastGalleryUrl();
            navigate(last && last.kb === kb ? last.url : withKb("/", kb));
          }}
        />
        <span className="kb-ctxbar__title" title={title || filename}>
          {title || filename}
        </span>
        <IconBtn
          className="kb-ctxbar__act kb-ctxbar__act--icon"
          label="full screen"
          titleText="read full screen (o)"
          onHint={showIconHint}
          icon={<Icon.Expand aria-hidden="true" />}
          attrs={act("fullscreen")}
          onClick={() => onFullscreen?.()}
        />
        {onOpenComments && (
          <IconBtn
            className="kb-ctxbar__act kb-ctxbar__act--icon"
            label={
              commentCount > 0 ? `comments, ${commentCount} open` : "comments"
            }
            icon={<Icon.Comment aria-hidden="true" />}
            badge={commentCount > 0 ? commentCount : undefined}
            attrs={act("comments")}
            onClick={onOpenComments}
          />
        )}
        {onToggleInspector && (
          <IconBtn
            className={`kb-ctxbar__act kb-ctxbar__act--icon kb-ctxbar__act--mobile${inspectorOpen ? " is-on" : ""}`}
            label={toolsLabel}
            titleText={inspectorOpen ? "hide reader tools" : "reader tools"}
            icon={<Icon.Tools aria-hidden="true" />}
            attrs={act("inspect")}
            aria-pressed={inspectorOpen}
            aria-expanded={inspectorOpen}
            aria-haspopup="dialog"
            aria-controls="kb-reader-sheet"
            onClick={onToggleInspector}
          />
        )}
        <IconBtn
          className={`kb-ctxbar__act kb-ctxbar__act--icon${moreOpen ? " is-on" : ""}`}
          label="more actions"
          icon={<Icon.More aria-hidden="true" />}
          attrs={act("more")}
          onHint={showIconHint}
          aria-haspopup="dialog"
          aria-expanded={moreOpen}
          onClick={() => setMoreOpen(true)}
        />
        {/* Headless on a phone: owns the list sheet and the Cmdk event. */}
        <AddToListButton kb={kb} artifactId={id} />
        <MoreSheet
          open={moreOpen}
          onClose={() => setMoreOpen(false)}
          title="more actions"
          rows={rows}
          renderLink={(href, children, className, onNavigate) => (
            <a
              href={href}
              target="_blank"
              rel="noopener noreferrer"
              className={className}
              data-kb-act="bare"
              onClick={onNavigate}
            >
              {children}
            </a>
          )}
        />
        {shareOpen && (
          <ShareModal
            kb={kb}
            target={sourceRelative}
            folder={folder}
            allowPage
            onClose={() => setShareOpen(false)}
          />
        )}
        {ebookOpen && (
          <EbookModal
            kb={kb}
            target={sourceRelative}
            onClose={() => setEbookOpen(false)}
          />
        )}
      </div>
    );
  }

  // DK-READER: the desktop bar's More verbs, as one `Menu`. Every row keeps its
  // `data-kb-act` (attrs) and its key (Keycap); an on/off row is a
  // menuitemcheckbox (a menuitem may not carry aria-pressed) plus `is-on`.
  const deskAct = (a: string, on?: boolean): Record<string, string> => ({
    "data-kb-act": a,
    ...(on === undefined
      ? {}
      : { role: "menuitemcheckbox", "aria-checked": String(on) }),
  });
  const moreItems: MenuItem[] = [];
  if (reading)
    moreItems.push({
      id: "reading",
      label: "Reading mode",
      icon: <Icon.Type aria-hidden="true" />,
      keys: "r",
      attrs: deskAct("reading", reading.pressed),
      className: reading.pressed ? "is-on" : undefined,
      disabled: !!reading.unsuitable,
      reason: reading.unsuitable ?? undefined,
      onSelect: reading.onToggle,
    });
  moreItems.push(
    {
      id: "anchor",
      label: anchored ? "Anchored" : "Anchor",
      icon: <Icon.Anchor aria-hidden="true" />,
      keys: "a",
      attrs: deskAct("anchor", anchored),
      className: anchored ? "is-on" : undefined,
      onSelect: () => toggle(kb, id),
    },
    {
      id: "copy-link",
      label: "Copy link",
      icon: <Icon.Copy aria-hidden="true" />,
      attrs: deskAct("copy-link"),
      // The menu closes on select, so the outcome is a toast (the old row kept
      // the menu open to say "Copied").
      onSelect: () =>
        void copyLink().then((ok) =>
          ok ? toast.ok("link copied") : toast.err("copy failed"),
        ),
    },
  );
  if (onSplit)
    moreItems.push({
      id: "split",
      label: splitMode === "close" ? "Close this pane" : "Open beside",
      icon:
        splitMode === "close" ? (
          <Icon.X aria-hidden="true" />
        ) : (
          <Icon.SplitView aria-hidden="true" />
        ),
      keys: splitMode === "close" ? "w q" : "w v",
      attrs: deskAct("split"),
      onSelect: onSplit,
    });
  if (onToggleFolio)
    moreItems.push({
      id: "folio",
      label: "Folio reading",
      icon: <Icon.File aria-hidden="true" />,
      attrs: deskAct("folio", folio),
      className: folio ? "is-on" : undefined,
      onSelect: onToggleFolio,
    });
  moreItems.push({
    id: "fullscreen",
    label: "Full screen",
    icon: <Icon.Expand aria-hidden="true" />,
    keys: "o",
    attrs: deskAct("fullscreen"),
    onSelect: () => onFullscreen?.(),
  });
  if (bareUrl)
    moreItems.push({
      id: "bare",
      label: "Open bare",
      icon: <Icon.External aria-hidden="true" />,
      keys: "b",
      attrs: deskAct("bare"),
      // noreferrer: the daemon's referrer-gated bounce must skip so the bare
      // artifact renders without the SPA chrome.
      onSelect: () => {
        window.open(bareUrl, "_blank", "noopener,noreferrer");
      },
    });
  moreItems.push(
    {
      id: "download",
      label: "Download",
      icon: <Icon.Download aria-hidden="true" />,
      attrs: deskAct("download"),
      onSelect: () => triggerDownload(artifactDownloadUrl(kb, id)),
    },
    {
      id: "ebook",
      label: "Make an ebook",
      icon: <Icon.OpenInReader aria-hidden="true" />,
      attrs: deskAct("ebook"),
      onSelect: () => setEbookOpen(true),
    },
    { rule: true },
    {
      id: "exclude",
      label: excluding ? "Excluding…" : "Exclude from index",
      icon: <Icon.EyeOff aria-hidden="true" />,
      tone: "danger",
      attrs: deskAct("exclude"),
      onSelect: () => void onExclude(),
    },
  );

  return (
    <div className="kb-ctxbar" role="navigation" aria-label="artifact context">
      <IconBtn
        className="kb-ibtn kb-ctxbar__back"
        label="back to recent"
        titleText="Back to recent (Esc)"
        icon={<Icon.ArrowLeft aria-hidden="true" />}
        onClick={() => {
          // X1 — return to the exact filtered gallery the reader came from
          // (restoring filters + the saved scroll slot) when it was for this
          // artifact's kb; else fall back to the bare recent grid for this kb.
          const last = getLastGalleryUrl();
          navigate(last && last.kb === kb ? last.url : withKb("/", kb));
        }}
      />
      {flow && flow.entries.length > 0 && (
        <FlowChip
          entries={flow.entries}
          onBack={flow.onBack}
          onJump={flow.onJump}
          open={flowOpen}
          onOpenChange={setFlowOpen}
        />
      )}
      <span className="kb-ctxbar__crumb">
        {folder && (
          <>
            {/* v0.22 — each folder segment deep-links to the folder-filtered
                gallery (descendant-inclusive), matching the inspector passport.
                Wrapped in one span so the crumb stays a single flex child (the
                mobile rule hides this first-child span + the sep). */}
            <span className="kb-ctxbar__crumb-folder">
              <FolderCrumbLinks
                kb={kb}
                folder={folder}
                linkClass="kb-ctxbar__crumb-link"
              />
            </span>
            <span className="kb-ctxbar__sep">/</span>
          </>
        )}
        <b title={title}>{filename}</b>
        {isIndex && (
          <span className="kb-ctxbar__badge">⌂ index</span>
        )}
      </span>
      <span className="kb-ctxbar__nav">
        {position !== undefined && total !== undefined && (
          <span className="kb-ctxbar__pos">
            #{String(position).padStart(3, "0")} of {total.toLocaleString()}
          </span>
        )}
        {onPrev && (
          <IconBtn
            className="kb-ibtn kb-ctxbar__nav-btn"
            label="previous artifact"
            keys="j"
            icon={<Icon.ArrowUp aria-hidden="true" />}
            onClick={onPrev}
          />
        )}
        {onNext && (
          <IconBtn
            className="kb-ibtn kb-ctxbar__nav-btn"
            label="next artifact"
            keys="k"
            icon={<Icon.ArrowDown aria-hidden="true" />}
            onClick={onNext}
          />
        )}
      </span>
      <span className="kb-ctxbar__actions">
        {/* v0.23 — the SINGLE mobile reader-tools entry. Raises the merged rail
            (inspector sub-tabs + comments + versions) as ONE bottom sheet;
            everything switches from inside it, so the header carries no
            separate comments/versions toggle. Badged with the open-comment
            count — the one time-sensitive signal a reader acts on. Desktop
            hides this (`--mobile`); the docked rail is the entry there. */}
        {onToggleInspector && (
          <button
            type="button"
            data-kb-act="inspect"
            className={`kb-ctxbar__act kb-ctxbar__act--mobile ${inspectorOpen ? "is-on" : ""}`}
            onClick={onToggleInspector}
            title={inspectorOpen ? "hide reader tools" : "reader tools"}
            aria-pressed={inspectorOpen}
            aria-expanded={inspectorOpen}
            aria-haspopup="dialog"
            aria-controls="kb-reader-sheet"
            aria-label={`reader tools${
              commentCount > 0
                ? `, ${commentCount} open comment${commentCount === 1 ? "" : "s"}`
                : ""
            }`}
          >
            <Icon.Doc />
            {commentCount > 0 ? (
              <>
                {" "}
                <span className="kb-ctxbar__cnt">{commentCount}</span>
              </>
            ) : (
              <span className="kb-ctxbar__lbl"> reader tools</span>
            )}
          </button>
        )}
        {reviewActive && onToggleAnnotate && (
          <IconBtn
            className="kb-ibtn kb-ctxbar__act kb-ctxbar__act--icon"
            label="annotate"
            titleText={annotateMode ? "stop annotating" : "annotate"}
            icon={<Icon.Pen aria-hidden="true" />}
            attrs={{ "data-kb-act": "annotate" }}
            aria-pressed={annotateMode}
            onClick={onToggleAnnotate}
          />
        )}
        {/* v0.23 — the phone-only comments + versions toggles are GONE: both
            now live inside the reader-tools sheet's rail (reached via the single
            "inspect" button above). On desktop these panels were always driven
            by the docked rail icons (dock-comments / dock-versions). */}
        <AddToListButton kb={kb} artifactId={id} />
        <button
          type="button"
          data-kb-act="share"
          className="kb-ibtn kb-ctxbar__act kb-ctxbar__act--share"
          onClick={() => setShareOpen(true)}
          title="publish to a gated/public static URL"
        >
          <Icon.Share aria-hidden="true" />
          <span className="kb-ctxbar__lbl">share</span>
        </button>
        <Menu
          fixed
          align="end"
          className="kb-ctxbar__menu"
          surfaceLabel="more actions"
          trigger={{
            className: "kb-ibtn kb-ctxbar__act kb-ctxbar__act--icon",
            label: "more actions",
            icon: <Icon.More aria-hidden="true" />,
            attrs: { "data-kb-act": "more" },
          }}
          items={moreItems}
        />
      </span>
      {shareOpen && (
        <ShareModal
          kb={kb}
          target={sourceRelative}
          folder={folder}
          allowPage
          onClose={() => setShareOpen(false)}
        />
      )}
      {ebookOpen && (
        <EbookModal
          kb={kb}
          target={sourceRelative}
          onClose={() => setEbookOpen(false)}
        />
      )}
    </div>
  );
}

// link-flow — the return chip + its desktop popover.
//
// ONE affordance, two depths: a click on the chip returns to the artifact
// you came from (identical to the `u` keybind — both call the route's single
// `goBack`), and hovering it (desktop) lists the whole descent so a reader
// three links deep can jump straight back to the top of it. Rows are shown
// MOST RECENT FIRST, and `onJump(depth)` takes that same display index, so
// "row 0" and "the chip" mean the same thing by construction.
function FlowChip({
  entries,
  onBack,
  onJump,
  open,
  onOpenChange,
}: {
  entries: readonly FlowEntry[];
  onBack: () => void;
  onJump: (depth: number) => void;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const rows = [...entries].reverse();
  const top = rows[0];
  const depth = rows.length;
  return (
    <span
      className="kb-ctxbar__flow"
      onMouseEnter={() => onOpenChange(true)}
      onMouseLeave={() => onOpenChange(false)}
    >
      <button
        type="button"
        data-kb-act="flow-back"
        className="kb-ctxbar__back kb-ctxbar__flow-btn"
        onClick={onBack}
        title={`back to ${flowLabel(top)} (u)`}
        aria-label={`back to ${flowLabel(top)}`}
      >
        ↩{" "}
        <span className="kb-ctxbar__flow-lbl">
          {truncateLabel(flowLabel(top))}
        </span>
        {depth > 1 && <span className="kb-ctxbar__flow-depth">{depth}</span>}
      </button>
      {open && (
        <div className="kb-ctxbar__flow-pop" role="menu" aria-label="reading flow">
          {rows.map((e, i) => (
            <button
              key={`${e.kb}/${e.sourceRelative}/${e.ts}`}
              type="button"
              role="menuitem"
              className="kb-ctxbar__flow-row"
              data-kb-act={`flow-jump-${i}`}
              onClick={() => {
                onOpenChange(false);
                onJump(i);
              }}
              title={`${e.kb} · ${e.sourceRelative}`}
            >
              <span className="kb-ctxbar__flow-row-title">{flowLabel(e)}</span>
              {e.sec && <span className="kb-ctxbar__flow-row-sec">§ {e.sec}</span>}
            </button>
          ))}
        </div>
      )}
    </span>
  );
}
