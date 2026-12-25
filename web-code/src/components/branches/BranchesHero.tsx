import { useState } from "react";
import { Link } from "react-router";
import { IconBtn } from "@kb/ui/IconBtn";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import type { BranchOut } from "../../api/types";
import { readerUrl } from "../../lib/breadcrumbs";
import { codeBasePath, commitUrl, reviewsUrl } from "../../lib/codeUrl";
import { relativeTime, shortSha } from "../../lib/format";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";

export interface BranchesHeroProps {
  repo: string;
  defaultBranch: string | null;
  defaultRow: BranchOut | undefined;
}

/// Zone (a) — default-branch card. Origin/HEAD vs HEAD-fallback is not
/// on the wire, so no source marker is invented.
export default function BranchesHero({ repo, defaultBranch, defaultRow }: BranchesHeroProps) {
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);
  if (defaultBranch === null) {
    return (
      <section className="kbc-landing-hero kbc-landing-hero--detached" data-kbc-branches-hero>
        <p className="kbc-landing-hero__hint" data-kbc-branches-hero-detached>
          This repository has no default branch, so there is nothing to measure the others against.
        </p>
      </section>
    );
  }

  const last = defaultRow?.last;
  const sha = defaultRow?.target_sha;

  // PH2-CFIND - on a phone the hero is ONE 44 px row (branch glyph, name, "default" chip, More); the three
  // shortcuts and the last commit move into the More sheet. The name and chip keep their `data-kbc-*` hooks
  // and each link keeps its own hook on the sheet's anchor, so the same selectors resolve once the sheet is open.
  if (isMobile) {
    const browseHref = readerUrl(repo, "", defaultBranch);
    const compareHref = `${codeBasePath(repo, "")}/~compare?from=${encodeURIComponent(defaultBranch)}`;
    const reviewsHref = reviewsUrl(repo);
    const rows: MoreRow[] = [
      {
        icon: <Icon.Folder aria-hidden />,
        label: "Browse",
        caption: last ? last.subject : sha ? shortSha(sha) : undefined,
        href: browseHref,
      },
      { icon: <Icon.Branch aria-hidden />, label: "Compare", href: compareHref },
      { icon: <Icon.Comment aria-hidden />, label: "Reviews", href: reviewsHref },
    ];
    const heroAttr = (href: string) =>
      href === browseHref
        ? { "data-kbc-branches-hero-browse": "" }
        : href === compareHref
          ? { "data-kbc-branches-hero-compare": "" }
          : { "data-kbc-branches-hero-reviews": "" };
    return (
      <section className="kbc-landing-hero kbc-landing-hero--phone" data-kbc-branches-hero>
        <div className="kbc-landing-hero__top">
          <Icon.Branch aria-hidden />
          <Link to={browseHref} className="kbc-landing-hero__name" data-kbc-branches-hero-name>
            {defaultBranch}
          </Link>
          <span className="kbc-landing-hero__default-chip" data-kbc-branches-hero-default>
            default
          </span>
          <IconBtn
            label="More"
            icon={<Icon.More aria-hidden />}
            className="kbc-landing-hero__more"
            aria-haspopup="dialog"
            data-kbc-branches-hero-more
            onClick={() => setMoreOpen(true)}
          />
        </div>
        <MoreSheet
          open={moreOpen}
          onClose={() => setMoreOpen(false)}
          title="Default branch shortcuts"
          rows={rows}
          renderLink={(href, children, className, onNavigate) => (
            <Link to={href} className={className} onClick={onNavigate} {...heroAttr(href)}>
              {children}
            </Link>
          )}
        />
      </section>
    );
  }

  return (
    <section className="kbc-landing-hero" data-kbc-branches-hero>
      <div className="kbc-landing-hero__top">
        <Icon.Branch />
        <Link
          to={readerUrl(repo, "", defaultBranch)}
          className="kbc-landing-hero__name"
          data-kbc-branches-hero-name
        >
          {defaultBranch}
        </Link>
        <span className="kbc-landing-hero__default-chip" data-kbc-branches-hero-default>
          default
        </span>
      </div>
      <p className="kbc-landing-hero__last">
        {sha ? (
          <Link to={commitUrl(repo, sha)} className="kbc-landing-hero__last-link">
            {last ? last.subject : shortSha(sha)}
          </Link>
        ) : (
          <span>—</span>
        )}
        {last && (
          <span className="kbc-landing-hero__when"> · {relativeTime(last.author_time)}</span>
        )}
      </p>
      <nav className="kbc-landing-hero__links" aria-label="default branch shortcuts">
        <Link to={readerUrl(repo, "", defaultBranch)} data-kbc-branches-hero-browse>
          Browse
        </Link>
        <Link
          to={`${codeBasePath(repo, "")}/~compare?from=${encodeURIComponent(defaultBranch)}`}
          data-kbc-branches-hero-compare
        >
          Compare
        </Link>
        <Link to={reviewsUrl(repo)} data-kbc-branches-hero-reviews>
          Reviews
        </Link>
      </nav>
    </section>
  );
}
