// RS-U11 — the review header's base-policy chip (README §12): `tracking
// main · merge-base 7c1ed0c` for `track`/`local`, an amber `pinned ·
// merge-base 7c1ed0c` for `pin`, or a quiet `fixed base` for a pre-upgrade
// row `classify_base` could not resolve to a policy. The last two follow no
// branch, so their chip is a menu: what that means, then a check and an
// update. A `pin`'s chip names no commit of its own: `ReviewBaseOut`
// carries no pin field, so the sha beside it is labelled for what the wire
// says it is (see `basePinNote`). Same
// "ONE token drives wash, border and glyph" chip primitive
// `components/reviews/RoomChips.tsx` uses (`.kbc-room-chip`,
// `--kbc-room-chip-color`), duplicated here in miniature rather than
// importing that file's private `Glyph`/`chipStyle` — this header isn't
// otherwise a Room-chip consumer, and the two token tables (base modes,
// warning codes) live in `lib/reviewBase.ts`, not `lib/reviewRoom.ts`.
import { useQueryClient } from "@tanstack/react-query";
import { useState, type CSSProperties } from "react";
import { Menu } from "@kb/ui/Menu";
import { postReviewRetrack } from "../../api/client";
import { useRepos } from "../../hooks/useRepos";
import { isLoopbackCaller } from "../../lib/loopback";
import type { BaseWarningOut, ReviewBaseOut } from "../../api/types";
import {
  BASE_WARNING_CHIP,
  FORGE_UNVERIFIED_CHIP,
  STORE_UNKNOWN_CHIP,
  STORE_UNKNOWN_LABEL,
  baseChipLabel,
  baseChipSpec,
  baseExplained,
  baseMergeBaseSuffix,
  baseNeedsRetrack,
  basePinNote,
  baseSourceLabel,
  retrackCommandLine,
  retrackResultText,
  storeUnknownTitle,
  warningShortLabel,
  type BaseChipSpec,
  type StoreCardFailure,
} from "../../lib/reviewBase";
import { Icon } from "../iconSet";
import { toast } from "../../lib/toast";

function Glyph({ name }: { name: string }) {
  const C = (Icon as Record<string, React.ComponentType<{ "aria-hidden"?: boolean }> | undefined>)[name] ?? Icon.Dot;
  return <C aria-hidden={true} />;
}

function chipStyle(spec: BaseChipSpec): CSSProperties {
  return { ["--kbc-room-chip-color" as string]: `var(${spec.token})` };
}

function copy(text: string, what: string) {
  navigator.clipboard.writeText(text).then(
    () => toast.ok(`${what} copied`),
    () => toast.err(`couldn't copy the ${what}`),
  );
}

export interface BaseChipProps {
  reviewId: number;
  base: ReviewBaseOut;
  /// Off on a phone, where the same verbs sit in the review's action sheet.
  menu?: boolean;
}

/// One verb for the base of a review: a row for the chip's menu and for the
/// phone's action sheet.
export interface BaseVerb {
  id: string;
  label: string;
  icon: React.ReactNode;
  disabled: boolean;
  attrs: Record<string, string>;
  run: () => void;
}

/// Checking and updating the base go through `POST /api/reviews/{id}/retrack`.
/// That route answers only on the daemon's own machine, so the live verbs are
/// offered only when `GET /api/repos` says this caller is on loopback
/// (`lib/loopback.ts`). Everyone else gets the command line to run there.
/// The check (`dry_run`) never captures a patchset.
export function useBaseVerbs(reviewId: number): BaseVerb[] {
  const repos = useRepos();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);

  async function retrack(dryRun: boolean) {
    setBusy(true);
    try {
      toast.ok(retrackResultText(await postReviewRetrack(reviewId, dryRun)));
      if (!dryRun) await qc.invalidateQueries({ queryKey: ["reviews"] });
    } catch (e) {
      toast.err(`The base check failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  }

  if (!isLoopbackCaller(repos.data)) {
    return [
      {
        id: "base-copy",
        label: "Copy the command to check the base",
        icon: <Icon.Copy />,
        disabled: false,
        attrs: { "data-kbc-review-retrack": "", "data-kbc-review-retrack-mode": "copy" },
        run: () => copy(retrackCommandLine(reviewId), "command"),
      },
    ];
  }
  return [
    {
      id: "base-check",
      label: "Check what an update would change",
      icon: <Icon.Eye />,
      disabled: busy,
      attrs: { "data-kbc-review-retrack-dry": "" },
      run: () => void retrack(true),
    },
    {
      id: "base-update",
      label: "Update the base",
      icon: <Icon.Refresh />,
      disabled: busy,
      attrs: { "data-kbc-review-retrack": "", "data-kbc-review-retrack-mode": "live" },
      run: () => void retrack(false),
    },
  ];
}

function BaseMenu({ reviewId, base, title }: { reviewId: number; base: ReviewBaseOut; title?: string }) {
  const verbs = useBaseVerbs(reviewId);
  const spec = baseChipSpec(base);
  return (
    <Menu
      className="kbc-review__base-menu"
      items={[
        { heading: baseExplained(base) ?? "" },
        ...verbs.map((v) => ({
          id: v.id,
          label: v.label,
          icon: v.icon,
          disabled: v.disabled,
          attrs: v.attrs,
          onSelect: v.run,
        })),
      ]}
      trigger={({ toggle, ref, aria, triggerId }) => (
        <button
          ref={ref}
          id={triggerId}
          type="button"
          className="kbc-room-chip kbc-room-chip--btn"
          style={chipStyle(spec)}
          title={title}
          onClick={toggle}
          data-kbc-review-base-chip
          {...aria}
        >
          <Glyph name={spec.icon} /> {baseChipLabel(base)} <Icon.ChevDown aria-hidden="true" />
        </button>
      )}
    />
  );
}

export default function BaseChip({ reviewId, base, menu = true }: BaseChipProps) {
  const spec = baseChipSpec(base);
  const label = baseChipLabel(base);
  const mergeBaseSuffix = baseMergeBaseSuffix(base);
  // The tooltip carries both halves of the chip's own claim: where the
  // policy came from, and — for a `pin` only — why the sha beside it is the
  // merge-base rather than the pin (`base` has no pin field; see
  // `basePinNote`).
  const title = [baseSourceLabel(base.source), basePinNote(base)].filter(Boolean).join(". ") || undefined;

  return (
    <span className="kbc-review__base" data-kbc-review-base data-kbc-review-base-mode={base.mode ?? "legacy"}>
      {menu && baseNeedsRetrack(base) ? (
        <BaseMenu reviewId={reviewId} base={base} title={title} />
      ) : (
        <span className="kbc-room-chip" style={chipStyle(spec)} title={title} data-kbc-review-base-chip>
          <Glyph name={spec.icon} /> {label}
        </span>
      )}
      {mergeBaseSuffix && (
        <span className="kbc-review__base-suffix" data-kbc-review-base-mergebase>
          {mergeBaseSuffix}
        </span>
      )}
    </span>
  );
}

/// D8's companion for the case the chip above cannot cover: the store card
/// itself did not load. `GET /api/repos/{name}/store` is loopback-only (the
/// router pins the whole family there — the card reports `store.git_dir`,
/// the daemon's absolute state path), so a remote session gets a bodyless
/// 404, `getJson` throws, and the store row the forge verdict lives on never
/// arrives. Rendering nothing there reads as "this forge is verified" in
/// exactly the configuration `forge-unverified` exists to flag, so the
/// header says the store's state is UNKNOWN instead. Rendered next to
/// `ForgeUnverifiedChip`, in the same row and to its right.
export function StoreUnknownChip({ failure, detail }: { failure: StoreCardFailure; detail?: string | null }) {
  return (
    <span
      className="kbc-room-chip"
      style={chipStyle(STORE_UNKNOWN_CHIP)}
      title={storeUnknownTitle(failure, detail)}
      data-kbc-review-store-unknown
    >
      <Glyph name={STORE_UNKNOWN_CHIP.icon} /> {STORE_UNKNOWN_LABEL}
    </span>
  );
}

/// D8: GitHub is the only live-verified forge for Phase 1; every other
/// forge ships `forge-unverified` (a STORE-level fact, so the caller
/// reads it off `useReviewStoreCard` and renders nothing while that's
/// still loading or the repo has no store row). A card that FAILED to
/// load is neither of those — it is `StoreUnknownChip` above, because
/// this chip's silence is otherwise read as "verified".
export function ForgeUnverifiedChip() {
  return (
    <span
      className="kbc-room-chip"
      style={chipStyle(FORGE_UNVERIFIED_CHIP)}
      title="This review's forge isn't GitHub — base tracking follows the same GitHub semantics but hasn't been live-verified against this forge yet (README D8)."
      data-kbc-review-forge-unverified
    >
      <Glyph name={FORGE_UNVERIFIED_CHIP.icon} /> forge-unverified
    </span>
  );
}

export function BaseWarningChips({ warnings }: { warnings: BaseWarningOut[] }) {
  if (warnings.length === 0) return null;
  return (
    <>
      {warnings.map((w) => (
        <span
          key={w.code}
          className="kbc-room-chip"
          style={chipStyle(BASE_WARNING_CHIP)}
          title={w.message}
          data-kbc-review-base-warning={w.code}
        >
          <Glyph name={BASE_WARNING_CHIP.icon} /> {warningShortLabel(w.code)}
        </span>
      ))}
    </>
  );
}
