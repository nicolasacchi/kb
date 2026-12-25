import { Link } from "react-router";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Icon } from "../../components/iconSet";
import { useIsMobile } from "../../hooks/useIsMobile";

/// The review diff while its review and file list load: the real toolbar row with the way back, then rows
/// where the files will be. `title` is null until the review itself is known.
export default function DiffPageSkeleton({ backHref, title }: { backHref: string; title: string | null }) {
  const isMobile = useIsMobile();
  return (
    <main className="kbc-rdiff" id="main">
      <div className={"kbc-rdiff__toolbar" + (isMobile ? " kbc-rdiff__toolbar--phone" : "")}>
        <Link to={backHref} className="kbc-rdiff__back" aria-label="Review" title="Back to the review">
          <Icon.ArrowLeft aria-hidden="true" />
        </Link>
        <h1 className="kbc-rdiff__title">{title ?? "Review"}</h1>
      </div>
      <LoadingRows rows={12} rowHeight="44px" label="Loading the changes" />
    </main>
  );
}
